"""Audio extraction (ffmpeg), optional stem separation (demucs), note detection (basic-pitch and
specialised models), beat tracking and per-note playing hints."""
from __future__ import annotations

import logging
import subprocess
import sys
import threading
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np

logging.getLogger().setLevel(logging.ERROR)  # basic-pitch is noisy on import

GUITAR_MIN_HZ = 75.0     # just under low E (82 Hz), covers drop D
GUITAR_MAX_HZ = 1400.0   # ~ fret 24 on the top string


@dataclass
class Note:
    start: float      # seconds
    end: float
    pitch: int        # MIDI number
    velocity: float   # 0..1


class EngineError(RuntimeError):
    """A failure the user can act on. Carries a message code (translated by the interface) and
    its parameters, never a sentence."""

    def __init__(self, code: str, **params):
        super().__init__(code)
        self.code, self.params = code, params


# A media file is data, not a script: ffmpeg may only read the file it is given. Playlist and
# session formats (which name other files or URLs to open) are refused outright.
_LOCAL_ONLY = ["-protocol_whitelist", "file"]
_PLAYLIST_FORMATS = {"hls", "applehttp", "concat", "sdp", "rtsp", "dash", "mpegts_playlist", "ffmetadata", "lavfi"}


def ffmpeg_available() -> bool:
    import shutil
    return bool(shutil.which("ffmpeg") and shutil.which("ffprobe"))


def probe_duration(src: Path) -> float | None:
    """Length of the audio track in seconds (None when unreadable)."""
    cmd = ["ffprobe", "-v", "error", *_LOCAL_ONLY, "-select_streams", "a:0", "-show_entries",
           "format=duration,format_name", "-of", "default=nw=1", str(src)]
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=60).stdout
    except Exception:
        return None
    fields = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
    if set(fields.get("format_name", "").split(",")) & _PLAYLIST_FORMATS:
        raise EngineError("unreadable")
    try:
        return float(fields["duration"])
    except (KeyError, ValueError):
        return None


def extract_audio(src: Path, dst: Path, start: float | None = None, end: float | None = None,
                  sample_rate: int = 44100) -> Path:
    """Converts any audio or video file to stereo WAV (optionally an excerpt)."""
    if not ffmpeg_available():
        raise EngineError("ffmpeg_missing")
    cmd = ["ffmpeg", "-y", "-v", "error", *_LOCAL_ONLY]
    if start:
        cmd += ["-ss", f"{start:.3f}"]
    if end:
        cmd += ["-to", f"{end:.3f}"]
    cmd += ["-i", str(src), "-vn", "-ac", "2", "-ar", str(sample_rate), str(dst)]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=1800)
    except subprocess.TimeoutExpired:
        raise EngineError("read_timeout")
    if proc.returncode != 0 or not dst.exists() or dst.stat().st_size < 2000:
        raise EngineError("unreadable")
    return dst


def make_preview(wav: Path, dst: Path) -> Path | None:
    """Compressed copy, so the original can be played back in the browser."""
    cmd = ["ffmpeg", "-y", "-v", "error", "-i", str(wav), "-b:a", "128k", str(dst)]
    try:
        subprocess.run(cmd, capture_output=True, timeout=600)
    except Exception:
        return None
    return dst if dst.exists() and dst.stat().st_size > 0 else None


def compute_devices() -> list[str]:
    """Hardware to try, fastest first; the processor always closes the list.

    NVIDIA cards (and AMD cards on Linux with a ROCm build of PyTorch) answer to "cuda", Apple
    silicon to "mps", Intel Arc to "xpu". Any other graphics card is not something PyTorch can
    drive: the analysis then runs on the processor, slower but identical. GUITAB_DEVICE forces
    a choice (cuda, mps, xpu or cpu)."""
    import os

    import torch

    found = []
    if torch.cuda.is_available():
        found.append("cuda")
    if getattr(torch.backends, "mps", None) is not None and torch.backends.mps.is_available():
        found.append("mps")
    if getattr(torch, "xpu", None) is not None and torch.xpu.is_available():
        found.append("xpu")
    forced = os.environ.get("GUITAB_DEVICE", "").strip().lower()
    if forced:
        found = [forced] if forced != "cpu" else []
    return found + ["cpu"]


def _free(device: str) -> None:
    import torch

    if device == "cuda":
        torch.cuda.empty_cache()
    elif device == "mps":
        torch.mps.empty_cache()


def on_best_device(run):
    """Calls run(device) on the fastest hardware that manages it. A model that fails on a
    graphics card (out of memory, an operation that backend lacks) is retried on the next
    one, down to the processor."""
    devices = compute_devices()
    for device in devices:
        try:
            return run(device)
        except Exception:
            if device == devices[-1]:
                raise
            logging.getLogger("guitab").warning("model failed on %s, trying the next device", device, exc_info=True)
        finally:
            _free(device)


def demucs_available() -> bool:
    import importlib.util
    return all(importlib.util.find_spec(m) for m in ("demucs", "torch", "soundfile"))


STEM_GROUPS = {
    "melodie": ("vocals",),
    "basse": ("bass",),
    "accompagnement": ("guitar", "piano", "other"),
}


def separate_stems(wav: Path, out_dir: Path) -> dict[str, tuple[Path, float]]:
    """Splits the recording with demucs (6-stem model) into three groups: vocals, bass,
    accompaniment (guitar + piano + other; drums are discarded).
    Returns, for each, (WAV file, share of the recording's energy between 0 and 1)."""
    import soundfile as sf
    import torch
    from demucs.apply import apply_model
    from demucs.pretrained import get_model

    model = get_model("htdemucs_6s")
    model.eval()
    data, sr = sf.read(str(wav), dtype="float32", always_2d=True)
    if sr != model.samplerate:
        raise EngineError("internal")
    mix = torch.from_numpy(data.T.copy())
    if mix.shape[0] == 1:
        mix = mix.repeat(2, 1)
    ref = mix.mean(0)
    mean, std = ref.mean(), ref.std() + 1e-8
    def run(device: str):
        with torch.no_grad():
            # shifts=0: same result on every run
            return apply_model(model, ((mix - mean) / std)[None], device=device, shifts=0,
                               split=True, overlap=0.25)[0]

    stems = on_best_device(run)
    stems = stems.cpu() * std + mean
    total = float(mix.pow(2).mean().sqrt()) + 1e-9
    out_dir.mkdir(parents=True, exist_ok=True)
    result = {}
    for group, names in STEM_GROUPS.items():
        audio_ = sum(stems[model.sources.index(n)] for n in names)
        path = out_dir / f"{group}.wav"
        sf.write(str(path), audio_.T.numpy(), sr)
        result[group] = (path, float(audio_.pow(2).mean().sqrt()) / total)
    return result


def is_youtube_url(url: str) -> bool:
    from urllib.parse import urlparse
    try:
        parsed = urlparse(url.strip())
    except ValueError:
        return False
    host = (parsed.hostname or "").lower()
    return parsed.scheme in ("http", "https") and (
        host == "youtu.be" or host == "youtube.com" or host.endswith(".youtube.com"))


def _youtube_error(message: str) -> EngineError:
    low = message.lower()
    if "unavailable" in low or "private" in low or "removed" in low or "terminated" in low:
        return EngineError("yt_unavailable")
    if "sign in" in low or "age" in low or "confirm" in low:
        return EngineError("yt_login")
    if "getaddrinfo" in low or "timed out" in low or "connection" in low or "resolve" in low:
        return EngineError("yt_network")
    return EngineError("yt_failed", detail=message[:160])


def download_youtube(url: str, out_dir: Path, max_minutes: int = 20) -> tuple[Path, str]:
    """Downloads the audio track of a YouTube video. Returns (file, title)."""
    try:
        import yt_dlp
    except ImportError:
        raise EngineError("yt_missing")
    if not is_youtube_url(url):
        raise EngineError("yt_invalid")
    out_dir.mkdir(parents=True, exist_ok=True)
    opts = {
        "format": "bestaudio/best",
        "outtmpl": str(out_dir / "source.%(ext)s"),
        "noplaylist": True,
        "quiet": True,
        "no_warnings": True,
        "noprogress": True,
        "socket_timeout": 30,
        "retries": 3,
        "logger": logging.getLogger("guitab.youtube"),
        "match_filter": yt_dlp.utils.match_filter_func(f"duration <= {max_minutes * 60} & !is_live"),
    }
    try:
        with yt_dlp.YoutubeDL(opts) as ydl:
            info = ydl.extract_info(url.strip(), download=True)
    except Exception as exc:
        raise _youtube_error(str(exc).replace("ERROR: ", ""))
    files = [f for f in out_dir.glob("source.*") if f.suffix != ".part"]
    if not info or not files:
        raise EngineError("yt_too_long", max_minutes=max_minutes)
    return files[0], str(info.get("title") or "YouTube")


logging.getLogger("guitab.youtube").setLevel(logging.CRITICAL)   # errors travel as exceptions

_model = None
_model_lock = threading.Lock()


def _get_model():
    global _model
    with _model_lock:
        if _model is None:
            from basic_pitch import ICASSP_2022_MODEL_PATH
            from basic_pitch.inference import Model
            onnx = Path(ICASSP_2022_MODEL_PATH).with_suffix(".onnx")
            _model = Model(onnx if onnx.exists() else ICASSP_2022_MODEL_PATH)
        return _model


def detect_notes(wav: Path, sensitivity: float = 0.5, *, fmin: float = GUITAR_MIN_HZ,
                 fmax: float = GUITAR_MAX_HZ, clean: bool = True,
                 melodia: bool = False) -> list[Note]:
    """Detects the notes played. sensitivity: 0 (strict) .. 1 (catches everything)."""
    from basic_pitch.inference import predict

    sensitivity = min(1.0, max(0.0, sensitivity))
    _, _, events = predict(
        str(wav),
        _get_model(),
        onset_threshold=0.85 - 0.5 * sensitivity,   # 0.6 by default
        frame_threshold=0.45 - 0.3 * sensitivity,   # 0.3 by default
        minimum_note_length=90.0,
        minimum_frequency=fmin,
        maximum_frequency=fmax,
        melodia_trick=melodia,   # helps with singing (soft attacks); elsewhere it invents notes
    )
    notes = [Note(float(s), float(e), int(p), float(a)) for s, e, p, a, *_ in events]
    notes.sort(key=lambda n: (n.start, n.pitch))
    return clean_notes(notes) if clean else notes


def track_line(wav: Path, fmin: float, fmax: float, min_note: float = 0.09) -> tuple[list[Note], float]:
    """Follows a single-voice line (vocals, bass) with a fundamental-frequency tracker (pYIN),
    better suited to that than the polyphonic detector, and cuts it into notes.

    Only passages where the pitch is *stable* become notes: glides between two notes, shouted
    attacks and blurred choirs are ignored rather than turned into wrong notes. Returns
    (notes, confidence 0..1); confidence says how closely the held pitches land on exact notes
    (near 0: spoken or shouted voice, or several voices)."""
    import librosa
    from scipy.ndimage import median_filter

    hop = 256
    y, sr = librosa.load(str(wav), sr=22050, mono=True)
    if len(y) < sr:
        return [], 0.0
    f0, voiced, _ = librosa.pyin(y, fmin=fmin, fmax=fmax, sr=sr, frame_length=2048, hop_length=hop)
    midi = librosa.hz_to_midi(np.where(voiced, f0, np.nan))
    ok = ~np.isnan(midi)
    if ok.sum() < 8:
        return [], 0.0
    times = librosa.times_like(midi, sr=sr, hop_length=hop)
    frame = hop / sr
    rms = librosa.feature.rms(y=y, frame_length=2048, hop_length=hop)[0][: len(midi)]
    loud = float(np.percentile(rms, 95)) + 1e-9
    onsets = np.asarray(librosa.onset.onset_detect(y=y, sr=sr, hop_length=hop, units="frames",
                                                   backtrack=False), dtype=int)

    smooth = midi.copy()                                  # smooth out vibrato
    filled = np.interp(np.arange(len(midi)), np.flatnonzero(ok), midi[ok])
    smooth[ok] = median_filter(filled, size=5)[ok]

    # stable passages: pitch moves by less than a quarter of a semitone from frame to frame
    # and stays within 0.7 semitone of where the passage started
    runs: list[tuple[int, int, float]] = []               # (start, end exclusive, median pitch)
    start = None
    for i in range(len(smooth) + 1):
        cur = smooth[i] if i < len(smooth) else np.nan
        if start is not None:
            center = float(np.median(smooth[start:i]))
            broken = (np.isnan(cur) or abs(cur - smooth[i - 1]) >= 0.25 or abs(cur - center) > 0.7
                      or (i in onsets and (i - start) * frame > 0.12))
            if broken:
                if (i - start) * frame >= min_note:
                    runs.append((start, i, center))
                start = None
        if start is None and not np.isnan(cur):
            start = i
    if not runs:
        return [], 0.0

    # tuning: when the held pitches cluster around the same offset from the semitone grid
    # (recording tuned sharp or flat), remove that offset before rounding
    lengths = np.array([b - a for a, b, _ in runs], dtype=float)
    angles = 2 * np.pi * np.array([p % 1.0 for _, _, p in runs])
    vector = np.sum(lengths * np.exp(1j * angles)) / lengths.sum()
    confidence = float(abs(vector))
    offset = float(np.angle(vector) / (2 * np.pi)) if confidence > 0.3 else 0.0   # -0.5 .. 0.5

    notes: list[Note] = []
    for a, b, p in runs:
        pitch = int(round(p - offset))
        level = float(min(1.0, max(0.3, float(np.mean(rms[a:b])) / loud)))
        t0, t1 = float(times[a]), float(times[b - 1] + frame)
        prev = notes[-1] if notes else None
        new_attack = np.any((onsets > a - 3) & (onsets <= a + 2))
        if prev is not None and prev.pitch == pitch and t0 - prev.end < 0.08 and not new_attack:
            prev.end = t1                                  # same note, merely interrupted
            continue
        notes.append(Note(t0, t1, pitch, level))
    return notes, confidence


def monophonic(notes: list[Note], merge_gap: float = 0.06) -> list[Note]:
    """Reduces to a single line (vocals, bass): one note at a time, the loudest wins."""
    line: list[Note] = []
    for n in sorted(notes, key=lambda n: (n.start, -n.velocity)):
        n = Note(n.start, n.end, n.pitch, n.velocity)
        if line:
            prev = line[-1]
            if n.start - prev.start < 0.05:            # simultaneous: the loudest is already there
                continue
            if n.pitch == prev.pitch and n.start - prev.end < merge_gap:
                prev.end = max(prev.end, n.end)         # same note in pieces (vibrato)
                continue
            if n.start < prev.end:
                if n.velocity < 0.6 * prev.velocity and n.end <= prev.end:
                    continue                            # small artefact under a held note
                prev.end = n.start
        line.append(n)
    return [n for n in line if n.end - n.start >= 0.07]


_HARMONICS = (12, 19, 24, 28, 31, 34, 36)   # intervals of harmonics 2 to 8
_SIMULTANEOUS = 0.06                         # seconds


def clean_notes(notes: list[Note]) -> list[Note]:
    """Removes the usual false detections: overtones taken for notes, ringing strings detected
    again at the next attack, small artefacts."""
    notes = sorted(notes, key=lambda n: (n.start, n.pitch))
    kept: list[Note] = []
    last_by_pitch: dict[int, Note] = {}
    for i, n in enumerate(notes):
        together = [m for m in notes[max(0, i - 12): i + 13]
                    if m is not n and abs(m.start - n.start) <= _SIMULTANEOUS]
        # 1. overtone of a lower, clearly louder note
        if any(n.pitch - m.pitch in _HARMONICS and n.velocity < 0.5 * m.velocity for m in together):
            continue
        # 2. artefact: short and weak, or drowned by the notes played with it
        if n.end - n.start < 0.15 and n.velocity < 0.45:
            continue
        if any(n.velocity < 0.4 * m.velocity for m in together):
            continue
        # 3. a string still ringing, detected again when another note is attacked
        prev = last_by_pitch.get(n.pitch)
        if (prev is not None and n.start - prev.end < 0.08
                and n.end - n.start < 0.35          # a resonance dies quickly
                and n.velocity < 0.8 * prev.velocity
                and any(m.velocity > n.velocity and m.pitch != n.pitch for m in together)):
            prev.end = max(prev.end, n.end)
            continue
        kept.append(n)
        last_by_pitch[n.pitch] = n
    return kept


# ------------------------------------------------------------ specialised models
# Two models complement the general detector (basic-pitch):
# - one trained on solo guitar (far more accurate on dense fingerstyle);
# - YourMT3, which recognises the instruments of a full mix and transcribes singing.
# Both are optional: without them the analysis carries on.

_ROOT = Path(__file__).resolve().parents[2]
MODELS_DIR = next((d for d in (_ROOT / "models", _ROOT / "modeles") if d.exists()), _ROOT / "models")
SINGING = "Singing Voice"
_solo_models: dict = {}
_tracks_models: dict = {}


def guitar_model_available() -> bool:
    import importlib.util
    return all(importlib.util.find_spec(m) for m in ("piano_transcription_inference", "huggingface_hub", "torch"))


def tracks_model_available() -> bool:
    import importlib.util
    return all(importlib.util.find_spec(m) for m in ("mt3_infer", "torch", "transformers"))


def _read_midi(path: Path) -> tuple[dict[str, list[Note]], list[Note]]:
    """Notes per track of a MIDI file, and percussion hits (pitch = drum instrument number)."""
    import pretty_midi

    tracks: dict[str, list[Note]] = {}
    drums: list[Note] = []
    for inst in pretty_midi.PrettyMIDI(str(path)).instruments:
        if inst.is_drum:
            drums += [Note(float(n.start), float(n.end), int(n.pitch), n.velocity / 127.0) for n in inst.notes]
            continue
        name = inst.name or pretty_midi.program_to_instrument_name(inst.program)
        tracks.setdefault(name, []).extend(
            Note(float(n.start), float(n.end), int(n.pitch), n.velocity / 127.0) for n in inst.notes)
    for notes in tracks.values():
        notes.sort(key=lambda n: (n.start, n.pitch))
    drums.sort(key=lambda n: n.start)
    return tracks, drums


def detect_solo_notes(wav: Path, instrument: str = "guitar") -> list[Note]:
    """Notes of a single-instrument recording ("guitar" or "piano"), from the model
    specialised for that instrument."""
    import contextlib
    import io
    import tempfile

    import librosa
    import torch
    from huggingface_hub import hf_hub_download
    from piano_transcription_inference import PianoTranscription, sample_rate

    # (loaded directly: the hf_midi_transcription wrapper fails on its own piano checkpoint)
    files = {"guitar": "guitar-gaps.pth", "piano": "piano.pth"}
    y, _ = librosa.load(str(wav), sr=sample_rate, mono=True)

    def run(device: str):
        with _model_lock, tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
            if (instrument, device) not in _solo_models:
                checkpoint = hf_hub_download("xavriley/midi-transcription-models", files[instrument])
                _solo_models[instrument, device] = PianoTranscription(
                    "Regress_onset_offset_frame_velocity_CRNN", device=device,
                    checkpoint_path=checkpoint, segment_samples=10 * sample_rate, batch_size=8)
            midi = Path(tmp) / "notes.mid"
            _solo_models[instrument, device].transcribe(y, str(midi))
            return _read_midi(midi)

    tracks, _ = on_best_device(run)
    low, high = (28, 96) if instrument == "guitar" else (21, 108)      # 28: baritone and 7-string guitars
    notes = [n for track in tracks.values() for n in track
             if n.end - n.start >= 0.03 and low <= n.pitch <= high]
    notes.sort(key=lambda n: (n.start, n.pitch))
    return notes


def detect_tracks(wav: Path) -> tuple[dict[str, list[Note]], list[Note]]:
    """Per-instrument transcription of a full mix (YourMT3).
    Returns ({track name: notes}, percussion hits). The SINGING track is the vocal line.
    On a solo guitar the "percussion" is body hits and muted strings."""
    import contextlib
    import io
    import os
    import tempfile

    import librosa
    import torch
    from mt3_infer import load_model

    os.environ.setdefault("MT3_CHECKPOINT_DIR", str(MODELS_DIR))
    y, _ = librosa.load(str(wav), sr=16000, mono=True)

    def run(device: str):
        with _model_lock:
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                if device not in _tracks_models:
                    _tracks_models[device] = load_model("yourmt3", device=device, cache=False)
                midi = _tracks_models[device].transcribe(y, sr=16000)
            with tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / "tracks.mid"
                midi.save(str(path))
                return _read_midi(path)

    return on_best_device(run)


#: A note's velocity once measured by `note_salience`: this many times the median is 1.
SALIENCE_RANGE = 8.0


def note_salience(wav: Path, tracks: dict[str, list[Note]]) -> dict[str, list[Note]]:
    """How much each note stands out in the recording.

    The instrument model gives every note the same strength, so nothing says which line
    carries the tune. Here each note gets the energy the recording really holds at its
    pitch and overtones while it sounds, relative to the median note of the piece
    (velocity 1 = `SALIENCE_RANGE` times the median). A lead line stands well above the
    accompaniment by that measure, whatever instrument plays it."""
    import librosa

    if not any(tracks.values()):
        return tracks
    sr, hop, per_octave, lowest = 22050, 512, 36, 24
    y, _ = librosa.load(str(wav), sr=sr, mono=True)
    spec = np.abs(librosa.cqt(y, sr=sr, hop_length=hop, fmin=librosa.midi_to_hz(lowest),
                              n_bins=8 * per_octave - 12, bins_per_octave=per_octave)).astype(np.float32)
    # each band relative to its usual level in the piece: otherwise low notes, which hold
    # the most energy, always pass for the ones that stand out
    spec /= np.median(spec, axis=1, keepdims=True) + 1e-4 * float(np.mean(spec))
    n_bins, n_frames = spec.shape
    overtones = [(0.8 ** (h - 1), int(round(per_octave * np.log2(h)))) for h in range(1, 7)]

    def energy(note: Note) -> float:
        a = int(note.start * sr / hop)
        if a >= n_frames:
            return 0.0
        b = min(n_frames, max(a + 2, int(min(note.end, note.start + 0.6) * sr / hop)))
        base = (note.pitch - lowest) * (per_octave // 12)
        total = 0.0
        for weight, offset in overtones:
            k = base + offset
            if 1 <= k < n_bins - 1:
                total += weight * float(np.mean(np.max(spec[k - 1:k + 2, a:b], axis=0)))
        return total

    measured = {name: [energy(n) for n in found] for name, found in tracks.items()}
    heard = [e for values in measured.values() for e in values if e > 0]
    if not heard:
        return tracks
    unit = float(np.median(heard)) * SALIENCE_RANGE
    return {name: [Note(n.start, n.end, n.pitch, min(1.0, e / unit)) for n, e in zip(found, measured[name])]
            for name, found in tracks.items()}


def note_features(wav: Path, notes: list[Note]) -> list[list[float]]:
    """Playing hints, note by note, measured in the audio around each note:

    - attack: strength of the attack (1 = the recording's median attack). A slurred note
      (hammer-on, pull-off) or one reached by a slide is not plucked: its attack is weak;
    - arrival: pitch offset (semitones) during the first hundredths of a second relative to the
      settled pitch. Negative: the note arrives from below (upward slide); positive: from above;
    - bend: a sustained rise in pitch during the note (semitones);
    - vibrato: amplitude of a regular pitch oscillation (semitones).

    Returns one row [attack, arrival, bend, vibrato] per note, in the order of notes."""
    import librosa

    if not notes:
        return []
    hop, per_semitone, lowest = 128, 5, 26
    y, sr = librosa.load(str(wav), sr=22050, mono=True)
    env = librosa.onset.onset_strength(y=y, sr=sr, hop_length=hop)
    spec = np.abs(librosa.cqt(y, sr=sr, hop_length=hop, fmin=librosa.midi_to_hz(lowest),
                              n_bins=per_semitone * 12 * 6, bins_per_octave=per_semitone * 12)).astype(np.float32)
    frame = hop / sr
    n_frames = min(len(env), spec.shape[1])

    def deviation(pitch: int, a: int, b: int) -> np.ndarray:
        """Offset (semitones) of the spectral peak from the nominal pitch, frame by frame."""
        center = (pitch - lowest) * per_semitone
        lo, hi = center - 6, center + 7                    # ± 1.2 semitone: excludes neighbouring notes
        if lo < 1 or hi >= spec.shape[0] - 1 or b <= a:
            return np.zeros(0)
        band = spec[lo:hi, a:b]
        k = band.argmax(axis=0)
        cols = np.arange(band.shape[1])
        inner = np.clip(k, 1, band.shape[0] - 2)
        left, mid, right = band[inner - 1, cols], band[inner, cols], band[inner + 1, cols]
        denom = left - 2 * mid + right
        shift = np.where(np.abs(denom) > 1e-9, 0.5 * (left - right) / np.where(np.abs(denom) > 1e-9, denom, 1), 0.0)
        return (inner + np.clip(shift, -0.5, 0.5) + lo - center) / per_semitone

    rows = []
    strengths = []
    for n in notes:
        i = int(round(n.start / frame))
        a, b = max(0, i - 4), min(n_frames, i + 8)
        strengths.append(float(env[a:b].max()) if b > a else 0.0)
    ref = float(np.median(strengths)) or 1.0
    for n, strength in zip(notes, strengths):
        i0 = min(n_frames, max(0, int(round(n.start / frame))))
        i1 = min(n_frames, int(round(min(n.end, n.start + 1.5) / frame)))
        dev = deviation(n.pitch, i0, i1)
        arrival = bend = vibrato = 0.0
        if len(dev) >= 14:
            settled = float(np.median(dev[8:]))
            arrival = float(np.median(dev[:6])) - settled
            if len(dev) >= 30:
                smooth = np.convolve(dev - settled, np.ones(9) / 9, mode="valid")
                tail = smooth[12:]
                if len(tail):
                    bend = float(max(0.0, np.percentile(tail, 80)))      # a sustained rise, not a lone spike
                if len(dev) >= 60:
                    wobble = (dev - settled)[10:] - np.convolve(dev - settled, np.ones(31) / 31, mode="same")[10:]
                    crossings = int(np.sum(np.diff(np.sign(wobble)) != 0))
                    rate = crossings / 2 / (len(wobble) * frame)                # oscillations per second
                    if 3.5 <= rate <= 9:
                        vibrato = float((np.percentile(wobble, 90) - np.percentile(wobble, 10)) / 2)
        rows.append([round(strength / ref, 3), round(arrival, 2), round(bend, 2), round(vibrato, 2)])
    return rows


@dataclass
class Beats:
    times: np.ndarray                       # beat times (s)
    downbeats: list[int] = field(default_factory=list)   # indices of the downbeats
    beats_per_bar: int = 4
    reliable: bool = False                  # True when bars and meter were actually detected
    tracker: str = "librosa"


_beat_models: dict = {}


def beat_tracker_available() -> bool:
    import importlib.util
    return all(importlib.util.find_spec(m) for m in ("beat_this", "torch", "soundfile"))


def _beats_neural(wav: Path) -> Beats | None:
    """Beats and downbeats from the beat_this model."""
    import soundfile as sf
    import torch

    y, sr = sf.read(str(wav), dtype="float32", always_2d=True)

    def run(device: str):
        with _model_lock:
            if device not in _beat_models:
                from beat_this.inference import Audio2Beats
                _beat_models[device] = Audio2Beats(checkpoint_path="final0", device=device, dbn=False)
            return _beat_models[device](y.mean(axis=1), sr)

    beats, downbeats = on_best_device(run)
    beats, downbeats = np.asarray(beats, float), np.asarray(downbeats, float)
    if len(beats) < 8 or np.any(np.diff(beats) <= 0):
        return None
    idx = [int(np.argmin(np.abs(beats - d))) for d in downbeats]
    per_bar = 4
    lengths = np.diff(idx) if len(idx) >= 3 else np.array([], dtype=int)
    lengths = lengths[(lengths >= 2) & (lengths <= 7)]
    if len(lengths):
        per_bar = int(np.bincount(lengths).argmax())
    return Beats(beats, idx, per_bar, reliable=len(lengths) >= 2, tracker="beat_this")


def _beats_classic(wav: Path) -> Beats:
    """Fallback (librosa): no bar detection."""
    import librosa

    y, sr = librosa.load(str(wav), sr=22050, mono=True)
    duration = len(y) / sr
    regular = Beats(np.arange(0.0, max(duration, 2.0) + 0.5, 0.5))      # 120 beats per minute
    try:
        tempo, beats = librosa.beat.beat_track(y=y, sr=sr, units="time")
    except Exception:
        return regular
    bpm = float(np.atleast_1d(tempo)[0])
    beats = np.asarray(beats, dtype=float)
    if len(beats) < 4 or not (30 <= bpm <= 300):
        return regular
    # This tracker is often off by a factor of 2: bring it back to 70-160 BPM,
    # keeping every other beat (those with the strongest attacks).
    envelope = librosa.onset.onset_strength(y=y, sr=sr)
    while bpm > 160 and len(beats) >= 8:
        frames = librosa.time_to_frames(beats, sr=sr).clip(0, len(envelope) - 1)
        strength = envelope[frames]
        phase = 0 if strength[0::2].mean() >= strength[1::2].mean() else 1
        beats = beats[phase::2]
        bpm /= 2
    while bpm < 70 and len(beats) >= 2:
        beats = np.sort(np.concatenate([beats, (beats[:-1] + beats[1:]) / 2]))
        bpm *= 2
    return Beats(beats)


def detect_beats(wav: Path) -> Beats:
    """Beats, meter and downbeats. Never raises: as a last resort, a steady pulse at 120."""
    if beat_tracker_available():
        try:
            found = _beats_neural(wav)
            if found is not None:
                # safeguard: beats that are sometimes long, sometimes short betray a lost tracker
                # (it happens on some compound rhythms); the classic tracker, which
                # imposes a steady tempo, is then safer
                gaps = np.diff(found.times)
                spread = float(np.median(np.abs(gaps - np.median(gaps))) / np.median(gaps))
                if spread <= 0.1:
                    return found
            # no pulse found, or an irregular one: classic tracker, flagged as a fallback
            fallback = _beats_classic(wav)
            fallback.tracker = "repli"
            return fallback
        except Exception:
            logging.getLogger("guitab").warning("beat_this failed, falling back to librosa", exc_info=True)
    try:
        return _beats_classic(wav)
    except Exception:
        logging.getLogger("guitab").warning("librosa failed, using a steady pulse", exc_info=True)
        return Beats(np.arange(0.0, 600.0, 0.5))


# ------------------------------------------------------------------ weights, ahead of time
def _fetch_separation() -> None:
    from demucs.pretrained import get_model
    get_model("htdemucs_6s")


def _fetch_beats() -> None:
    from beat_this.inference import Audio2Beats
    Audio2Beats(checkpoint_path="final0", device="cpu", dbn=False)


def _fetch_solo() -> None:
    from huggingface_hub import hf_hub_download
    for name in ("guitar-gaps.pth", "piano.pth"):
        hf_hub_download("xavriley/midi-transcription-models", name)


def _fetch_tracks() -> None:
    import contextlib
    import io
    import os
    if any((MODELS_DIR / "yourmt3").glob("**/*.ckpt")) or any((MODELS_DIR / "yourmt3").glob("**/*.pth")):
        return
    from mt3_infer import load_model
    os.environ.setdefault("MT3_CHECKPOINT_DIR", str(MODELS_DIR))
    with contextlib.redirect_stdout(io.StringIO()):
        load_model("yourmt3", device="cpu", cache=False)


#: What `guitab_engine fetch` downloads, smallest first.
WEIGHTS = [("separation", _fetch_separation), ("beats", _fetch_beats), ("solo", _fetch_solo), ("tracks", _fetch_tracks)]
