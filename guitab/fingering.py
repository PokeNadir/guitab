"""Guitare, grille rythmique et choix du doigté (corde/case).

Le doigté est calculé comme le ferait un guitariste : la main gauche occupe une
*position* (case de l'index) et couvre 4 cases, plus les cordes à vide. On cherche
la suite de positions qui joue toutes les notes avec le moins de déplacements
(programmation dynamique de type Viterbi sur la position de la main)."""
from __future__ import annotations

from dataclasses import dataclass
from itertools import combinations, product

import numpy as np

from .audio import Note

# Accordages, de la corde 6 (grave) à la corde 1 (aiguë), en numéros MIDI
TUNINGS = {
    "standard": ("Standard (Mi La Ré Sol Si Mi)", (40, 45, 50, 55, 59, 64)),
    "drop_d": ("Drop D (Ré La Ré Sol Si Mi)", (38, 45, 50, 55, 59, 64)),
    "demi_ton": ("Un demi-ton plus bas (Mi♭)", (39, 44, 49, 54, 58, 63)),
    "ton": ("Un ton plus bas (Ré)", (38, 43, 48, 53, 57, 62)),
    "dadgad": ("DADGAD", (38, 45, 50, 55, 57, 62)),
    "open_g": ("Open G (Ré Sol Ré Sol Si Ré)", (38, 43, 50, 55, 59, 62)),
    "open_d": ("Open D (Ré La Ré Fa♯ La Ré)", (38, 45, 50, 54, 57, 62)),
    "baryton": ("Baryton (Si Mi La Ré Fa♯ Si)", (35, 40, 45, 50, 54, 59)),
}
STANDARD_TUNING = TUNINGS["standard"][1]
REACH = 4               # la main couvre les cases position .. position+3, +4 en extension

MELODY, BASS, CHORD, PLAIN = "melodie", "basse", "accord", "note"
LEAD = "principale"      # note de la mélodie dans une transcription exacte (doigté sans contrainte)


@dataclass(frozen=True)
class Guitar:
    tuning: tuple[int, ...] = STANDARD_TUNING
    capo: int = 0
    last_fret: int = 20          # dernière case de l'instrument (comptée depuis le sillet)
    comfort_fret: int = 12       # au-delà (compté depuis le capo), le doigté est pénalisé
    reach: int = 4               # écart maximal entre cases frettées (4 = extension du petit doigt)

    @property
    def open(self) -> tuple[int, ...]:
        """Hauteur des cordes à vide, capo compris (corde 6 -> corde 1)."""
        return tuple(p + self.capo for p in self.tuning)

    @property
    def frets(self) -> int:
        """Nombre de cases utilisables au-dessus du capo."""
        return self.last_fret - self.capo

    @property
    def low(self) -> int:
        return self.open[0]

    @property
    def high(self) -> int:
        return self.open[-1] + self.frets

    def fit(self, pitch: int, low: int | None = None, high: int | None = None) -> int:
        """Ramène une note dans la tessiture, par octaves."""
        low = self.low if low is None else low
        high = self.high if high is None else high
        while pitch < low:
            pitch += 12
        while pitch > high:
            pitch -= 12
        return max(pitch, self.low)


@dataclass
class TabNote:
    slot: int               # attaque, en doubles-croches depuis le début
    duration: int           # en doubles-croches
    pitch: int              # MIDI
    role: str = PLAIN
    velocity: float = 0.8
    string: int = 0         # 1 (aiguë) .. 6 (grave), rempli par assign_fingering
    fret: int = -1          # comptée depuis le capo
    rolled: int = 0         # accord égrené : +1 du grave vers l'aigu, -1 de l'aigu vers le grave
    harmonic: bool = False  # harmonique naturelle : le doigt effleure la corde au-dessus de la case
    dead: bool = False      # frappe ou note étouffée (X) : pas de hauteur, seulement un son percussif
    attack: float = 1.0     # force de l'attaque entendue (1 = médiane du morceau) ; faible = note liée
    arrival: float = 0.0    # hauteur d'arrivée (demi-tons) : négatif = par en dessous (glissé montant)
    wobble: float = 0.0     # amplitude d'un vibrato entendu (demi-tons)
    rise: float = 0.0       # montée de hauteur tenue en cours de note (demi-tons) : bend
    link: str = ""          # vers la note suivante de la même corde : "h" liaison, "sl" glissé
    vibrato: bool = False
    bend: int = 0           # en quarts de ton (4 = un ton)

    @property
    def voice(self) -> int:
        return 2 if self.role in (BASS, CHORD) else 1


def ternary_feel(beats: np.ndarray, onsets: list[float]) -> bool:
    """Vrai si les notes tombent sur des tiers de temps (shuffle, swing, 6/8, 12/8)
    plutôt que sur des moitiés et des quarts."""
    beats = np.asarray(beats, dtype=float)
    if len(beats) < 4 or len(onsets) < 12:
        return False
    pos = np.interp(onsets, beats, np.arange(len(beats)))
    frac = pos % 1.0
    off = frac[(frac > 0.12) & (frac < 0.88)]          # hors des temps eux-mêmes
    if len(off) < 8:
        return False

    def near(targets, width=0.07):
        return sum(int(np.sum(np.abs(off - t) < width)) for t in targets)

    thirds = near((1 / 3, 2 / 3))
    binary = near((0.25, 0.5, 0.75))
    return thirds > 1.5 * binary and thirds >= 0.4 * len(off)


class Grid:
    """Convertit le temps réel (secondes) en position sur la grille de doubles-croches,
    en suivant les temps détectés (le tempo peut donc fluctuer).

    Un temps vaut 4 doubles-croches en binaire (noire) et 6 en ternaire (noire pointée :
    le morceau est alors écrit en 6/8, 9/8 ou 12/8)."""

    def __init__(self, beats: np.ndarray, end_time: float, beats_per_bar: int = 4,
                 first_downbeat: int = 0, ternary: bool = False):
        beats = np.asarray(beats, dtype=float)
        period = float(np.median(np.diff(beats)))
        n_before = int(np.ceil(max(0.0, beats[0]) / period))
        n_after = int(np.ceil(max(0.0, end_time - beats[-1]) / period)) + 2
        self._times = np.concatenate([
            beats[0] - period * np.arange(n_before, 0, -1),
            beats,
            beats[-1] + period * np.arange(1, n_after + 1),
        ])
        # le temps numéro 0 est un premier temps de mesure
        self._index = np.arange(len(self._times)) - n_before - first_downbeat
        self.ternary = ternary
        self.per_beat = 6 if ternary else 4          # doubles-croches par temps
        self.beats_per_bar = beats_per_bar
        self.bar = beats_per_bar * self.per_beat     # doubles-croches par mesure
        self.offset = 0                              # décalage (mesures entières) posé par align()
        self.latency = 0.0                           # avance/retard moyen des attaques sur la grille
        self._fine_bars: set[int] | None = None      # mesures contenant de vraies doubles-croches
        self._all_fine = False

    @property
    def signature(self) -> tuple[int, int]:
        return (self.beats_per_bar * 3, 8) if self.ternary else (self.beats_per_bar, 4)

    def position(self, t: float) -> float:
        """Position continue, en doubles-croches."""
        beat = float(np.interp(t, self._times, self._index))
        return beat * self.per_beat + self.offset - self.latency

    def calibrate(self, onsets: list[float], resolution: str = "auto") -> None:
        """Prépare une quantification « musicale » :
        - corrige le décalage systématique entre attaques détectées et grille ;
        - repère les mesures qui contiennent réellement des doubles-croches ; ailleurs,
          les notes sont calées sur les croches, ce qui évite les rythmes hachés.
        resolution : « auto », « croche » (jamais de double-croche) ou « double » (toujours)."""
        self._fine_bars = set()
        self._all_fine = resolution == "double"
        if not onsets:
            return
        u = np.array([self.position(t) for t in onsets])
        lag = float(np.median((u + 0.5) % 1.0 - 0.5))
        if abs(lag) < 0.4:
            self.latency += lag
            u -= lag
        if resolution != "auto":
            return
        nearest = np.round(u)
        clearly_odd = (nearest % 2 == 1) & (np.abs(u - nearest) < 0.3)
        bars = np.floor(u / self.bar).astype(int)
        for bar in np.unique(bars):
            inside = bars == bar
            odd = int(clearly_odd[inside].sum())
            if odd >= 2 and odd >= 0.25 * int(inside.sum()):
                self._fine_bars.add(int(bar))

    def slot(self, t: float) -> int:
        """Attaque : calée à la croche, ou à la double-croche si la mesure en contient."""
        u = self.position(t)
        nearest = int(round(u))
        if self._fine_bars is None:
            return nearest
        fine = self._all_fine or int(u // self.bar) in self._fine_bars
        if fine and (self._all_fine or abs(u - nearest) <= 0.35):
            return nearest
        return 2 * int(round(u / 2))

    def slot_end(self, t: float) -> int:
        return int(round(self.position(t)))

    def time(self, slot: int) -> float:
        beat = (slot - self.offset + self.latency) / self.per_beat
        return float(np.interp(beat, self._index, self._times))

    def align(self, first_time: float) -> None:
        """Fait commencer la partition à la mesure qui contient la première note."""
        first_bar = int((self.position(first_time) - self.offset + 0.5) // self.bar)
        self.offset = -first_bar * self.bar


def rolled_chords(notes: list[Note]) -> list[tuple[list[Note], int]]:
    """Accords « roulés » : au moins trois notes attaquées l'une après l'autre à quelques
    centièmes de seconde, dans l'ordre des cordes, et qui sonnent ensuite ensemble.
    Renvoie [(notes de l'accord, sens)] ; sens = +1 du grave vers l'aigu, -1 l'inverse.
    Un arpège joué en mesure (notes plus espacées) n'en fait pas partie : il reste écrit
    note par note."""
    ordered = sorted(notes, key=lambda n: n.start)
    found = []
    i = 0
    while i < len(ordered):
        j = i + 1
        while j < len(ordered) and ordered[j].start - ordered[j - 1].start <= 0.075:
            j += 1
        chain = ordered[i:j]
        i = j
        span = chain[-1].start - chain[0].start
        if not (3 <= len(chain) <= 6 and 0.045 <= span <= 0.3):
            continue
        gaps = [b.start - a.start for a, b in zip(chain, chain[1:])]
        if sum(g >= 0.012 for g in gaps) < 2:
            continue                                   # un accord plaqué, à l'imprécision près
        if any(n.end < chain[-1].start + 0.05 for n in chain):
            continue                                   # les notes ne sonnent pas ensemble : un trait
        steps = [b.pitch - a.pitch for a, b, g in zip(chain, chain[1:], gaps) if g >= 0.012]
        if all(d > 0 for d in steps):
            found.append((chain, 1))
        elif all(d < 0 for d in steps):
            found.append((chain, -1))
    return found


def quantize(notes: list[Note], grid: Grid, guitar: Guitar, lead: set[int] | None = None,
             rolls: bool = True, hints: dict[int, list[float]] | None = None) -> list[TabNote]:
    """Transcription fidèle : toutes les notes, calées sur la grille.
    lead : identifiants (id) des notes qui forment la mélodie principale.
    rolls : repérer les accords égrenés (n'a de sens que pour un seul instrument)."""
    lead = lead or set()
    rolled: dict[int, tuple[int, int]] = {}            # id(note) -> (slot commun, sens)
    for chain, direction in (rolled_chords(notes) if rolls else []):
        slot = grid.slot(chain[len(chain) // 2].start)
        rolled.update({id(n): (slot, direction) for n in chain})
    roll_at: dict[int, int] = {}
    groups: dict[int, dict[int, Note]] = {}
    for n in notes:
        slot = grid.slot(n.start)
        if id(n) in rolled:
            slot, roll_at[slot] = rolled[id(n)]
        pitch = guitar.fit(n.pitch)
        best = groups.setdefault(slot, {}).get(pitch)
        if best is None or (id(n) in lead, n.velocity) > (id(best) in lead, best.velocity):
            groups[slot][pitch] = n
    slots = sorted(groups)
    out: list[TabNote] = []
    for i, slot in enumerate(slots):
        kept = sorted(groups[slot].items(), key=lambda kv: (id(kv[1]) not in lead, -kv[1].velocity))[:6]
        dur = max(1, max(grid.slot_end(n.end) for _, n in kept) - slot)
        if i + 1 < len(slots):
            dur = min(dur, slots[i + 1] - slot)      # une seule voix : coupe à l'attaque suivante
        roll = roll_at.get(slot, 0) if sum(id(n) in rolled for _, n in kept) >= 3 else 0
        for p, n in kept:
            note = TabNote(slot, dur, p, LEAD if id(n) in lead else PLAIN, n.velocity, rolled=roll)
            if hints and id(n) in hints and p == n.pitch:          # (pas d'indice pour une note ramenée d'octave)
                note.attack, note.arrival, note.rise, note.wobble = hints[id(n)]
            out.append(note)
    return out


def tidy_durations(notes: list[TabNote], grid: Grid) -> None:
    """Donne aux notes des durées lisibles. Dans chaque voix, une note qui couvre l'essentiel
    de l'intervalle jusqu'à l'attaque suivante est tenue jusqu'à elle (pas de micro-silences) ;
    sinon sa durée est ramenée à une valeur simple, et un silence suit."""
    nice = (12, 6, 4, 2, 1) if grid.ternary else (16, 12, 8, 6, 4, 3, 2, 1)
    bar = grid.bar
    for voice in (1, 2):
        groups: dict[int, list[TabNote]] = {}
        for n in notes:
            if n.voice == voice:
                groups.setdefault(n.slot, []).append(n)
        slots = sorted(groups)
        for i, slot in enumerate(slots):
            to_bar_end = bar - slot % bar
            gap = slots[i + 1] - slot if i + 1 < len(slots) else to_bar_end
            dur = max(n.duration for n in groups[slot])
            if dur >= 0.6 * gap or gap - dur <= 1 or gap <= grid.per_beat:
                dur = gap
            else:
                dur = next(v for v in nice if v <= dur)
            if dur > to_bar_end and dur - to_bar_end < 2:
                dur = to_bar_end                 # ne déborde pas d'un rien sur la mesure suivante
            dur = max(1, min(dur, bar))
            for n in groups[slot]:
                n.duration = dur


def simplify(notes: list[TabNote], grid: Grid, min_gap: float, max_together: int) -> list[TabNote]:
    """Rend la partie jouable au niveau visé :
    - pas plus de max_together notes attaquées ensemble (on garde la plus grave, la plus aiguë,
      puis les plus fortes) ;
    - au moins min_gap secondes entre deux attaques : entre deux attaques trop proches, on garde
      la plus importante (temps fort, mélodie, basse), et la note gardée sonne plus longtemps."""
    by_slot: dict[int, list[TabNote]] = {}
    for n in notes:
        by_slot.setdefault(n.slot, []).append(n)

    def trim(group: list[TabNote]) -> list[TabNote]:
        if len(group) <= max_together:
            return group
        ordered = sorted(group, key=lambda n: n.pitch)
        keep = {id(ordered[0]), id(ordered[-1])}
        keep |= {id(n) for n in ordered if n.role in (MELODY, LEAD)}
        for n in sorted(ordered[1:-1], key=lambda n: n.velocity, reverse=True):
            if len(keep) >= max_together:
                break
            keep.add(id(n))
        chosen = sorted((n for n in group if id(n) in keep), key=lambda n: n.role not in (MELODY, LEAD))
        return chosen[:max_together]

    def weight(slot: int, group: list[TabNote]) -> float:
        w = max(n.velocity for n in group)
        if slot % grid.bar == 0:
            w += 3
        elif slot % grid.per_beat == 0:
            w += 2
        if any(n.role in (MELODY, LEAD) for n in group):
            w += 4                                # la mélodie passe avant tout
        elif any(n.role == PLAIN for n in group):
            w += 2
        if any(n.role == BASS for n in group):
            w += 1
        return w

    kept: list[tuple[int, list[TabNote]]] = []
    for slot in sorted(by_slot):
        group = trim(by_slot[slot])
        if kept and grid.time(slot) - grid.time(kept[-1][0]) < min_gap - 1e-3:
            prev_slot, prev_group = kept[-1]
            before = kept[-2][0] if len(kept) > 1 else None
            replaces = weight(slot, group) > weight(prev_slot, prev_group) and (
                before is None or grid.time(slot) - grid.time(before) >= min_gap - 1e-3)
            if not replaces:
                continue
            kept.pop()
        kept.append((slot, group))
    return [n for _, group in kept for n in group]


LEGATO_ATTACK = 0.6      # en dessous (1 = attaque médiane du morceau), la note n'a pas été pincée


def mark_techniques(notes: list[TabNote], grid: Grid) -> dict:
    """Déduit les notes liées une fois les cordes choisies, à partir de la force d'attaque entendue.

    Une note seule qui suit, sur la même corde, une note encore tenue, et dont l'attaque est faible,
    n'a pas été pincée : la main gauche l'a produite. Le son ne dit pas comment (les essais sur un
    vrai morceau n'ont pas permis de distinguer un glissé d'un hammer-on) ; on applique donc la
    convention la plus courante : vers une corde à vide ou à une case d'écart, une liaison
    (hammer-on / pull-off) ; à deux cases ou plus, un glissé.

    Vibrato et bend ne sont pas marqués : relevés sur la hauteur en cours de note, ils donnaient
    surtout de fausses détections dès que plusieurs cordes sonnent. Renvoie le décompte."""
    alone: dict[int, int] = {}
    for n in notes:
        if not n.dead:
            alone[n.slot] = alone.get(n.slot, 0) + 1
    strings: dict[int, list[TabNote]] = {}
    for n in sorted(notes, key=lambda n: n.slot):
        if not n.dead:
            strings.setdefault(n.string, []).append(n)
    count = {"liaisons": 0, "glisses": 0}
    for line in strings.values():
        for a, b in zip(line, line[1:]):
            step = abs(b.fret - a.fret)
            if (step == 0 or step > 5 or a.harmonic or b.harmonic or b.attack >= LEGATO_ATTACK
                    or alone.get(b.slot, 0) != 1 or not 0 < b.slot - a.slot <= 2 * grid.per_beat
                    or a.slot + a.duration < b.slot - 1):
                continue
            if step >= 2 and a.fret > 0 and b.fret > 0:
                a.link = "sl"
                count["glisses"] += 1
            else:
                a.link = "h"
                count["liaisons"] += 1
    return count


_LOW_HITS = {35, 36, 41, 43, 45, 47}       # grosse caisse et toms graves : frappe de la paume ou du pouce


def add_percussion(notes: list[TabNote], hits: list[Note], grid: Grid, guitar: Guitar) -> list[TabNote]:
    """Ajoute les frappes percussives d'une guitare (caisse frappée, cordes étouffées) sous forme de
    notes mortes « X ». Une frappe grave va sur les cordes graves, une frappe claire au milieu ;
    elle prend une corde libre à cet instant, ou n'est pas écrite s'il n'y en a pas."""
    used: dict[int, set[int]] = {}
    for n in notes:
        used.setdefault(n.slot, set()).add(n.string)
    first = min((n.slot for n in notes), default=0)
    last = max((n.slot + n.duration for n in notes), default=0)
    seen: set[int] = set()
    out = list(notes)
    for hit in hits:
        slot = int(round(grid.position(hit.start)))
        if slot in seen or not first <= slot < last:
            continue
        seen.add(slot)
        busy = used.get(slot, set())
        for string in ((6, 5, 4) if hit.pitch in _LOW_HITS else (4, 3, 5)):
            if string not in busy:
                out.append(TabNote(slot, 1, guitar.open[6 - string], PLAIN, hit.velocity, string, 0, dead=True))
                break
    out.sort(key=lambda n: (n.slot, n.string))
    return out


# ---------------------------------------------------------------- doigté

# Harmoniques naturelles : en effleurant la corde au-dessus de la case 7 ou 5, on obtient une note
# située 19 ou 24 demi-tons au-dessus de la corde à vide. Un détecteur n'entend que la hauteur : une
# note très aiguë peut donc s'écrire soit tout en haut du manche, soit en harmonique près du sillet.
# Dans une forme, une harmonique est codée par sa case + _HARM.
_HARM = 100
_HARMONICS = {19: 7, 24: 5}          # intervalle au-dessus de la corde à vide -> case effleurée
_HARMONIC_PITCH = {7: 19, 5: 24}


def _fret(code: int) -> int:
    """Case réelle d'une position de forme (harmonique ou non)."""
    return code - _HARM if code >= _HARM else code


def _sounding(open_pitch: int, code: int) -> int:
    return open_pitch + (_HARMONIC_PITCH[code - _HARM] if code >= _HARM else code)


def _shapes(pitches: list[int], guitar: Guitar, harmonics: bool = True) -> list[tuple[tuple[int, int], ...]]:
    """Toutes les formes jouables : une (corde, case) par note, cordes distinctes,
    cases frettées tenant dans la main, 4 doigts au plus (l'index peut faire barré).

    harmonics : autoriser les harmoniques naturelles. Elles ne se jouent pas en même temps que des
    notes frettées (la main ne peut pas à la fois appuyer et effleurer) : dans une forme, une
    harmonique n'accompagne que des cordes à vide ou d'autres harmoniques à la même case."""
    options = []
    for p in pitches:
        places = [(6 - i, p - o) for i, o in enumerate(guitar.open) if 0 <= p - o <= guitar.frets]
        if harmonics:
            places += [(6 - i, _HARMONICS[p - o] + _HARM) for i, o in enumerate(guitar.open)
                       if p - o in _HARMONICS and _HARMONICS[p - o] <= guitar.frets]
        options.append(places)
    out = []
    for combo in product(*options):
        if len({s for s, _ in combo}) != len(combo):
            continue
        touched = {f for _, f in combo if f >= _HARM}
        if touched and (len(touched) > 1 or any(0 < f < _HARM for _, f in combo)):
            continue
        fretted = [_fret(f) for _, f in combo if f > 0]
        if fretted:
            low = min(fretted)
            if max(fretted) - low > guitar.reach:
                continue
            if sum(1 for f in fretted if f > low) > 3:
                continue
        out.append(combo)
    return out


# Pénalité par corde 1..6 selon le rôle : la basse au pouce sur les cordes graves,
# la mélodie sur les cordes aiguës, l'accompagnement au milieu.
_ROLE_PENALTY = {
    BASS: (4.0, 3.0, 2.0, 0.0, 0.0, 0.0),
    MELODY: (0.0, 0.0, 0.3, 1.2, 3.0, 4.0),
    CHORD: (1.0, 0.0, 0.0, 0.0, 0.6, 2.5),
    PLAIN: (0.0,) * 6,
    LEAD: (0.0,) * 6,
}


# Réglages du choix des positions, ajustés sur GuitarSet (enregistrements où la corde réellement
# jouée est connue : 360 extraits, cinq styles, six guitaristes) — voir README.
POSITION_CENTER = 5      # case de l'index autour de laquelle la main se tient le plus volontiers
POSITION_WEIGHT = 0.07   # coût par case d'éloignement de cette position
OPEN_COST = 0.0          # coût d'une corde à vide (les guitaristes en jouent moins qu'on ne croit)
SHIFT_BASE = 2.0         # coût fixe d'un déplacement de la main
SHIFT_PER_FRET = 0.8     # coût par case de déplacement


def _shape_cost(shape, roles, guitar: Guitar) -> float:
    cost = 0.0
    for (string, code), role in zip(shape, roles):
        fret = _fret(code)
        cost += _ROLE_PENALTY[role][string - 1]
        if code >= _HARM:
            cost += 1.2                      # une harmonique ne s'impose que si elle épargne un déplacement
        elif code == 0:
            cost += OPEN_COST
        if fret > guitar.comfort_fret:
            cost += 0.3 * (fret - guitar.comfort_fret)
    # voicing croisé : une note plus aiguë placée sur une corde plus grave
    ordered = sorted(shape, key=lambda sf: sf[0])
    pitches_desc = [_sounding(guitar.open[6 - s], f) for s, f in ordered]
    cost += 1.0 * sum(1 for a, b in zip(pitches_desc, pitches_desc[1:]) if b > a)
    return cost


def _at_position(shape, base_cost: float, pos: int, reach: int = REACH, center: int = POSITION_CENTER) -> float:
    """Coût de la forme quand l'index est à la case pos (inf si hors de portée)."""
    fretted = [_fret(f) for _, f in shape if f > 0]
    if not fretted:
        return base_cost
    if min(fretted) < pos or max(fretted) > pos + reach:
        return np.inf
    stretch = sum(1 for f in fretted if f == pos + 4)
    return base_cost + 0.9 * stretch + POSITION_WEIGHT * abs(pos - center)


def _hand_effort(tab: list[TabNote], before: int) -> float:
    """Difficulté d'un doigté pour la main gauche : cases parcourues par les déplacements de plus de
    deux cases, plus un forfait par note sacrifiée."""
    by_slot: dict[int, list[int]] = {}
    for n in tab:
        if n.fret > 0 and not n.dead:
            by_slot.setdefault(n.slot, []).append(n.fret)
    hands = [min(frets) for _, frets in sorted(by_slot.items())]
    return sum(abs(a - b) for a, b in zip(hands, hands[1:]) if abs(a - b) > 2) + 3.0 * (before - len(tab))


def assign_fingering(notes: list[TabNote], guitar: Guitar = Guitar(), drop_cost: float | None = None,
                     harmonic_gap: int | None = 2, pace: tuple[float, float] | None = None) -> list[TabNote]:
    """Remplit string/fret de chaque note (voir _assign) en choisissant où la main se tient.

    Sur des enregistrements où la corde jouée est connue (GuitarSet), les guitaristes se tiennent le
    plus souvent vers la case 5 ; mais beaucoup d'arrangements fingerstyle se jouent en bas du manche,
    avec des cordes à vide. On essaie donc les deux : la position médiane est gardée par défaut, et
    le bas du manche l'emporte seulement s'il est nettement plus facile (30 % d'effort en moins).

    harmonic_gap : nombre de doubles-croches libres exigé avant et après une harmonique naturelle
    (il faut le temps de venir effleurer la corde, puis de repartir) ; None = jamais d'harmonique.

    pace : (durée d'une double-croche en secondes, temps nécessaire à un déplacement de plus de quatre
    cases). S'il est donné, un tel déplacement n'est choisi entre deux attaques trop rapprochées que
    s'il n'existe aucune autre façon de jouer le passage."""
    import copy

    default = min(POSITION_CENTER, guitar.frets // 2)
    middle = _assign(copy.deepcopy(notes), guitar, drop_cost, default, harmonic_gap, pace)
    if default <= 1 or len(notes) < 8:
        return middle
    low = _assign(copy.deepcopy(notes), guitar, drop_cost, 1, harmonic_gap, pace)
    easier = _hand_effort(low, len(notes)) < 0.7 * _hand_effort(middle, len(notes)) - 2
    return low if easier else middle


def _assign(notes: list[TabNote], guitar: Guitar = Guitar(), drop_cost: float | None = None,
            center: int = POSITION_CENTER, harmonic_gap: int | None = 2,
            pace: tuple[float, float] | None = None) -> list[TabNote]:
    """Remplit string/fret de chaque note. Renvoie les notes conservées (les notes
    d'un accord physiquement injouable sont retirées, accompagnement d'abord).

    drop_cost : prix d'une note d'accompagnement sacrifiée. S'il est donné, l'algorithme peut
    alléger un accord (jamais sa mélodie ni sa note la plus grave) quand cela évite à la main
    un aller-retour le long du manche : c'est ce que fait un guitariste qui arrange un morceau."""
    by_slot: dict[int, list[TabNote]] = {}
    for n in notes:
        if not guitar.low <= n.pitch <= guitar.high:
            n.pitch = guitar.fit(n.pitch)
        if all(m.pitch != n.pitch for m in by_slot.setdefault(n.slot, [])):
            by_slot[n.slot].append(n)
    slots = sorted(by_slot)
    if not slots:
        return []

    drop_order = {CHORD: 0, PLAIN: 1, BASS: 2, MELODY: 3, LEAD: 3}
    groups: list[list[TabNote]] = []
    shapes_per_group = []
    allowed: dict[int, bool] = {}       # ce temps laisse-t-il le temps de jouer une harmonique ?
    for k, slot in enumerate(slots):
        before = slot - slots[k - 1] if k else 99
        after = slots[k + 1] - slot if k + 1 < len(slots) else 99
        allowed[slot] = harmonic_gap is not None and min(before, after) >= harmonic_gap
    for slot in slots:
        group = sorted(by_slot[slot], key=lambda n: n.pitch)
        if len(group) > 6:
            group = sorted(sorted(group, key=lambda n: (drop_order[n.role], n.velocity))[-6:],
                           key=lambda n: n.pitch)
        shapes = _shapes([n.pitch for n in group], guitar, allowed[slot])
        while not shapes and len(group) > 1:
            by_priority = sorted(group, key=lambda n: (drop_order[n.role], n.velocity))
            for victim in by_priority:
                rest = [n for n in group if n is not victim]
                shapes = _shapes([n.pitch for n in rest], guitar, allowed[slot])
                if shapes:
                    group = rest
                    break
            else:
                group = [n for n in group if n is not by_priority[0]]
        if not shapes:
            continue                                  # note isolée hors de l'instrument
        groups.append(group)
        shapes_per_group.append(shapes)
    if not groups:
        return []
    slots = [g[0].slot for g in groups]

    reach = guitar.reach
    positions = np.arange(1, max(2, guitar.frets - reach + 2))
    n_pos = len(positions)
    best_shape: list[list] = []          # [groupe][position] -> (notes jouées, forme)
    emission = np.full((len(groups), n_pos), np.inf)
    for i, (group, shapes) in enumerate(zip(groups, shapes_per_group)):
        # variantes : l'accord complet, ou allégé d'une ou deux notes d'accompagnement
        variants = [(group, shapes, 0.0)]
        if drop_cost is not None and len(group) >= 3:
            droppable = [n for n in group[1:] if n.role in (PLAIN, CHORD)]
            for count in (1, 2):
                if len(group) - count < 2:
                    break
                for gone in combinations(droppable, count):
                    rest = [n for n in group if all(n is not g for g in gone)]
                    lighter = _shapes([n.pitch for n in rest], guitar, allowed[group[0].slot])
                    if lighter:
                        variants.append((rest, lighter, drop_cost * count))
        options = [(kept, s, _shape_cost(s, [n.role for n in kept], guitar) + penalty)
                   for kept, kept_shapes, penalty in variants for s in kept_shapes]
        row = []
        for j, pos in enumerate(positions):
            costs = [_at_position(s, b, pos, reach, center) for _, s, b in options]
            k = int(np.argmin(costs))
            emission[i, j] = costs[k]
            row.append(options[k][:2])
        best_shape.append(row)
        if not np.isfinite(emission[i]).any():        # sécurité : ne jamais bloquer le calcul
            emission[i] = 50.0

    jump = np.abs(positions[:, None] - positions[None, :])            # [nouvelle, ancienne]
    # un déplacement de la main coûte cher : on préfère changer de corde que de position
    shift_cost = np.where(jump == 0, 0.0, SHIFT_BASE + SHIFT_PER_FRET * jump)

    total = emission[0].copy()
    back = np.zeros((len(groups), n_pos), dtype=int)
    for i in range(1, len(groups)):
        gap = slots[i] - slots[i - 1]
        ease = 0.6 if gap >= 4 else 1.0     # plus de temps = déplacement plus facile
        trans = shift_cost * ease
        if pace is not None and gap * pace[0] < pace[1] - 1e-3:
            trans = trans + np.where(jump > 4, 1000.0, 0.0)     # la main n'a pas le temps d'aller si loin
        # notes du groupe précédent qui sonnent encore : ne pas réutiliser leur corde,
        # et les garder sous les doigts
        if any(n.slot + n.duration > slots[i] for n in groups[i - 1]):
            extra = np.zeros((n_pos, n_pos))
            for a in range(n_pos):                       # ancienne position
                if not np.isfinite(total[a]):
                    continue
                prev = [sf for n, sf in zip(*best_shape[i - 1][a]) if n.slot + n.duration > slots[i]]
                for b in range(n_pos):                   # nouvelle position
                    if not np.isfinite(emission[i, b]):
                        continue
                    used = {s for s, _ in best_shape[i][b][1]}
                    pos = positions[b]
                    for string, code in prev:
                        fret = _fret(code)
                        if string in used:
                            extra[b, a] += 1.5
                        elif code >= _HARM:
                            continue                     # une harmonique sonne sans doigt posé
                        elif fret > 0 and not (pos <= fret <= pos + reach):
                            extra[b, a] += 1.0
            trans = trans + extra
        cand = trans + total[None, :]
        back[i] = cand.argmin(axis=1)
        total = cand[np.arange(n_pos), back[i]] + emission[i]

    j = int(total.argmin())
    kept: list[TabNote] = []
    for i in range(len(groups) - 1, -1, -1):
        for note, (string, code) in zip(*best_shape[i][j]):
            note.string, note.fret, note.harmonic = string, _fret(code), code >= _HARM
            kept.append(note)
        j = int(back[i][j])
    kept.sort(key=lambda n: (n.slot, n.string))
    return kept
