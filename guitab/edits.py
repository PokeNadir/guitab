"""Retouches manuelles de la tablature.

Les notes de la tablature construite sont enregistrées dans notes.json, avec deux piles
(annuler / rétablir). Une retouche porte sur un *temps* entier : on donne, pour chacune des
six cordes, la case voulue (ou rien). Cela couvre changer une case, déplacer une note sur
une autre corde, en ajouter une et en supprimer une, avec un seul geste côté interface.

Reconstruire la tablature avec d'autres réglages repart de l'analyse : les retouches sont
alors perdues (l'interface prévient avant)."""
from __future__ import annotations

import json
from dataclasses import asdict
from pathlib import Path

from .audio import UserError
from .fingering import BASS, CHORD, LEAD, MELODY, PLAIN, Grid, Guitar, TabNote

FILE = "notes.json"
MAX_UNDO = 100


def _pack(notes: list[TabNote]) -> list[dict]:
    return [asdict(n) for n in notes]


def _unpack(rows: list[dict]) -> list[TabNote]:
    return [TabNote(**row) for row in rows]


def start(job_dir: Path, notes: list[TabNote], voices: dict | None = None, tuning: str = "standard") -> None:
    """Enregistre les notes d'une tablature fraîchement construite (sans retouche)."""
    state = {"notes": _pack(notes), "undo": [], "redo": [], "edits": 0, "voices": voices or {}, "tuning": tuning}
    (Path(job_dir) / FILE).write_text(json.dumps(state), encoding="utf-8")


def load(job_dir: Path) -> dict | None:
    try:
        return json.loads((Path(job_dir) / FILE).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def save(job_dir: Path, state: dict) -> None:
    (Path(job_dir) / FILE).write_text(json.dumps(state), encoding="utf-8")


def notes(state: dict) -> list[TabNote]:
    return _unpack(state["notes"])


def beat(state: dict, slot: int) -> list[int | None]:
    """Cases jouées sur ce temps, de la corde 6 (grave) à la corde 1 (aiguë)."""
    frets: list[int | None] = [None] * 6
    for n in state["notes"]:
        if n["slot"] == slot and 1 <= n["string"] <= 6 and not n.get("dead"):
            frets[6 - n["string"]] = n["fret"]
    return frets


def set_beat(state: dict, slot: int, frets: list[int | None], guitar: Guitar, grid: Grid,
             upper_voice: bool = True) -> dict:
    """Remplace les notes du temps `slot` par `frets` (corde 6 -> corde 1 ; None = corde muette).
    Renvoie le nouvel état, l'ancien étant poussé sur la pile « annuler »."""
    if len(frets) != 6:
        raise UserError("Il faut une valeur par corde.")
    for f in frets:
        if f is not None and not 0 <= f <= guitar.frets:
            raise UserError(f"Les cases vont de 0 à {guitar.frets} avec ces réglages.")
    if slot < 0:
        raise UserError("Ce temps est hors de la partition.")
    current = notes(state)
    # les frappes (X) du même temps sont gardées, sauf si une note est écrite sur leur corde
    here = {n.string: n for n in current if n.slot == slot and not n.dead}
    taken = {6 - i for i, f in enumerate(frets) if f is not None}
    others = [n for n in current if n.slot != slot or (n.dead and n.string not in taken)]
    two_voices = any(n.role in (MELODY, BASS, CHORD) for n in current)

    # durée d'une note ajoutée : celle de ses voisines sur ce temps, sinon jusqu'à l'attaque suivante
    following = min((n.slot for n in others if n.slot > slot), default=slot + grid.per_beat)
    default_duration = max(1, min(following - slot, grid.per_beat))

    result = list(others)
    changed = False
    for index, fret in enumerate(frets):
        string = 6 - index
        old = here.get(string)
        if fret is None:
            changed |= old is not None
            continue
        pitch = guitar.open[index] + fret
        if old is not None:
            if old.fret != fret:
                changed = True
                old.fret, old.pitch, old.harmonic = fret, pitch, False     # une case tapée est une note frettée
            result.append(old)
            continue
        changed = True
        if here:
            model = min(here.values(), key=lambda n: abs(n.string - string))
            role, duration, velocity = model.role, model.duration, model.velocity
        else:
            role = (MELODY if upper_voice else CHORD) if two_voices else PLAIN
            duration, velocity = default_duration, 0.8
        if role == LEAD:
            role = PLAIN                      # une note ajoutée à la main n'est pas « la mélodie repérée »
        result.append(TabNote(slot, duration, pitch, role, velocity, string, fret))
    if not changed:
        return state
    if not result:
        raise UserError("La tablature ne peut pas être vide : gardez au moins une note.")
    result.sort(key=lambda n: (n.slot, n.string))
    return dict(state, notes=_pack(result), undo=(state["undo"] + [state["notes"]])[-MAX_UNDO:], redo=[],
                edits=state.get("edits", 0) + 1)


def undo(state: dict) -> dict:
    if not state["undo"]:
        return state
    return dict(state, notes=state["undo"][-1], undo=state["undo"][:-1], redo=state["redo"] + [state["notes"]],
                edits=max(0, state.get("edits", 0) - 1))


def redo(state: dict) -> dict:
    if not state["redo"]:
        return state
    return dict(state, notes=state["redo"][-1], undo=state["undo"] + [state["notes"]], redo=state["redo"][:-1],
                edits=state.get("edits", 0) + 1)
