"""Repérage de la mélodie principale parmi des notes jouées ensemble.

La mélodie n'est pas « la note la plus aiguë à chaque instant » : entre deux notes de
mélodie, un arpège d'accompagnement monte parfois plus haut, et un détecteur invente de
temps en temps une note aiguë (harmonique). On cherche donc la *ligne* qui est à la fois
en haut, forte, et continue : elle avance par petits intervalles et ne saute pas sans
raison d'un registre à l'autre (programmation dynamique sur la suite des attaques)."""
from __future__ import annotations

from .audio import Note

_TOGETHER = 0.045        # attaques considérées simultanées (s)
_LOOKBACK = 8            # nombre d'attaques qu'une ligne peut enjamber
_CANDIDATES = 3          # notes les plus aiguës examinées à chaque attaque
_RESTART = 0.6           # coût de reprendre la ligne après un long passage sans mélodie


def _events(notes: list[Note]) -> list[list[Note]]:
    """Groupes de notes attaquées ensemble, la plus aiguë d'abord."""
    events: list[list[Note]] = []
    for n in sorted(notes, key=lambda n: n.start):
        if events and n.start - events[-1][0].start <= _TOGETHER:
            events[-1].append(n)
        else:
            events.append([n])
    for e in events:
        e.sort(key=lambda n: -n.pitch)
    return events


def _leap_cost(a: Note, b: Note) -> float:
    """Coût de passer de la note a à la note b dans la mélodie."""
    d = abs(b.pitch - a.pitch)
    cost = 0.0 if d <= 2 else 0.12 * (d - 2)
    if d > 12:
        cost += 0.25 * (d - 12)                 # au-delà de l'octave : très rare dans une mélodie
    if b.start - a.end > 1.5:
        cost *= 0.5                             # après un silence, la ligne peut repartir ailleurs
    return cost


def main_line(notes: list[Note], floor: int | None = None) -> list[Note]:
    """La mélodie principale : au plus une note par attaque, choisie parmi notes.
    floor : hauteur sous laquelle une note n'est jamais une mélodie."""
    if floor is not None:
        notes = [n for n in notes if n.pitch >= floor]
    events = _events(notes)
    if not events:
        return []
    loud = sorted(n.velocity for n in notes)[len(notes) // 2] or 1.0

    def level(n: Note) -> float:
        return min(2.0, n.velocity / loud)

    rewards: list[list[float]] = []
    for e in events:
        top = e[0].pitch
        rewards.append([1.0 + 0.6 * level(n) - 0.25 * (top - n.pitch)
                        + 0.3 * min(1.0, (n.end - n.start) / 0.4)      # une mélodie tient ses notes
                        for n in e[:_CANDIDATES]])

    def skip_cost(e: list[Note], line: int) -> float:
        """Coût d'ignorer l'attaque e quand la mélodie passe à la hauteur line."""
        top = e[0]
        if top.pitch >= line - 2:
            # note dans le registre de la mélodie ou au-dessus : on ne l'ignore que si elle est
            # faible (fausse détection probable)
            return 0.5 + 0.9 * level(top)
        return 0.05 if top.pitch < line - 4 else 0.3

    best: list[list[float]] = []
    back: list[list[tuple[int, int] | None]] = []
    prefix: list[tuple[float, tuple[int, int]]] = []       # meilleure ligne finissant avant ou à i
    for j, e in enumerate(events):
        scores, links = [], []
        for c, n in enumerate(e[:_CANDIDATES]):
            reward = rewards[j][c]
            top_score, top_link = reward, None             # début d'une ligne
            far = j - _LOOKBACK - 1
            if far >= 0:
                s = prefix[far][0] + reward - _RESTART
                if s > top_score:
                    top_score, top_link = s, prefix[far][1]
            for i in range(j - 1, max(-1, j - 1 - _LOOKBACK), -1):
                for k, m in enumerate(events[i][:_CANDIDATES]):
                    line = min(m.pitch, n.pitch)
                    skipped = sum(skip_cost(events[x], line) for x in range(i + 1, j))
                    s = best[i][k] + reward - _leap_cost(m, n) - skipped
                    if s > top_score:
                        top_score, top_link = s, (i, k)
            scores.append(top_score)
            links.append(top_link)
        best.append(scores)
        back.append(links)
        k = max(range(len(scores)), key=scores.__getitem__)
        here = (scores[k], (j, k))
        prefix.append(here if not prefix or here[0] >= prefix[-1][0] else prefix[-1])

    line: list[Note] = []
    link: tuple[int, int] | None = prefix[-1][1]
    while link is not None:
        j, k = link
        line.append(events[j][k])
        link = back[j][k]
    return line[::-1]
