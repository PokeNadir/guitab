"""Turns a recording into analysis.json: beats and bars, separated stems, notes heard by
each detector, instruments, percussive hits and per-note playing hints.

Every fragile stage has a fallback; what could not be done is reported as a warning code
instead of failing the whole analysis."""
from __future__ import annotations

import json
import logging
import tempfile
from pathlib import Path
from typing import Callable

import numpy as np

from . import audio
from .audio import EngineError, Note

log = logging.getLogger("guitab")

MAX_MINUTES = 12            # beyond this the user must pick an excerpt
MIN_SECONDS = 3
ANALYSIS_VERSION = 4


def _pack(notes: list[Note] | None) -> list | None:
    if notes is None:
        return None
    return [[round(n.start, 4), round(n.end, 4), n.pitch, round(n.velocity, 3)] for n in notes]


def analyze(src: Path, job_dir: Path, *, sensitivity: float = 0.5, start: float | None = None,
            end: float | None = None, progress: Callable[[str, float], None] = lambda step, fraction: None) -> dict:
    """Analyses the recording and writes job_dir/analysis.json. progress(step code, 0..1)."""
    src, job_dir = Path(src), Path(job_dir)
    job_dir.mkdir(parents=True, exist_ok=True)
    warnings: list[dict] = []
    warn = lambda code, **params: warnings.append({"code": code, "params": params})
    sensitivity = float(min(1.0, max(0.0, sensitivity)))
    if start is not None and end is not None and end <= start:
        raise EngineError("empty_excerpt")

    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        progress("read", 0.03)
        total = audio.probe_duration(src)
        span = (min(end, total) if end and total else (end or total or 0)) - (start or 0)
        if total is not None and start and start >= total:
            raise EngineError("start_after_end")
        if span and span > MAX_MINUTES * 60:
            raise EngineError("too_long", max_minutes=MAX_MINUTES)
        wav = audio.extract_audio(src, tmp / "audio.wav", start, end)
        import soundfile as sf
        info = sf.info(str(wav))
        duration = info.frames / info.samplerate
        if duration < MIN_SECONDS:
            raise EngineError("too_short", seconds=round(duration, 1), min_seconds=MIN_SECONDS)
        if duration > MAX_MINUTES * 60 + 5:
            raise EngineError("too_long", max_minutes=MAX_MINUTES)
        data, _ = sf.read(str(wav), dtype="float32", frames=min(info.frames, info.samplerate * 600))
        if float(np.abs(data).max()) < 1e-3:
            raise EngineError("silent")
        del data
        audio.make_preview(wav, job_dir / "ecoute.mp3")

        progress("tempo", 0.10)
        beats = audio.detect_beats(wav)
        if beats.tracker == "repli":
            warn("beats_fallback")
        elif beats.tracker != "beat_this":
            warn("beats_missing")
        elif not beats.reliable:
            warn("beats_unreliable")

        stems = None
        if audio.demucs_available():
            progress("separation", 0.20)
            try:
                stems = audio.separate_stems(wav, tmp / "stems")
            except Exception:
                log.warning("stem separation failed", exc_info=True)
                warn("separation_failed")
        else:
            warn("separation_missing")

        notes: dict[str, list[Note] | None] = {"melodie": None, "basse": None, "accompagnement": None}
        melody_confidence = None
        shares = {}
        if stems:
            shares = {k: round(v[1], 3) for k, v in stems.items()}
            if stems["melodie"][1] > 0.08:
                progress("melody", 0.55)
                try:
                    found, melody_confidence = audio.track_line(stems["melodie"][0], 80, 1100)
                except Exception:
                    log.warning("melody tracking failed, using the fallback", exc_info=True)
                    found = audio.monophonic(audio.detect_notes(
                        stems["melodie"][0], min(1.0, sensitivity + 0.2), fmin=80, fmax=1100,
                        clean=False, melodia=True))
                notes["melodie"] = found if len(found) >= 8 else None
            if stems["basse"][1] > 0.03:
                progress("bass", 0.65)
                try:
                    found, _ = audio.track_line(stems["basse"][0], 30, 330, min_note=0.12)
                except Exception:
                    log.warning("bass tracking failed, using the fallback", exc_info=True)
                    found = audio.monophonic(audio.detect_notes(
                        stems["basse"][0], sensitivity, fmin=30, fmax=330, clean=False))
                notes["basse"] = found if len(found) >= 4 else None
            progress("accompaniment", 0.75)
            notes["accompagnement"] = audio.detect_notes(stems["accompagnement"][0], sensitivity)
        progress("notes", 0.80)
        notes["tout"] = audio.detect_notes(wav, sensitivity)

        # Specialised models: which instruments play, is there singing, and — for a solo
        # guitar or piano — a far more accurate note detection than the general detector.
        instruments: dict[str, int] | None = None
        notes["chant"] = notes["guitare"] = notes["piano"] = None
        tracks: dict[str, list[Note]] = {}
        salience = False
        drums: list[Note] = []
        features: list[list[float]] = []
        if audio.tracks_model_available():
            progress("instruments", 0.86)
            try:
                tracks, drums = audio.detect_tracks(wav)
                instruments = {name: len(found) for name, found in tracks.items()}
                sung = tracks.get(audio.SINGING, [])
                notes["chant"] = sung if len(sung) >= 12 else None
                instruments["Drums"] = len(drums)
            except Exception:
                log.warning("instrument recognition failed", exc_info=True)
                warn("tracks_failed")
            if tracks:
                try:
                    tracks = audio.note_salience(wav, tracks)
                    salience = True
                except Exception:
                    log.warning("note salience unavailable", exc_info=True)
        if audio.guitar_model_available():
            # Both models always run, so a wrong instrument guess can be corrected afterwards
            # without analysing again.
            progress("fine_notes", 0.93)
            for key, instrument in (("guitare", "guitar"), ("piano", "piano")):
                try:
                    found = audio.detect_solo_notes(wav, instrument)
                    notes[key] = found if len(found) >= 8 else None
                except Exception:
                    log.warning("%s model unavailable", instrument, exc_info=True)
            if notes["guitare"]:
                try:
                    features = audio.note_features(wav, notes["guitare"])
                except Exception:
                    log.warning("playing hints unavailable", exc_info=True)

    if not any(notes.values()):
        raise EngineError("no_notes")

    analysis = {
        "version": ANALYSIS_VERSION,
        "params": {"sensitivity": sensitivity, "start": start, "end": end},
        "duration": round(duration, 2),
        "beats": {"times": [round(float(t), 4) for t in beats.times], "downbeats": beats.downbeats,
                  "per_bar": beats.beats_per_bar, "reliable": beats.reliable, "tracker": beats.tracker},
        "separated": stems is not None,
        "shares": shares,
        "melody_confidence": None if melody_confidence is None else round(melody_confidence, 3),
        "instruments": instruments,
        "tracks": {name: _pack(found) for name, found in tracks.items()},
        "salience": salience,
        "percussion": _pack(drums),
        "guitar_features": features,
        "notes": {k: _pack(v) for k, v in notes.items()},
        "warnings": warnings,
    }
    progress("writing", 0.97)
    (job_dir / "analysis.json").write_text(json.dumps(analysis), encoding="utf-8")
    return analysis


def add_salience(analysis_path: Path, recording: Path) -> bool:
    """Measures note salience for an analysis made before it existed, without running the
    models again. Returns False when there is nothing to measure."""
    analysis = json.loads(analysis_path.read_text(encoding="utf-8"))
    tracks = {name: [Note(*n) for n in found or []] for name, found in (analysis.get("tracks") or {}).items()}
    if analysis.get("salience") or not any(tracks.values()):
        return False
    analysis["tracks"] = {name: _pack(found) for name, found in audio.note_salience(recording, tracks).items()}
    analysis["salience"] = True
    analysis["version"] = ANALYSIS_VERSION
    scratch = analysis_path.with_suffix(".json.part")
    scratch.write_text(json.dumps(analysis), encoding="utf-8")
    scratch.replace(analysis_path)
    return True
