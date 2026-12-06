"""Extraction audio (ffmpeg), séparation optionnelle de la guitare (demucs),
détection des notes (basic-pitch) et du tempo (librosa)."""
from __future__ import annotations

import logging
import subprocess
import sys
import threading
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np

logging.getLogger().setLevel(logging.ERROR)  # basic-pitch est bavard à l'import

GUITAR_MIN_HZ = 75.0     # un peu sous le mi grave (82 Hz), couvre le drop D
GUITAR_MAX_HZ = 1400.0   # ~ case 24 de la corde aiguë


@dataclass
class Note:
    start: float      # secondes
    end: float
    pitch: int        # numéro MIDI
    velocity: float   # 0..1


class UserError(RuntimeError):
    """Erreur dont le message est destiné à l'utilisateur (en français, avec la marche à suivre)."""


def ffmpeg_available() -> bool:
    import shutil
    return bool(shutil.which("ffmpeg") and shutil.which("ffprobe"))


def probe_duration(src: Path) -> float | None:
    """Durée de la piste son en secondes (None si illisible)."""
    cmd = ["ffprobe", "-v", "error", "-select_streams", "a:0", "-show_entries",
           "format=duration", "-of", "default=nw=1:nk=1", str(src)]
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=60).stdout.strip()
        return float(out.splitlines()[0])
    except Exception:
        return None


def extract_audio(src: Path, dst: Path, start: float | None = None, end: float | None = None,
                  sample_rate: int = 44100) -> Path:
    """Convertit n'importe quel fichier audio/vidéo en WAV stéréo (éventuellement un extrait)."""
    if not ffmpeg_available():
        raise UserError("ffmpeg n'est pas installé sur cet ordinateur : il est indispensable pour "
                        "lire les fichiers. Installez-le (https://ffmpeg.org) puis relancez Guitab.")
    cmd = ["ffmpeg", "-y", "-v", "error"]
    if start:
        cmd += ["-ss", f"{start:.3f}"]
    if end:
        cmd += ["-to", f"{end:.3f}"]
    cmd += ["-i", str(src), "-vn", "-ac", "2", "-ar", str(sample_rate), str(dst)]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=1800)
    except subprocess.TimeoutExpired:
        raise UserError("La lecture du fichier a pris trop de temps. Essayez avec un extrait plus court.")
    if proc.returncode != 0 or not dst.exists() or dst.stat().st_size < 2000:
        raise UserError("Ce fichier n'est pas un audio ou une vidéo lisible, ou il ne contient pas de "
                        "son (sur l'extrait demandé). Essayez un autre fichier (MP3, WAV, MP4…).")
    return dst


def make_preview(wav: Path, dst: Path) -> Path | None:
    """Version compressée pour réécouter l'original dans le navigateur."""
    cmd = ["ffmpeg", "-y", "-v", "error", "-i", str(wav), "-b:a", "128k", str(dst)]
    try:
        subprocess.run(cmd, capture_output=True, timeout=600)
    except Exception:
        return None
    return dst if dst.exists() and dst.stat().st_size > 0 else None


def demucs_available() -> bool:
    import importlib.util
    return all(importlib.util.find_spec(m) for m in ("demucs", "torch", "soundfile"))


STEM_GROUPS = {
    "melodie": ("vocals",),
    "basse": ("bass",),
    "accompagnement": ("guitar", "piano", "other"),
}


def separate_stems(wav: Path, out_dir: Path) -> dict[str, tuple[Path, float]]:
    """Sépare le morceau avec demucs (modèle 6 pistes) en trois groupes :
    chant, basse, accompagnement (guitare + piano + reste ; la batterie est jetée).
    Renvoie pour chacun (fichier WAV, part de l'énergie du morceau entre 0 et 1)."""
    import soundfile as sf
    import torch
    from demucs.apply import apply_model
    from demucs.pretrained import get_model

    model = get_model("htdemucs_6s")
    model.eval()
    data, sr = sf.read(str(wav), dtype="float32", always_2d=True)
    if sr != model.samplerate:
        raise UserError(f"Fréquence d'échantillonnage inattendue : {sr} Hz")
    mix = torch.from_numpy(data.T.copy())
    if mix.shape[0] == 1:
        mix = mix.repeat(2, 1)
    ref = mix.mean(0)
    mean, std = ref.mean(), ref.std() + 1e-8
    stems = None
    for device in (["cuda"] if torch.cuda.is_available() else []) + ["cpu"]:
        try:
            with torch.no_grad():
                # shifts=0 : résultat identique d'une fois sur l'autre
                stems = apply_model(model, ((mix - mean) / std)[None], device=device, shifts=0,
                                    split=True, overlap=0.25)[0]
            break
        except RuntimeError:          # typiquement : mémoire de la carte graphique saturée
            if device == "cpu":
                raise
        finally:
            if device == "cuda":
                torch.cuda.empty_cache()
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


def _youtube_error(message: str) -> str:
    low = message.lower()
    if "unavailable" in low or "private" in low or "removed" in low or "terminated" in low:
        return "Cette vidéo n'est pas disponible (privée, supprimée ou bloquée dans votre pays)."
    if "sign in" in low or "age" in low or "confirm" in low:
        return ("YouTube demande une connexion pour cette vidéo (limite d'âge ou vérification). "
                "Téléchargez-la autrement puis déposez le fichier ici.")
    if "getaddrinfo" in low or "timed out" in low or "connection" in low or "resolve" in low:
        return "Impossible de joindre YouTube. Vérifiez votre connexion Internet et réessayez."
    return ("Le téléchargement depuis YouTube a échoué. YouTube change souvent : mettez à jour le "
            "module avec « Mettre à jour.bat », ou déposez directement le fichier audio. "
            f"(Détail : {message[:160]})")


def download_youtube(url: str, out_dir: Path, max_minutes: int = 20) -> tuple[Path, str]:
    """Télécharge la piste son d'une vidéo YouTube. Renvoie (fichier, titre)."""
    try:
        import yt_dlp
    except ImportError:
        raise UserError("Le module de téléchargement YouTube (yt-dlp) n'est pas installé. "
                        "Déposez plutôt le fichier audio ou vidéo.")
    if not is_youtube_url(url):
        raise UserError("Ce lien n'est pas un lien YouTube valide. Il doit ressembler à "
                        "https://www.youtube.com/watch?v=… ou https://youtu.be/…")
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
        raise UserError(_youtube_error(str(exc).replace("ERROR: ", "")))
    files = [f for f in out_dir.glob("source.*") if f.suffix != ".part"]
    if not info or not files:
        raise UserError(f"Cette vidéo dépasse {max_minutes} minutes ou c'est un direct : "
                        "elle ne peut pas être transcrite. Choisissez une vidéo plus courte.")
    return files[0], str(info.get("title") or "YouTube")


logging.getLogger("guitab.youtube").setLevel(logging.CRITICAL)   # les erreurs sont relayées par exception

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
    """Détecte les notes jouées. sensitivity : 0 (strict) .. 1 (capte tout)."""
    from basic_pitch.inference import predict

    sensitivity = min(1.0, max(0.0, sensitivity))
    _, _, events = predict(
        str(wav),
        _get_model(),
        onset_threshold=0.85 - 0.5 * sensitivity,   # 0.6 par défaut
        frame_threshold=0.45 - 0.3 * sensitivity,   # 0.3 par défaut
        minimum_note_length=90.0,
        minimum_frequency=fmin,
        maximum_frequency=fmax,
        melodia_trick=melodia,   # utile pour le chant (attaques douces) ; ailleurs, invente des notes
    )
    notes = [Note(float(s), float(e), int(p), float(a)) for s, e, p, a, *_ in events]
    notes.sort(key=lambda n: (n.start, n.pitch))
    return clean_notes(notes) if clean else notes


def track_line(wav: Path, fmin: float, fmax: float, min_note: float = 0.09) -> tuple[list[Note], float]:
    """Suit une ligne à une seule voix (chant, basse) avec un détecteur de hauteur fondamentale
    (pYIN), plus adapté à cela que le détecteur polyphonique, et la découpe en notes.

    Seuls les passages où la hauteur est *stable* deviennent des notes : les glissés entre deux
    notes, les attaques criées et les chœurs flous sont ignorés plutôt que transformés en
    fausses notes. Renvoie (notes, confiance 0..1) ; la confiance dit à quel point les hauteurs
    tenues tombent sur des notes précises (proche de 0 : voix parlée, criée, ou plusieurs voix)."""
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

    smooth = midi.copy()                                  # lissage du vibrato
    filled = np.interp(np.arange(len(midi)), np.flatnonzero(ok), midi[ok])
    smooth[ok] = median_filter(filled, size=5)[ok]

    # passages stables : la hauteur bouge de moins d'un quart de demi-ton d'une trame à l'autre
    # et ne s'éloigne pas de plus de 0,7 demi-ton du début du passage
    runs: list[tuple[int, int, float]] = []               # (début, fin exclue, hauteur médiane)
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

    # accordage : si les hauteurs tenues se regroupent autour d'un même écart au demi-ton
    # (enregistrement accordé plus haut ou plus bas), on corrige cet écart avant d'arrondir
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
            prev.end = t1                                  # même note, simplement interrompue
            continue
        notes.append(Note(t0, t1, pitch, level))
    return notes, confidence


def monophonic(notes: list[Note], merge_gap: float = 0.06) -> list[Note]:
    """Réduit à une seule ligne (chant, basse) : une note à la fois, la plus forte l'emporte."""
    line: list[Note] = []
    for n in sorted(notes, key=lambda n: (n.start, -n.velocity)):
        n = Note(n.start, n.end, n.pitch, n.velocity)
        if line:
            prev = line[-1]
            if n.start - prev.start < 0.05:            # simultanées : la plus forte est déjà là
                continue
            if n.pitch == prev.pitch and n.start - prev.end < merge_gap:
                prev.end = max(prev.end, n.end)         # même note morcelée (vibrato)
                continue
            if n.start < prev.end:
                if n.velocity < 0.6 * prev.velocity and n.end <= prev.end:
                    continue                            # petit parasite sous une note tenue
                prev.end = n.start
        line.append(n)
    return [n for n in line if n.end - n.start >= 0.07]


_HARMONICS = (12, 19, 24, 28, 31, 34, 36)   # intervalles des harmoniques 2 à 8
_SIMULTANEOUS = 0.06                         # secondes


def clean_notes(notes: list[Note]) -> list[Note]:
    """Retire les fausses détections typiques : harmoniques prises pour des notes,
    cordes qui résonnent re-détectées à l'attaque suivante, petits parasites."""
    notes = sorted(notes, key=lambda n: (n.start, n.pitch))
    kept: list[Note] = []
    last_by_pitch: dict[int, Note] = {}
    for i, n in enumerate(notes):
        together = [m for m in notes[max(0, i - 12): i + 13]
                    if m is not n and abs(m.start - n.start) <= _SIMULTANEOUS]
        # 1. harmonique d'une note plus grave et nettement plus forte
        if any(n.pitch - m.pitch in _HARMONICS and n.velocity < 0.5 * m.velocity for m in together):
            continue
        # 2. parasite : court et faible, ou noyé sous les notes jouées en même temps
        if n.end - n.start < 0.15 and n.velocity < 0.45:
            continue
        if any(n.velocity < 0.4 * m.velocity for m in together):
            continue
        # 3. corde encore en train de sonner, re-détectée quand une autre note est attaquée
        prev = last_by_pitch.get(n.pitch)
        if (prev is not None and n.start - prev.end < 0.08
                and n.end - n.start < 0.35          # une résonance s'éteint vite
                and n.velocity < 0.8 * prev.velocity
                and any(m.velocity > n.velocity and m.pitch != n.pitch for m in together)):
            prev.end = max(prev.end, n.end)
            continue
        kept.append(n)
        last_by_pitch[n.pitch] = n
    return kept


# ------------------------------------------------------------ modèles spécialisés
# Deux modèles complètent le détecteur généraliste (basic-pitch) :
# - un modèle entraîné sur la guitare seule (bien plus juste sur le fingerstyle dense) ;
# - YourMT3, qui reconnaît les instruments d'un morceau complet et transcrit le chant.
# Tous deux sont optionnels : s'ils manquent, la transcription continue sans eux.

MODELS_DIR = Path(__file__).resolve().parent.parent / "modeles"
SINGING = "Singing Voice"
_solo_models: dict = {}
_tracks_model = None


def guitar_model_available() -> bool:
    import importlib.util
    return all(importlib.util.find_spec(m) for m in ("piano_transcription_inference", "huggingface_hub", "torch"))


def tracks_model_available() -> bool:
    import importlib.util
    return all(importlib.util.find_spec(m) for m in ("mt3_infer", "torch", "transformers"))


def _read_midi(path: Path) -> tuple[dict[str, list[Note]], list[Note]]:
    """Notes par piste d'un fichier MIDI, et frappes de percussion (pitch = numéro de l'instrument)."""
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
    """Notes d'un enregistrement d'un seul instrument (« guitar » ou « piano »), avec le
    modèle spécialisé pour cet instrument."""
    import contextlib
    import io
    import tempfile

    import librosa
    import torch
    from huggingface_hub import hf_hub_download
    from piano_transcription_inference import PianoTranscription, sample_rate

    # (chargement direct : l'enveloppe hf_midi_transcription échoue sur son propre modèle piano)
    files = {"guitar": "guitar-gaps.pth", "piano": "piano.pth"}
    with _model_lock:
        if instrument not in _solo_models:
            with contextlib.redirect_stdout(io.StringIO()):
                checkpoint = hf_hub_download("xavriley/midi-transcription-models", files[instrument])
                _solo_models[instrument] = PianoTranscription(
                    "Regress_onset_offset_frame_velocity_CRNN",
                    device="cuda" if torch.cuda.is_available() else "cpu",
                    checkpoint_path=checkpoint, segment_samples=10 * sample_rate, batch_size=8)
        y, _ = librosa.load(str(wav), sr=sample_rate, mono=True)
        with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
            midi = Path(tmp) / "notes.mid"
            try:
                _solo_models[instrument].transcribe(y, str(midi))
            finally:
                if torch.cuda.is_available():
                    torch.cuda.empty_cache()
            tracks, _ = _read_midi(midi)
    low, high = (28, 96) if instrument == "guitar" else (21, 108)      # 28 : guitares baryton et 7 cordes
    notes = [n for track in tracks.values() for n in track
             if n.end - n.start >= 0.03 and low <= n.pitch <= high]
    notes.sort(key=lambda n: (n.start, n.pitch))
    return notes


def detect_tracks(wav: Path) -> tuple[dict[str, list[Note]], list[Note]]:
    """Transcription par instrument d'un morceau complet (YourMT3).
    Renvoie ({nom de piste: notes}, frappes de percussion). La piste SINGING est le chant.
    Sur une guitare seule, les « percussions » sont les frappes sur la caisse et les cordes étouffées."""
    import contextlib
    import io
    import os
    import tempfile

    import librosa
    import torch
    from mt3_infer import load_model

    global _tracks_model
    os.environ.setdefault("MT3_CHECKPOINT_DIR", str(MODELS_DIR))
    with _model_lock:
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            if _tracks_model is None:
                _tracks_model = load_model("yourmt3", device="cuda" if torch.cuda.is_available() else "cpu")
            y, _ = librosa.load(str(wav), sr=16000, mono=True)
            try:
                midi = _tracks_model.transcribe(y, sr=16000)
            finally:
                if torch.cuda.is_available():
                    torch.cuda.empty_cache()
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "pistes.mid"
            midi.save(str(path))
            return _read_midi(path)


def note_features(wav: Path, notes: list[Note]) -> list[list[float]]:
    """Indices de technique de jeu, note par note, relevés dans le son autour de chaque note :

    - attaque : force de l'attaque (1 = attaque médiane du morceau). Une note liée (hammer-on,
      pull-off) ou atteinte par un glissé n'est pas pincée : son attaque est faible ;
    - arrivée : écart de hauteur (demi-tons) pendant les premiers centièmes de seconde par rapport à
      la hauteur stable. Négatif : la note arrive par en dessous (glissé montant) ; positif : par
      au-dessus ;
    - bend : montée de hauteur tenue en cours de note (demi-tons) ;
    - vibrato : amplitude d'une oscillation régulière de la hauteur (demi-tons).

    Renvoie une ligne [attaque, arrivée, bend, vibrato] par note, dans l'ordre de notes."""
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
        """Écart (demi-tons) du pic spectral par rapport à la hauteur nominale, trame par trame."""
        center = (pitch - lowest) * per_semitone
        lo, hi = center - 6, center + 7                    # ± 1,2 demi-ton : sans les notes voisines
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
                    bend = float(max(0.0, np.percentile(tail, 80)))      # montée tenue, pas un pic isolé
                if len(dev) >= 60:
                    wobble = (dev - settled)[10:] - np.convolve(dev - settled, np.ones(31) / 31, mode="same")[10:]
                    crossings = int(np.sum(np.diff(np.sign(wobble)) != 0))
                    rate = crossings / 2 / (len(wobble) * frame)                # oscillations par seconde
                    if 3.5 <= rate <= 9:
                        vibrato = float((np.percentile(wobble, 90) - np.percentile(wobble, 10)) / 2)
        rows.append([round(strength / ref, 3), round(arrival, 2), round(bend, 2), round(vibrato, 2)])
    return rows


def credible_melody(notes: list[Note] | None) -> bool:
    """Une vraie mélodie avance surtout par petits intervalles. Une ligne qui saute sans cesse
    de plus d'une quinte n'en est pas une (résidus d'instruments dans la piste « chant »)."""
    if not notes or len(notes) < 8:
        return False
    pitches = [n.pitch for n in sorted(notes, key=lambda n: n.start)]
    jumps = [abs(b - a) for a, b in zip(pitches, pitches[1:])]
    return sum(j > 7 for j in jumps) <= 0.2 * len(jumps)


@dataclass
class Beats:
    times: np.ndarray                       # instants des temps (s)
    downbeats: list[int] = field(default_factory=list)   # indices des premiers temps de mesure
    beats_per_bar: int = 4
    reliable: bool = False                  # True si mesures et métrique ont été réellement détectées
    tracker: str = "librosa"


_beat_model = None


def beat_tracker_available() -> bool:
    import importlib.util
    return all(importlib.util.find_spec(m) for m in ("beat_this", "torch", "soundfile"))


def _beats_neural(wav: Path) -> Beats | None:
    """Temps et premiers temps de mesure avec le modèle beat_this."""
    global _beat_model
    import soundfile as sf
    import torch

    with _model_lock:
        if _beat_model is None:
            from beat_this.inference import Audio2Beats
            device = "cuda" if torch.cuda.is_available() else "cpu"
            _beat_model = Audio2Beats(checkpoint_path="final0", device=device, dbn=False)
        y, sr = sf.read(str(wav), dtype="float32", always_2d=True)
        beats, downbeats = _beat_model(y.mean(axis=1), sr)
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
    """Solution de repli (librosa) : pas de détection des mesures."""
    import librosa

    y, sr = librosa.load(str(wav), sr=22050, mono=True)
    duration = len(y) / sr
    regular = Beats(np.arange(0.0, max(duration, 2.0) + 0.5, 0.5))      # 120 à la noire
    try:
        tempo, beats = librosa.beat.beat_track(y=y, sr=sr, units="time")
    except Exception:
        return regular
    bpm = float(np.atleast_1d(tempo)[0])
    beats = np.asarray(beats, dtype=float)
    if len(beats) < 4 or not (30 <= bpm <= 300):
        return regular
    # Ce suivi se trompe souvent d'un facteur 2 : on ramène vers 70-160 BPM,
    # en gardant un temps sur deux (ceux où les attaques sont les plus marquées).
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
    """Temps, métrique et premiers temps des mesures. Ne lève jamais d'erreur :
    en dernier recours, une pulsation régulière à 120."""
    if beat_tracker_available():
        try:
            found = _beats_neural(wav)
            if found is not None:
                # garde-fou : des temps tantôt longs, tantôt courts trahissent un suivi perdu
                # (cela arrive sur certains rythmes ternaires) ; le suivi classique, qui
                # impose un tempo régulier, est alors plus sûr
                gaps = np.diff(found.times)
                spread = float(np.median(np.abs(gaps - np.median(gaps))) / np.median(gaps))
                if spread <= 0.1:
                    return found
            # pulsation introuvable ou irrégulière : suivi classique, signalé comme repli
            fallback = _beats_classic(wav)
            fallback.tracker = "repli"
            return fallback
        except Exception:
            logging.getLogger("guitab").warning("beat_this a échoué, repli sur librosa", exc_info=True)
    try:
        return _beats_classic(wav)
    except Exception:
        logging.getLogger("guitab").warning("librosa a échoué, pulsation régulière", exc_info=True)
        return Beats(np.arange(0.0, 600.0, 0.5))


# Profils de Krumhansl : poids de chaque degré dans une tonalité majeure / mineure
_MAJOR = np.array([6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88])
_MINOR = np.array([6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17])


def estimate_key(notes: list[Note]) -> tuple[int, bool] | None:
    """Tonalité probable : (tonique 0..11, majeur ?)."""
    if len(notes) < 12:
        return None
    histogram = np.zeros(12)
    for n in notes:
        histogram[n.pitch % 12] += (n.end - n.start) * n.velocity
    if histogram.sum() <= 0:
        return None
    best, best_score = None, -2.0
    for tonic in range(12):
        for major, profile in ((True, _MAJOR), (False, _MINOR)):
            score = float(np.corrcoef(histogram, np.roll(profile, tonic))[0, 1])
            if score > best_score:
                best, best_score = (tonic, major), score
    return best
