"""Arrangement fingerstyle : à partir des voix du morceau (mélodie, basse, harmonie),
construit une partie pour une seule guitare.

- la mélodie est jouée sur les cordes aiguës, ramenée dans un registre confortable ;
- la basse tombe sur les temps forts, au pouce, sur les cordes graves ;
- entre les deux, des notes de l'accord en cours remplissent les contretemps."""
from __future__ import annotations

from collections import defaultdict

from .audio import Note
from .fingering import BASS, CHORD, MELODY, Grid, Guitar, TabNote
from .melody import main_line

BEGINNER, MEDIUM, ADVANCED = "debutant", "intermediaire", "avance"


def _q(notes: list[Note], grid: Grid) -> list[tuple[int, int, Note]]:
    """(slot début, slot fin, note) pour chaque note."""
    out = []
    for n in notes:
        a = grid.slot(n.start)
        out.append((a, max(a + 1, grid.slot_end(n.end)), n))
    return out


def _best_octave(pitches: list[int], comfort: tuple[int, int], eager: bool,
                 playable: tuple[int, int] | None = None) -> int:
    """Transposition d'octave de toute la ligne. Avec playable (chant) : d'abord celle qui fait
    tenir le plus de notes dans la tessiture jouable, pour ne pas avoir à replier des notes une
    par une ; ensuite celle qui en place le plus dans la zone confortable. Sans playable
    (instrument) : on ne quitte la hauteur d'origine que si le gain est net, sauf demande (eager)."""
    lo, hi = comfort
    shifts = (-24, -12, 0, 12, 24)
    inside = {k: sum(lo <= p + k <= hi for p in pitches) for k in shifts}
    if playable is not None:
        fits = {k: sum(playable[0] <= p + k <= playable[1] for p in pitches) for k in shifts}
        return max(shifts, key=lambda k: (fits[k], inside[k], -abs(k)))
    best = max(inside, key=lambda k: (inside[k], -abs(k)))
    margin = 0 if eager else 0.15 * len(pitches)
    return best if inside[best] > inside[0] + margin else 0


def _main_line(lead: list[Note], grid: Grid, floor: int) -> dict[int, tuple[int, int, float]]:
    """La mélodie principale jouée par les instruments (voir melody.main_line), posée sur la
    grille : slot -> (hauteur, fin, intensité)."""
    top: dict[int, tuple[int, int, float]] = {}
    for a, b, n in _q(main_line(lead, floor=floor), grid):
        if a not in top or n.velocity > top[a][2]:
            top[a] = (n.pitch, b, n.velocity)
    return top


def arrange_fingerstyle(melody: list[Note] | None, bass: list[Note] | None, harmony: list[Note],
                        grid: Grid, guitar: Guitar = Guitar(), level: str = MEDIUM,
                        octave: int | None = None, key: tuple[int, bool] | None = None,
                        snap_all: bool = False,
                        lead: list[Note] | None = None) -> tuple[list[TabNote], dict]:
    """octave : décalage imposé de la mélodie en octaves (None = choix automatique).
    key : tonalité (tonique, majeur ?) ; les notes chantées brèves qui en sortent sont ramenées
    à la note voisine de la gamme (toutes, si snap_all : mélodie jugée incertaine).
    lead : notes parmi lesquelles chercher la mélodie des instruments (défaut : harmony)."""
    harmony_q = _q(harmony, grid)
    info = {}
    bar, per_bar, per_beat = grid.bar, grid.beats_per_bar, grid.per_beat
    # temps forts où la basse est toujours jouée : 1 et 3 en 4/4, 1 seulement en 3/4
    strong_beats = {0, per_bar // 2} if per_bar % 2 == 0 else {0}
    chord_span = bar // 2 if per_bar % 2 == 0 else bar      # durée d'un accord, au plus court
    offbeat = 4 if grid.ternary else 2                     # contretemps (3e croche en ternaire)

    # tessitures, relatives à l'instrument (accordage et capo compris)
    o = guitar.open
    melody_low, melody_high = o[1] + 2, guitar.high         # toute la tessiture au-dessus de la basse
    comfort = (o[3], o[5] + (5 if level == BEGINNER else 8))
    bass_low = guitar.low                                   # la basse tient sur 12 demi-tons
    fill_low, fill_high = o[2], o[2] + 17                   # cordes 4 à 2, bas du manche
    bass_ceiling = o[3] + 2                                 # au-dessus, une note n'est plus une basse

    # ------------------------------------------------------------ mélodie
    mel: dict[int, tuple[int, int, float]] = {}     # slot -> (hauteur, fin, intensité)
    sky = _main_line(lead or harmony, grid, melody_low)
    if melody:
        shift = 12 * octave if octave is not None else _best_octave(
            [n.pitch for n in melody], comfort, level == BEGINNER, (melody_low, melody_high))
        scale = None
        if key is not None:
            steps = (0, 2, 4, 5, 7, 9, 11) if key[1] else (0, 2, 3, 5, 7, 8, 10)
            scale = {(key[0] + step) % 12 for step in steps}

        def in_key(pitch: int, short: bool) -> int:
            """Une note chantée hors de la gamme est presque toujours une hauteur mal arrondie."""
            if scale is None or pitch % 12 in scale or not (short or snap_all):
                return pitch
            return pitch - 1 if (pitch - 1) % 12 in scale else pitch + 1

        for a, b, n in _q(melody, grid):
            if a not in mel or n.velocity > mel[a][2]:
                pitch = in_key(n.pitch, n.end - n.start < 0.3)
                mel[a] = (guitar.fit(pitch + shift, melody_low, melody_high), b, n.velocity)
        info["melodie"] = "chant"
        # passages sans chant (intro, solo) : on y suit l'instrument le plus aigu
        covered = set()
        for a, (_, b, _) in mel.items():
            covered.update(range(a - chord_span, b + chord_span))
        for a, (p, b, v) in sky.items():
            if a not in covered:
                mel[a] = (guitar.fit(p, melody_low, melody_high), b, v)
    else:
        # pas de chant : la mélodie principale des instruments
        shift = 12 * octave if octave is not None else _best_octave(
            [p for p, _, _ in sky.values()], comfort, level == BEGINNER) if sky else 0
        for a, (p, b, v) in sky.items():
            mel[a] = (guitar.fit(p + shift, melody_low, melody_high), b, v)
        info["melodie"] = "mélodie des instruments"
    info["octave"] = shift // 12

    # Ligne tirée des instruments : une note isolée, faible et très au-dessus de ses voisines est
    # le plus souvent un harmonique pris pour une note ; on la retire. (Le chant, lui, est suivi
    # par un détecteur de hauteur et n'est pas retouché : on ne déforme pas une mélodie.)
    if not melody:
        ordered = sorted(mel)
        for i, a in enumerate(ordered):
            around = [mel[b] for b in ordered[max(0, i - 6): i + 7] if b in mel and b != a]
            if len(around) < 4:
                continue
            center = sorted(p for p, _, _ in around)[len(around) // 2]
            loud = sorted(v for _, _, v in around)[len(around) // 2]
            if mel[a][0] - center > 9 and mel[a][2] < 0.8 * loud:
                del mel[a]

    mel_slots = sorted(mel)
    notes: list[TabNote] = []
    sounding_melody: dict[int, int] = {}            # slot -> hauteur de la mélodie qui sonne
    for i, a in enumerate(mel_slots):
        p, b, v = mel[a]
        end = min(b, mel_slots[i + 1]) if i + 1 < len(mel_slots) else b
        dur = max(1, min(end - a, bar))
        notes.append(TabNote(a, dur, p, MELODY, v))
        for s in range(a, a + dur):
            sounding_melody[s] = p

    # ------------------------------------------------------------ basse
    if bass:
        bass_q = _q(bass, grid)
        info["basse"] = "basse du morceau"
    else:
        lowest: dict[int, tuple[int, int, Note]] = {}
        for a, b, n in harmony_q:
            if n.pitch <= bass_ceiling and (a not in lowest or n.pitch < lowest[a][2].pitch):
                lowest[a] = (a, b, n)
        bass_q = list(lowest.values())
        info["basse"] = "notes graves de l'accompagnement"

    last_slot = max([n.slot + n.duration for n in notes] + [b for _, b, _ in bass_q] + [0])
    bass_at: dict[int, int] = {}                    # slot -> hauteur jouée
    last_pc = None
    for beat in range(last_slot // per_beat + 1):
        slot = beat * per_beat
        strong = beat % per_bar in strong_beats
        fresh = [n for a, b, n in bass_q if abs(a - slot) <= 1]
        ringing = [n for a, b, n in bass_q if a < slot < b]
        source = fresh or ringing
        if not source and strong:
            # basse non détectée sur un temps fort : la note la plus grave de l'accompagnement
            low = [n for a, b, n in harmony_q if abs(a - slot) <= 1 and n.pitch <= bass_ceiling]
            source = [min(low, key=lambda n: n.pitch)] if low else []
        if not source:
            continue
        pc = max(source, key=lambda n: n.velocity).pitch % 12
        if level == BEGINNER:
            play = strong
        elif level == ADVANCED:
            play = strong or bool(fresh)
        else:
            play = strong or (bool(fresh) and pc != last_pc)
        if play:
            bass_at[slot] = bass_low + (pc - bass_low) % 12
            last_pc = pc

    # ------------------------------------------------------------ accords
    weights: dict[int, dict[int, float]] = defaultdict(lambda: defaultdict(float))
    for a, b, n in harmony_q:
        for window in range(a // chord_span, (b - 1) // chord_span + 1):
            overlap = min(b, (window + 1) * chord_span) - max(a, window * chord_span)
            weights[window][n.pitch % 12] += overlap * n.velocity
    for slot, p in bass_at.items():
        weights[slot // chord_span][p % 12] += 3.0

    def chord_tones(window: int) -> list[int]:
        w = weights.get(window)
        if not w:
            return []
        top = max(w.values())
        return [pc for pc, x in sorted(w.items(), key=lambda kv: -kv[1]) if x >= 0.3 * top][:4]

    # ------------------------------------------------------------ remplissage
    mel_onsets = set(mel_slots)
    fills: dict[int, int] = {}
    current_bass = None
    for slot in range(0, last_slot + 1):
        if slot in bass_at:
            current_bass = bass_at[slot]
        if level == BEGINNER or current_bass is None or slot in mel_onsets:
            continue
        in_beat = slot % per_beat
        on_free_beat = level == ADVANCED and in_beat == 0 and slot not in bass_at
        if in_beat != offbeat and not on_free_beat:
            continue
        low = max(fill_low, current_bass + 3)
        high = min(fill_high, sounding_melody.get(slot, 127) - 2)
        options = sorted(p for pc in chord_tones(slot // chord_span)
                         for p in range(low, high + 1) if p % 12 == pc)
        if options:
            fills[slot] = options[(slot // per_beat + (1 if on_free_beat else 0)) % len(options)]

    # voix d'accompagnement : chaque note sonne jusqu'à la suivante
    accompaniment = sorted([(s, p, BASS) for s, p in bass_at.items()] +
                           [(s, p, CHORD) for s, p in fills.items()])
    for i, (slot, pitch, role) in enumerate(accompaniment):
        nxt = accompaniment[i + 1][0] if i + 1 < len(accompaniment) else slot + per_beat
        dur = max(1, min(nxt - slot, chord_span))
        if sounding_melody.get(slot) == pitch:
            continue
        notes.append(TabNote(slot, dur, pitch, role, 0.75 if role == BASS else 0.55))

    info["notes_melodie"] = len(mel_slots)
    info["notes_basse"] = len(bass_at)
    return notes, info
