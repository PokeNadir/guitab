"""Rendu de la tablature : texte ASCII, alphaTex (affichage/lecture) et MIDI."""
from __future__ import annotations

from pathlib import Path

from .fingering import BASS, Grid, Guitar, TabNote

NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
NOMS_FR = ["Do", "Do♯", "Ré", "Mi♭", "Mi", "Fa", "Fa♯", "Sol", "La♭", "La", "Si♭", "Si"]

# valeurs de notes : durée en doubles-croches -> écriture alphaTex
_VALUES = {16: "1", 12: "2{d}", 8: "2", 6: "4{d}", 4: "4", 3: "8{d}", 2: "8", 1: "16"}


def _split(pos: int, length: int, ternary: bool, is_note: bool) -> list[int]:
    """Découpe une durée en valeurs de notes (en doubles-croches) qui respectent la lecture
    de la mesure : en binaire les valeurs tombent sur les divisions du temps ; en ternaire
    (6/8, 12/8) le temps est une noire pointée."""
    pieces = []
    while length > 0:
        if ternary:
            in_beat = pos % 6
            allowed = [v for v, ok in (
                (12, in_beat == 0), (6, in_beat == 0), (4, in_beat in (0, 2)),
                (3, in_beat in (0, 3)), (2, pos % 2 == 0), (1, True)) if ok]
        else:
            allowed = [v for v in (16, 8, 4, 2, 1) if pos % v == 0]
            if is_note and pos % 4 == 0:             # une valeur pointée part d'un temps
                allowed += [12, 6, 3]
        piece = max(v for v in allowed if v <= length)
        pieces.append(piece)
        pos += piece
        length -= piece
    return pieces


def count_bars(notes: list[TabNote], bar: int) -> int:
    if not notes:
        return 0
    return (max(n.slot + n.duration for n in notes) + bar - 1) // bar


def _effects(n: TabNote) -> str:
    """Effets d'une note en alphaTex : laisser sonner, harmonique, liaison ou glissé vers la suivante,
    vibrato, bend."""
    parts = []
    if not n.dead:
        parts.append("lr")       # laisser sonner : une corde de guitare ne s'arrête pas à la note suivante
    if n.harmonic:
        parts.append("nh")
    if n.link:
        parts.append(n.link)
    if n.vibrato:
        parts.append("v")
    if n.bend:
        parts.append(f"b (0 {n.bend})")
    return " ".join(parts)


def _voice_bars(notes: list[TabNote], n_bars: int, grid: Grid) -> list[str]:
    """Écrit une voix, mesure par mesure, en alphaTex."""
    bar_len = grid.bar
    groups: dict[int, list[TabNote]] = {}
    for n in notes:
        groups.setdefault(n.slot, []).append(n)
    slots = sorted(groups)
    bars: list[list[str]] = [[] for _ in range(n_bars)]

    def emit(start: int, length: int, positions=None, roll: int = 0):
        tied = False
        while length > 0:
            bar, in_bar = divmod(start, bar_len)
            chunk = min(length, bar_len - in_bar)
            pos = in_bar
            for piece in _split(in_bar, chunk, grid.ternary, positions is not None):
                value = _VALUES[piece]
                if positions is None:
                    bars[bar].append(f"r.{value}")
                else:
                    frets = [("-" if tied and f != "x" else str(f)) + f".{s}" + ("" if tied or not fx else "{" + fx + "}")
                             for s, f, fx in positions]
                    tok = frets[0] if len(frets) == 1 else "(" + " ".join(frets) + ")"
                    # accord égrené : flèche d'arpège (ad = du grave vers l'aigu)
                    if roll and not tied and len(frets) >= 3:
                        effect = "ad" if roll > 0 else "au"
                        # une valeur pointée porte déjà un effet ({d}) : un seul groupe d'accolades
                        value = f"{value[:-1]} {effect}}}" if value.endswith("}") else f"{value}{{{effect}}}"
                    bars[bar].append(f"{tok}.{value}")
                    tied = True
                pos += piece
            start += chunk
            length -= chunk

    cursor = 0
    total = n_bars * bar_len
    for i, slot in enumerate(slots):
        if slot < cursor or slot >= total:
            continue
        group = groups[slot]
        dur = max(n.duration for n in group)
        if i + 1 < len(slots):
            dur = min(dur, slots[i + 1] - slot)
        dur = max(1, min(dur, total - slot))
        if slot > cursor:
            emit(cursor, slot - cursor)
        emit(slot, dur, sorted((n.string, "x" if n.dead else n.fret, _effects(n)) for n in group),
             max((n.rolled for n in group), key=abs))
        cursor = slot + dur
    if cursor < total:
        emit(cursor, total - cursor)
    return [" ".join(b) for b in bars]


def to_alphatex(notes: list[TabNote], bpm: float, title: str, grid: Grid, guitar: Guitar) -> str:
    """bpm : temps par minute (en ternaire, le temps est une noire pointée)."""
    tuning_names = " ".join(f"{NOTE_NAMES[p % 12]}{p // 12 - 1}" for p in reversed(guitar.tuning))
    safe_title = " ".join(title.replace('"', "'").replace("\\", "/").split()) or "Tablature"
    top, bottom = grid.signature
    quarter_bpm = bpm * 1.5 if grid.ternary else bpm
    head = f'\\title "{safe_title}"\n\\tempo {max(20, min(400, int(round(quarter_bpm))))}\n.\n'
    head += f'\\track "Guitare"\n\\staff{{tabs}}\n\\tuning {tuning_names}\n'
    if guitar.capo:
        head += f"\\capo {guitar.capo}\n"
    head += f"\\ts {top} {bottom}\n"
    n_bars = count_bars(notes, grid.bar)
    upper = [n for n in notes if n.voice == 1]
    lower = [n for n in notes if n.voice == 2]
    if not lower or not upper:
        return head + " |\n".join(_voice_bars(upper or lower, n_bars, grid)) + "\n"
    return (head + "\\voice\n" + " |\n".join(_voice_bars(upper, n_bars, grid))
            + "\n\\voice\n" + " |\n".join(_voice_bars(lower, n_bars, grid)) + "\n")


def tuning_label(guitar: Guitar) -> str:
    return " ".join(NOMS_FR[p % 12] for p in guitar.tuning)


def to_ascii(notes: list[TabNote], bpm: float, title: str, grid: Grid, guitar: Guitar,
             line_width: int = 100) -> str:
    bar_len = grid.bar
    n_bars = count_bars(notes, bar_len)
    width = 3
    cells = [[["-" * width for _ in range(bar_len)] for _ in range(6)] for _ in range(n_bars)]
    for n in notes:
        bar, slot = divmod(n.slot, bar_len)
        if 0 <= bar < n_bars:
            cells[bar][n.string - 1][slot] = ("x" if n.dead else f"<{n.fret}>" if n.harmonic else str(n.fret)).ljust(width, "-")

    names = [NOTE_NAMES[p % 12] for p in reversed(guitar.tuning)]
    names[0] = names[0].lower()
    pad = max(len(n) for n in names)
    top, bottom = grid.signature
    lines = [
        title,
        f"Tempo : {int(round(bpm))} à la {'noire pointée' if grid.ternary else 'noire'}   "
        f"Mesure : {top}/{bottom}   Accordage : {tuning_label(guitar)}"
        + (f"   Capo : case {guitar.capo} (les chiffres sont comptés depuis le capo)" if guitar.capo else ""),
        f"Chaque mesure est divisée en {bar_len} doubles-croches (3 caractères chacune).",
        "",
    ]
    bars_per_line = max(1, (line_width - pad - 1) // (bar_len * width + 2))
    for first in range(0, n_bars, bars_per_line):
        chunk = range(first, min(first + bars_per_line, n_bars))
        lines.append(" " * (pad + 1) + "".join(str(b + 1).ljust(bar_len * width + 2) for b in chunk))
        for s in range(6):
            row = names[s].ljust(pad) + "|"
            for b in chunk:
                row += "-" + "".join(cells[b][s]) + "|"
            lines.append(row)
        lines.append("")
    return "\n".join(lines)


def to_midi(notes: list[TabNote], bpm: float, grid: Grid, path: Path) -> Path:
    import pretty_midi

    pm = pretty_midi.PrettyMIDI(initial_tempo=max(20.0, bpm * (1.5 if grid.ternary else 1.0)))
    guitar = pretty_midi.Instrument(program=25, name="Guitare")
    t0 = grid.time(0)
    for n in notes:
        if n.dead:
            continue                              # une frappe n'a pas de hauteur à jouer
        start = max(0.0, grid.time(n.slot) - t0)
        end = max(start + 0.05, grid.time(n.slot + n.duration) - t0)
        boost = 0.1 if n.role == BASS else 0.0
        guitar.notes.append(pretty_midi.Note(
            velocity=int(50 + 70 * min(1.0, n.velocity + boost)),
            pitch=max(0, min(127, n.pitch)), start=start, end=end,
        ))
    pm.instruments.append(guitar)
    pm.write(str(path))
    return path
