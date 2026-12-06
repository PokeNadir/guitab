"""Chaîne complète, en deux temps :

1. analyze()  — lourd, une fois par morceau : extraction du son, séparation des instruments,
   détection des temps et des notes. Le résultat est enregistré (analysis.json).
2. build()    — instantané : construit la tablature à partir de l'analyse et des réglages.
   Changer un réglage (accordage, capo, difficulté, mesure…) ne relance donc que build().

Chaque étape fragile a une solution de repli ; ce qui n'a pas pu être fait est signalé
dans une liste d'avertissements plutôt que de faire échouer la transcription."""
from __future__ import annotations

import json
import logging
import tempfile
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Callable

import numpy as np

from . import arrange, audio, edits, fingering, render
from . import melody as melody_line
from .audio import Note, UserError

log = logging.getLogger("guitab")

FINGERSTYLE, FAITHFUL, AUTO = "fingerstyle", "fidele", "auto"
MAX_MINUTES = 12            # au-delà, on demande de choisir un extrait
MIN_SECONDS = 3
ANALYSIS_VERSION = 2

# Ce que chaque niveau autorise : dernière case (depuis le capo), écart de la main,
# délai minimal entre deux attaques (s), notes attaquées ensemble, prix d'une note
# d'accompagnement sacrifiée pour épargner un déplacement de la main, temps (s) qu'il faut laisser
# à la main pour un déplacement de plus de quatre cases.
LEVELS = {
    arrange.BEGINNER: {"frets": 5, "reach": 3, "gap": 0.30, "together": 2, "drop": 1.5, "move": 1.0},
    arrange.MEDIUM: {"frets": 9, "reach": 4, "gap": 0.20, "together": 3, "drop": 2.5, "move": 0.5},
    arrange.ADVANCED: {"frets": 14, "reach": 4, "gap": 0.13, "together": 5, "drop": 4.0, "move": 0.3},
}

METERS = {"2/4": (2, False), "3/4": (3, False), "4/4": (4, False),
          "6/8": (2, True), "9/8": (3, True), "12/8": (4, True)}


class Cancelled(Exception):
    pass


@dataclass
class Options:
    """Réglages de construction de la tablature (tous modifiables après coup)."""
    mode: str = AUTO                 # auto | fingerstyle | fidele
    level: str = arrange.MEDIUM      # debutant | intermediaire | avance
    tuning: str = "standard"         # clé de fingering.TUNINGS, ou « auto » (le plus adapté au morceau)
    capo: str = "0"                  # "auto" ou "0".."9"
    meter: str = "auto"              # auto | 2/4 | 3/4 | 4/4 | 6/8 | 9/8 | 12/8
    tempo: str = "auto"              # auto | double | moitie
    grid: str = "auto"               # auto | croche | double
    octave: str = "auto"             # auto | -1 | 0 | 1  (mélodie)
    separate: bool = True            # mode fidèle : retirer chant, basse et batterie
    source: str = "auto"             # auto | guitare | piano | ensemble : d'où viennent les notes
    tracks: str = ""                 # instruments à garder (noms séparés par « | ») ; vide = tous
    percussion: bool = True          # guitare seule : écrire les frappes et notes étouffées (X)

    @classmethod
    def from_dict(cls, data: dict) -> "Options":
        """Valide des réglages venus de l'extérieur ; toute valeur inconnue reprend le défaut."""
        d = cls()
        choices = {
            "mode": (AUTO, FINGERSTYLE, FAITHFUL),
            "level": (arrange.BEGINNER, arrange.MEDIUM, arrange.ADVANCED),
            "tuning": ("auto",) + tuple(fingering.TUNINGS),
            "capo": ("auto",) + tuple(str(i) for i in range(10)),
            "meter": ("auto",) + tuple(METERS),
            "tempo": ("auto", "double", "moitie"),
            "grid": ("auto", "croche", "double"),
            "octave": ("auto", "-1", "0", "1"),
            "source": ("auto", "guitare", "piano", "ensemble"),
        }
        for key, allowed in choices.items():
            value = str(data.get(key, getattr(d, key))).strip().lower()
            if value in allowed:
                setattr(d, key, value)
        names = [t.strip() for t in str(data.get("tracks", "")).split("|")]
        d.tracks = "|".join(t for t in names if t in TRACK_LABELS)
        hits = data.get("percussion", d.percussion)
        d.percussion = hits if isinstance(hits, bool) else str(hits).lower() in ("1", "true", "on", "oui")
        sep = data.get("separate", d.separate)
        d.separate = sep if isinstance(sep, bool) else str(sep).lower() in ("1", "true", "on", "oui")
        return d


# ------------------------------------------------------------------ analyse

def _pack(notes: list[Note] | None) -> list | None:
    if notes is None:
        return None
    return [[round(n.start, 4), round(n.end, 4), n.pitch, round(n.velocity, 3)] for n in notes]


def _unpack(rows: list | None) -> list[Note] | None:
    if rows is None:
        return None
    return [Note(float(a), float(b), int(p), float(v)) for a, b, p, v in rows]


def analyze(src: Path, job_dir: Path, *, sensitivity: float = 0.5, start: float | None = None,
            end: float | None = None, progress: Callable[[str, float], None] = lambda m, f: None,
            check: Callable[[], None] = lambda: None) -> dict:
    """Analyse le morceau et enregistre job_dir/analysis.json. check() peut lever Cancelled."""
    src, job_dir = Path(src), Path(job_dir)
    job_dir.mkdir(parents=True, exist_ok=True)
    warnings: list[str] = []
    sensitivity = float(min(1.0, max(0.0, sensitivity)))
    if start is not None and end is not None and end <= start:
        raise UserError("L'extrait demandé est vide : la fin doit être après le début.")

    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        progress("Lecture du fichier…", 0.03)
        total = audio.probe_duration(src)
        span = (min(end, total) if end and total else (end or total or 0)) - (start or 0)
        if total is not None and start and start >= total:
            raise UserError("Le début de l'extrait est après la fin du morceau.")
        if span and span > MAX_MINUTES * 60:
            raise UserError(
                f"Ce morceau dure plus de {MAX_MINUTES} minutes. Ouvrez « Réglages avancés » et "
                "choisissez un extrait (début et fin) pour transcrire le passage qui vous intéresse.")
        wav = audio.extract_audio(src, tmp / "audio.wav", start, end)
        import soundfile as sf
        info = sf.info(str(wav))
        duration = info.frames / info.samplerate
        if duration < MIN_SECONDS:
            raise UserError(f"Cet extrait est trop court ({duration:.1f} s). Il faut au moins "
                            f"{MIN_SECONDS} secondes de musique.")
        if duration > MAX_MINUTES * 60 + 5:
            raise UserError(
                f"Ce morceau dure plus de {MAX_MINUTES} minutes. Ouvrez « Réglages avancés » et "
                "choisissez un extrait (début et fin).")
        data, _ = sf.read(str(wav), dtype="float32", frames=min(info.frames, info.samplerate * 600))
        if float(np.abs(data).max()) < 1e-3:
            raise UserError("Ce fichier ne contient que du silence.")
        del data
        audio.make_preview(wav, job_dir / "ecoute.mp3")
        check()

        progress("Détection du tempo et des mesures…", 0.10)
        beats = audio.detect_beats(wav)
        if beats.tracker == "repli":
            warnings.append("Le rythme de ce morceau est inhabituel : les mesures n'ont pas pu être "
                            "repérées, la mesure est supposée à 4 temps. Corrigez-la si besoin dans "
                            "les réglages (« Mesure »).")
        elif beats.tracker != "beat_this":
            warnings.append("Le module de détection des mesures n'est pas disponible : le tempo est "
                            "estimé plus grossièrement et la mesure est supposée à 4 temps. "
                            "Corrigez-la si besoin dans les réglages.")
        elif not beats.reliable:
            warnings.append("Les mesures n'ont pas pu être repérées avec certitude : vérifiez la "
                            "mesure et le tempo dans les réglages.")
        check()

        stems = None
        if audio.demucs_available():
            progress("Séparation des instruments (chant, basse, accompagnement)…", 0.20)
            try:
                stems = audio.separate_stems(wav, tmp / "stems")
            except Exception:
                log.warning("séparation impossible", exc_info=True)
                warnings.append("La séparation des instruments a échoué (mémoire insuffisante ou modèle "
                                "non téléchargé) : la tablature est construite à partir du son complet, "
                                "elle sera moins précise.")
        else:
            warnings.append("Le module de séparation des instruments n'est pas installé : mélodie et "
                            "basse sont déduites des notes aiguës et graves.")
        check()

        notes: dict[str, list[Note] | None] = {"melodie": None, "basse": None, "accompagnement": None}
        melody_confidence = None
        shares = {}
        if stems:
            shares = {k: round(v[1], 3) for k, v in stems.items()}
            if stems["melodie"][1] > 0.08:
                progress("Détection de la mélodie chantée…", 0.55)
                try:
                    found, melody_confidence = audio.track_line(stems["melodie"][0], 80, 1100)
                except Exception:
                    log.warning("suivi de la mélodie impossible, méthode de secours", exc_info=True)
                    found = audio.monophonic(audio.detect_notes(
                        stems["melodie"][0], min(1.0, sensitivity + 0.2), fmin=80, fmax=1100,
                        clean=False, melodia=True))
                notes["melodie"] = found if len(found) >= 8 else None
            check()
            if stems["basse"][1] > 0.03:
                progress("Détection de la ligne de basse…", 0.65)
                try:
                    found, _ = audio.track_line(stems["basse"][0], 30, 330, min_note=0.12)
                except Exception:
                    log.warning("suivi de la basse impossible, méthode de secours", exc_info=True)
                    found = audio.monophonic(audio.detect_notes(
                        stems["basse"][0], sensitivity, fmin=30, fmax=330, clean=False))
                notes["basse"] = found if len(found) >= 4 else None
            check()
            progress("Détection des notes de l'accompagnement…", 0.75)
            notes["accompagnement"] = audio.detect_notes(stems["accompagnement"][0], sensitivity)
            check()
        progress("Détection de toutes les notes…", 0.80)
        notes["tout"] = audio.detect_notes(wav, sensitivity)
        check()

        # Modèles spécialisés : quels instruments jouent, y a-t-il du chant, et — pour une
        # guitare seule — une détection des notes bien plus juste que le détecteur généraliste.
        instruments: dict[str, int] | None = None
        notes["chant"] = notes["guitare"] = notes["piano"] = None
        tracks: dict[str, list[Note]] = {}
        drums: list[Note] = []
        features: list[list[float]] = []
        if audio.tracks_model_available():
            progress("Reconnaissance des instruments et du chant…", 0.86)
            try:
                tracks, drums = audio.detect_tracks(wav)
                instruments = {name: len(found) for name, found in tracks.items()}
                sung = tracks.get(audio.SINGING, [])
                notes["chant"] = sung if len(sung) >= 12 else None
                instruments["Drums"] = len(drums)
            except Exception:
                log.warning("reconnaissance des instruments impossible", exc_info=True)
                warnings.append("La reconnaissance des instruments a échoué : la mélodie est déduite "
                                "des notes les plus en vue, sans savoir s'il y a du chant.")
            check()
        if audio.guitar_model_available():
            # les deux modèles tournent toujours : on peut ainsi corriger après coup, sans refaire
            # l'analyse, une reconnaissance des instruments qui s'est trompée
            progress("Détection fine des notes (guitare, piano)…", 0.93)
            for key, instrument in (("guitare", "guitar"), ("piano", "piano")):
                try:
                    found = audio.detect_solo_notes(wav, instrument)
                    notes[key] = found if len(found) >= 8 else None
                except Exception:
                    log.warning("modèle %s indisponible", instrument, exc_info=True)
                check()
            if notes["guitare"]:
                try:
                    features = audio.note_features(wav, notes["guitare"])
                except Exception:
                    log.warning("indices de technique indisponibles", exc_info=True)

    if not any(notes.values()):
        raise UserError("Aucune note n'a été détectée. Le fichier contient-il bien de la musique ? "
                        "Vous pouvez aussi augmenter la sensibilité dans les réglages avancés.")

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
        "percussion": _pack(drums),
        "guitar_features": features,
        "notes": {k: _pack(v) for k, v in notes.items()},
        "warnings": warnings,
    }
    (job_dir / "analysis.json").write_text(json.dumps(analysis), encoding="utf-8")
    return analysis


def _is_solo_guitar(instruments: dict[str, int]) -> bool:
    """Vrai si le morceau est joué à la guitare (seule ou à deux), sans chant. Le modèle prend
    parfois une guitare classique pour un piano ou des cordes : on demande donc seulement que la
    guitare domine nettement. Les coups de « batterie » ne comptent pas : le jeu percussif
    d'une guitare en produit."""
    pitched = sum(n for name, n in instruments.items() if name != "Drums")
    guitar = sum(n for name, n in instruments.items() if "Guitar" in name or name == "Bass")
    return pitched >= 20 and guitar >= 0.6 * pitched and not _has_singing(instruments)


def _has_singing(instruments: dict[str, int]) -> bool:
    pitched = sum(n for name, n in instruments.items() if name != "Drums")
    sung = instruments.get(audio.SINGING, 0)
    return sung >= 24 and sung >= 0.03 * pitched


def _is_solo_piano(instruments: dict[str, int]) -> bool:
    pitched = sum(n for name, n in instruments.items() if name != "Drums")
    piano = sum(n for name, n in instruments.items() if "Piano" in name)
    return pitched >= 20 and piano >= 0.6 * pitched and not _has_singing(instruments)


GUITAR, PIANO, ENSEMBLE = "guitare", "piano", "ensemble"

# Familles d'instruments reconnues, dans les mots de l'utilisateur
TRACK_LABELS = {
    "Singing Voice": "Chant", "Singing Voice (chorus)": "Chœurs",
    "Guitar (clean)": "Guitare", "Guitar (distortion)": "Guitare saturée", "Bass": "Basse",
    "Acoustic Piano": "Piano", "Electric Piano": "Piano électrique", "Organ": "Orgue",
    "Strings": "Cordes (violons…)", "Brass": "Cuivres", "Reed": "Bois (saxophone, clarinette…)",
    "Pipe": "Flûtes", "Synth Lead": "Synthé (mélodie)", "Synth Pad": "Synthé (nappes)",
    "Chromatic Percussion": "Percussions mélodiques (xylophone…)",
}


def _sources(analysis: dict, opts: "Options") -> dict:
    """Choisit d'où viennent les notes, selon ce qui joue dans le morceau et les réglages :
    - guitare seule ou piano seul : le modèle spécialisé ; mélodie et basse sont des voix du même
      instrument, il n'y a ni chant ni basse à part ;
    - plusieurs instruments : chant, basse et accompagnement séparés ; si l'utilisateur a choisi
      des instruments, seules leurs notes sont gardées."""
    stored = {k: _unpack(v) for k, v in analysis["notes"].items()}
    separated = bool(analysis.get("separated"))
    instruments = analysis.get("instruments")
    tracks = {name: _unpack(rows) for name, rows in (analysis.get("tracks") or {}).items()}

    source = ENSEMBLE
    if opts.source in (GUITAR, PIANO) and stored.get(opts.source):
        source = opts.source
    elif opts.source == "auto":
        if instruments:
            if _is_solo_guitar(instruments) and stored.get(GUITAR):
                source = GUITAR
            elif _is_solo_piano(instruments) and stored.get(PIANO):
                source = PIANO
        elif stored.get(GUITAR):
            shares = analysis.get("shares") or {}
            if shares and shares.get("melodie", 1) < 0.05 and shares.get("accompagnement", 0) > 0.9:
                source = GUITAR

    chosen = [name for name in opts.tracks.split("|") if name in tracks] if source == ENSEMBLE else []
    listing = [{"name": name, "label": TRACK_LABELS.get(name, name), "notes": len(found),
                "selected": not chosen or name in chosen}
               for name, found in sorted(tracks.items(), key=lambda kv: -len(kv[1])) if len(found) >= 5]
    out = {"source": source, "separated": separated, "confidence": None, "instruments": listing}

    if source != ENSEMBLE:
        notes = stored[source]
        return dict(out, everything=notes, harmony=notes, bass=None, melody=None, exact=notes)

    if chosen:
        sung = tracks[audio.SINGING] if audio.SINGING in chosen and len(tracks[audio.SINGING]) >= 12 else None
        bass = tracks["Bass"] if "Bass" in chosen and len(tracks["Bass"]) >= 4 else None
        pool = sorted((n for name in chosen if name not in (audio.SINGING, "Bass") for n in tracks[name]),
                      key=lambda n: (n.start, n.pitch))
        exact = sorted(pool + (bass or []) + (sung or []), key=lambda n: (n.start, n.pitch))
        return dict(out, everything=pool or exact, harmony=pool or exact, bass=bass, melody=sung, exact=exact)

    everything = stored.get("tout") or []
    harmony = stored["accompagnement"] if separated and stored.get("accompagnement") else everything
    bass = stored.get("basse") if separated else None
    # Mélodie chantée : celle du modèle qui reconnaît le chant. Sans lui (anciennes analyses),
    # la ligne tirée de la piste « chant » n'est gardée que si elle ressemble à une mélodie ;
    # sinon la mélodie est cherchée parmi les instruments.
    if stored.get("chant") and _has_singing(instruments or {}):
        melody = stored["chant"]
    elif instruments is not None:
        melody = None
    else:
        melody = stored.get("melodie") if separated else None
        if melody and not audio.credible_melody(melody):
            melody = None
        out["confidence"] = analysis.get("melody_confidence")
    exact = (harmony if (opts.separate and separated) else everything) or everything or harmony
    return dict(out, everything=everything, harmony=harmony, bass=bass, melody=melody, exact=exact)


def load_analysis(job_dir: Path) -> dict | None:
    try:
        data = json.loads((Path(job_dir) / "analysis.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data if data.get("version") == ANALYSIS_VERSION else None


# ------------------------------------------------------------------ construction

FRIENDLY_MAJOR = {0, 7, 2, 9, 4}      # do, sol, ré, la, mi : accords ouverts faciles
FRIENDLY_MINOR = {9, 4, 2}            # la m, mi m, ré m


def _auto_capo(key: tuple[int, bool] | None, tuning: tuple[int, ...]) -> int:
    """Plus petit capo qui ramène la tonalité à des positions d'accords ouverts."""
    if key is None:
        return 0
    tonic, major = key
    relative = (tonic - (tuning[0] - 40)) % 12          # tonalité « vue » depuis l'accordage
    friendly = FRIENDLY_MAJOR if major else FRIENDLY_MINOR
    for capo in range(0, 8):
        if (relative - capo) % 12 in friendly:
            return capo
    return 0


def _resolve_rhythm(analysis: dict, opts: Options, onsets: list[float]):
    """Temps, nombre de temps par mesure, premier temps et caractère ternaire, selon
    la détection et les corrections demandées."""
    b = analysis["beats"]
    times = np.array(b["times"], dtype=float)
    down = list(b["downbeats"])
    per_bar = int(b["per_bar"])

    if opts.tempo == "double" and len(times) >= 2:
        times = np.sort(np.concatenate([times, (times[:-1] + times[1:]) / 2]))
        down = [2 * i for i in down]
    elif opts.tempo == "moitie" and len(times) >= 8:
        phase = int(np.bincount(np.array(down) % 2, minlength=2).argmax()) if down else 0
        times = times[phase::2]
        down = [(i - phase) // 2 for i in down if (i - phase) % 2 == 0]

    if opts.meter in METERS:
        per_bar, ternary = METERS[opts.meter]
    else:
        ternary = fingering.ternary_feel(times, onsets)
        if per_bar == 6 and not ternary and len(times) >= 12:
            # le suivi a compté les croches d'une mesure à 6/8 : on regroupe par trois
            phase = int(np.bincount(np.array(down) % 3, minlength=3).argmax()) if down else 0
            times = times[phase::3]
            down = [(i - phase) // 3 for i in down if (i - phase) % 3 == 0]
            per_bar, ternary = 2, True
        elif per_bar <= 1 or per_bar > 6:
            per_bar = 4
        elif per_bar == 2 and not ternary:
            per_bar = 4
        elif per_bar in (5, 6) and ternary:
            per_bar = 4
    phase = int(np.bincount(np.array(down) % per_bar, minlength=per_bar).argmax()) if down else 0
    if len(times) < 2:
        times = np.arange(0.0, max(4.0, analysis["duration"]) + 0.5, 0.5)
    # tempo : l'écart médian entre deux temps (une moyenne serait faussée par un silence d'introduction)
    bpm = 60.0 / max(1e-6, float(np.median(np.diff(times))))
    return times, per_bar, phase, ternary, bpm


ENFORCE_MOVES = True      # (désactivable pour mesurer l'effet de la vérification)


def fast_moves(notes: list, grid, limit: float) -> list[tuple[int, int]]:
    """Déplacements injouables : la main change de position de plus de quatre cases entre deux
    attaques séparées de moins de limit secondes. Renvoie les paires (attaque, attaque suivante)."""
    hands: dict[int, int] = {}
    for n in notes:
        if n.fret > 0 and not n.dead and not n.harmonic:
            hands[n.slot] = min(hands.get(n.slot, 99), n.fret)
    order = sorted(hands)
    return [(a, b) for a, b in zip(order, order[1:])
            if abs(hands[a] - hands[b]) > 4 and grid.time(b) - grid.time(a) < limit - 1e-3]


def _playable(notes: list, grid, guitar, limits: dict, harmonic_gap, slot_seconds: float) -> list:
    """Choisit les doigtés, puis vérifie que la main a le temps de faire chaque déplacement. Là où
    elle ne l'a pas, l'accord est allégé (la mélodie, sinon la note la plus aiguë, est gardée) et les
    doigtés sont recalculés : une note seule peut presque toujours se jouer sans bouger la main."""
    keep_roles = (fingering.LEAD, fingering.MELODY, fingering.BASS)
    melody_roles = (fingering.LEAD, fingering.MELODY)
    pending = notes
    pace = (slot_seconds, limits["move"]) if ENFORCE_MOVES else None
    fingered = fingering.assign_fingering(pending, guitar, limits["drop"], harmonic_gap, pace)
    for _ in range(3 if ENFORCE_MOVES else 0):
        moves = fast_moves(fingered, grid, limits["move"])
        if not moves:
            break
        groups: dict[int, list] = {}
        for n in fingered:
            if not n.dead:
                groups.setdefault(n.slot, []).append(n)
        drop: set[tuple[int, int]] = set()
        for a, b in moves:
            # d'abord l'accord d'arrivée, sinon celui de départ ; d'abord les notes d'accompagnement,
            # et s'il n'y en a plus, la basse : la mélodie passe avant tout
            for slot, roles in ((b, keep_roles), (a, keep_roles), (b, melody_roles), (a, melody_roles)):
                group = groups.get(slot, [])
                if not group:
                    continue
                kept = [n for n in group if n.role in roles] or [max(group, key=lambda n: n.pitch)]
                extra = [(n.slot, n.pitch) for n in group if all(n is not k for k in kept)]
                if extra:
                    drop.update(extra)
                    break
            else:
                # deux notes seules trop éloignées : celle qui n'est pas la mélodie cède la place
                for slot in (b, a):
                    group = groups.get(slot, [])
                    if group and all(n.role not in melody_roles for n in group) and                             any(n.role in melody_roles for n in groups.get(a if slot == b else b, [])):
                        drop.update((n.slot, n.pitch) for n in group)
                        break
        if not drop:
            break                                      # il ne reste que des sauts de la mélodie elle-même
        pending = [n for n in pending if (n.slot, n.pitch) not in drop]
        fingered = fingering.assign_fingering(pending, guitar, limits["drop"], harmonic_gap, pace)
    return fingered


def _best_tuning(analysis: dict, opts: Options, title: str) -> str:
    """Accordage le plus adapté à un morceau de guitare seule : celui qui laisse le moins de notes
    sous la corde grave, puis qui demande le moins de déplacements de la main et de notes sacrifiées.
    On ne quitte l'accordage standard que si le gain est net : c'est une estimation, pas une mesure
    de l'accordage réellement utilisé dans l'enregistrement. Sans indice (aucune note sous le mi
    grave), on reste en accordage standard."""
    from dataclasses import replace
    played = [n[2] for n in (analysis["notes"].get(GUITAR) or [])]
    # sans note plus grave que la corde de mi, rien n'indique un autre accordage : on reste en standard
    if sum(1 for p in played if p < fingering.STANDARD_TUNING[0]) < 3:
        return "standard"
    scores: dict[str, float] = {}
    with tempfile.TemporaryDirectory() as tmp:
        for name, (_, strings) in fingering.TUNINGS.items():
            try:
                r = build(analysis, replace(opts, tuning=name), title, Path(tmp))
            except UserError:
                continue
            below = sum(1 for p in played if p < strings[0] + (r["capo"] or 0))
            scores[name] = 10 * below + r["difficulty"]["big_jumps"] + 0.5 * r["voices"].get("allegees", 0)
    if not scores:
        return "standard"
    best = min(scores, key=scores.get)
    standard = scores.get("standard")
    if standard is None:
        return best
    return best if scores[best] < 0.7 * standard - 2 else "standard"


def build(analysis: dict, opts: Options, title: str, out_dir: Path, edited: dict | None = None,
          change: Callable | None = None) -> dict:
    """Construit la tablature et écrit tab.txt, tab.alphatex et tab.mid dans out_dir.

    edited : état des retouches manuelles (voir edits.py). S'il est donné, les notes ne sont pas
    recalculées : ce sont celles de l'état, éventuellement transformées par change(état, guitare,
    grille) -> état ; seuls le rendu et les mesures de difficulté sont refaits."""
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    warnings = list(analysis.get("warnings", []))
    src = _sources(analysis, opts)
    # mode automatique : une guitare seule est transcrite telle quelle ; tout le reste (chanson,
    # groupe, orchestre, piano) est réarrangé pour une seule guitare
    mode = opts.mode
    if mode == AUTO:
        mode = FAITHFUL if src["source"] == GUITAR else FINGERSTYLE
    everything, harmony, bass, melody = src["everything"], src["harmony"], src["bass"], src["melody"]
    confidence, separated, solo = src["confidence"], src["separated"], src["source"] != ENSEMBLE
    if mode == FAITHFUL:
        used = list(src["exact"])
    else:
        used = harmony + (melody or []) + (bass or [])
    if not used:
        raise UserError("Aucune note exploitable avec ces réglages. Essayez l'autre type de "
                        "tablature ou relancez l'analyse avec une sensibilité plus élevée.")

    instrument_onsets = [n.start for n in harmony + (bass or [])] or [n.start for n in used]
    times, per_bar, phase, ternary, bpm = _resolve_rhythm(analysis, opts, instrument_onsets)
    grid = fingering.Grid(times, max(n.end for n in used), per_bar, phase, ternary)
    resolution = "croche" if opts.level == arrange.BEGINNER and opts.grid == "auto" else opts.grid
    grid.calibrate(instrument_onsets, resolution)
    grid.align(min(n.start for n in used))

    tuning_key = opts.tuning
    if tuning_key == "auto":
        if edited is not None:
            tuning_key = edited.get("tuning") or "standard"
        else:
            tuning_key = _best_tuning(analysis, opts, title) if src["source"] == GUITAR else "standard"
    tuning = fingering.TUNINGS[tuning_key][1]
    key = audio.estimate_key(harmony + (bass or [])) or audio.estimate_key(used)
    shaky_melody = mode == FINGERSTYLE and melody is not None and confidence is not None and confidence < 0.3
    if shaky_melody:
        warnings.append("La voix de ce morceau est difficile à suivre (chœurs, voix criée ou parlée) : la "
                        "mélodie est approximative. Pour des notes justes, transcrivez plutôt une reprise "
                        "du morceau à la guitare seule, avec « Notes exactes ».")
    capo = _auto_capo(key, tuning) if opts.capo == "auto" else int(opts.capo)
    limits = LEVELS[opts.level]
    guitar = fingering.Guitar(tuning, capo, last_fret=min(20, capo + limits["frets"]),
                              comfort_fret=max(3, limits["frets"] - 2), reach=limits["reach"])

    voices: dict = {}
    if edited is not None:
        if change is not None:
            edited = change(edited, guitar, grid)
        notes = edits.notes(edited)
        voices = dict(edited.get("voices") or {})
    else:
        if mode == FINGERSTYLE:
            octave = None if opts.octave == "auto" else int(opts.octave)
            notes, voices = arrange.arrange_fingerstyle(melody, bass, harmony, grid, guitar, opts.level, octave,
                                                        key=key, snap_all=shaky_melody, lead=everything)
        else:
            # notes exactes : la mélodie principale est repérée pour ne jamais être sacrifiée
            # quand la partie est allégée
            line = melody_line.main_line(used, floor=guitar.open[1] + 2)
            hints = {}
            if src["source"] == GUITAR and len(analysis.get("guitar_features") or []) == len(used):
                hints = {id(n): row for n, row in zip(used, analysis["guitar_features"])}
            notes = fingering.quantize(used, grid, guitar, lead={id(n) for n in line}, rolls=src["source"] == GUITAR,
                                       hints=hints)
        if solo:
            voices["source"] = "guitare seule" if src["source"] == GUITAR else "piano seul"
            low = [n.pitch for n in used if n.pitch < guitar.low]
            if src["source"] == GUITAR and len(low) >= max(4, 0.03 * len(used)):
                warnings.append("Ce morceau descend plus bas que la corde grave de l'accordage choisi : il est "
                                "sans doute joué dans un autre accordage (Drop D, DADGAD, un ton plus bas…). "
                                "Essayez-en un autre dans « Accordage » : les doigtés seront plus simples.")
        notes = fingering.simplify(notes, grid, limits["gap"], limits["together"])
        fingering.tidy_durations(notes, grid)
        before = len(notes)
        # une harmonique demande un quart de seconde libre avant et après ; aucune au niveau débutant
        slot_seconds = 60.0 / bpm / grid.per_beat
        harmonic_gap = None if opts.level == arrange.BEGINNER else max(2, int(np.ceil(0.25 / slot_seconds)))
        notes = _playable(notes, grid, guitar, limits, harmonic_gap, slot_seconds)
        voices["allegees"] = before - len(notes)
        voices.update(fingering.mark_techniques(notes, grid))
        if opts.percussion and mode == FAITHFUL and src["source"] == GUITAR and analysis.get("percussion"):
            notes = fingering.add_percussion(notes, _unpack(analysis["percussion"]), grid, guitar)
        voices["frappes"] = sum(n.dead for n in notes)
        if mode == FAITHFUL:
            voices["principale"] = sum(n.role == fingering.LEAD for n in notes)
            voices["accords_roules"] = len({n.slot for n in notes if n.rolled})
        voices["harmoniques"] = sum(n.harmonic for n in notes)
    if not notes:
        raise UserError("Aucune note jouable avec cet accordage. Essayez l'accordage standard.")
    if len(notes) < 8:
        warnings.append("Très peu de notes ont été trouvées : le résultat est sans doute incomplet. "
                        "Essayez d'augmenter la sensibilité.")

    if edited is None:
        edits.start(out_dir, notes, voices, tuning_key)
        edit_state = {"edits": 0, "undo": [], "redo": []}
    else:
        edited["voices"] = voices
        edits.save(out_dir, edited)
        edit_state = edited

    ascii_tab = render.to_ascii(notes, bpm, title, grid, guitar)
    alphatex = render.to_alphatex(notes, bpm, title, grid, guitar)
    (out_dir / "tab.txt").write_text(ascii_tab, encoding="utf-8")
    (out_dir / "tab.alphatex").write_text(alphatex, encoding="utf-8")
    try:
        render.to_midi(notes, bpm, grid, out_dir / "tab.mid")
    except Exception:
        log.warning("export MIDI impossible", exc_info=True)

    top, bottom = grid.signature
    fretted = [n.fret for n in notes if n.fret > 0]
    # mesure de la difficulté réelle de ce qui a été écrit
    attack_slots = sorted({n.slot for n in notes})
    span = max(1e-6, grid.time(attack_slots[-1]) - grid.time(attack_slots[0]))
    hands = []
    for slot in attack_slots:
        frets_here = [n.fret for n in notes if n.slot == slot and n.fret > 0]
        if frets_here:
            hands.append(min(frets_here))
    big_jumps = sum(1 for a, b in zip(hands, hands[1:]) if abs(a - b) > 4)
    per_second = len(attack_slots) / span
    score = (per_second > 2.6) + (per_second > 4.2) + (max(fretted, default=0) > 7) + (big_jumps > 6)
    difficulty = {"label": ("facile", "moyenne", "moyenne", "élevée", "élevée")[score],
                  "attacks_per_second": round(per_second, 1), "big_jumps": big_jumps,
                  "fast_moves": len(fast_moves(notes, grid, limits["move"]))}
    return {
        "title": title,
        "options": asdict(opts),
        "bpm": round(bpm, 1),
        "ternary": ternary,
        "meter": f"{top}/{bottom}",
        "capo": capo,
        "tuning": render.tuning_label(guitar),
        "tuning_name": fingering.TUNINGS[tuning_key][0],
        "tuning_auto": opts.tuning == "auto",
        "key": (f"{render.NOMS_FR[key[0]]} {'majeur' if key[1] else 'mineur'}" if key else None),
        "notes": len(notes),
        "bars": render.count_bars(notes, grid.bar),
        "highest_fret": max(fretted, default=0),
        "difficulty": difficulty,
        "start_time": round(grid.time(0), 3),
        "separated": separated,
        "source": src["source"],
        "mode_used": mode,
        "has_percussion": bool(analysis.get("percussion")),
        "instruments": src["instruments"],
        "voices": voices,
        "edits": edit_state.get("edits", 0),
        "can_undo": bool(edit_state["undo"]),
        "can_redo": bool(edit_state["redo"]),
        "bar_slots": grid.bar,
        "max_fret": guitar.frets,
        "open_strings": [render.NOMS_FR[p % 12] for p in guitar.open],
        "warnings": warnings,
        "ascii": ascii_tab,
        "alphatex": alphatex,
    }


def transcribe(src: Path, out_dir: Path, opts: Options | None = None, *, sensitivity: float = 0.5,
               start: float | None = None, end: float | None = None, title: str | None = None,
               progress: Callable[[str, float], None] = lambda m, f: None) -> dict:
    """Analyse puis construction, d'une traite (ligne de commande)."""
    analysis = analyze(src, out_dir, sensitivity=sensitivity, start=start, end=end, progress=progress)
    progress("Écriture de la tablature…", 0.95)
    return build(analysis, opts or Options(), title or Path(src).stem, out_dir)
