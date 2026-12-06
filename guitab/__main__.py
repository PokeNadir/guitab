"""Ligne de commande : python -m guitab chanson.mp3 [options]   (python -m guitab -h pour l'aide)"""
import argparse
import sys
import tempfile
from pathlib import Path

from .audio import UserError, download_youtube
from .pipeline import METERS, Options, transcribe
from .fingering import TUNINGS


def main() -> int:
    ap = argparse.ArgumentParser(prog="guitab", description="Convertit un audio/vidéo en tablature de guitare.")
    ap.add_argument("source", help="fichier audio/vidéo ou lien YouTube")
    ap.add_argument("-o", "--sortie", type=Path, help="dossier de sortie (défaut : à côté du fichier)")
    ap.add_argument("--mode", choices=["fingerstyle", "fidele"], default="fingerstyle",
                    help="fingerstyle : mélodie + basse + accords ; fidele : toutes les notes telles quelles")
    ap.add_argument("--niveau", choices=["debutant", "intermediaire", "avance"], default="intermediaire")
    ap.add_argument("--accordage", choices=list(TUNINGS), default="standard")
    ap.add_argument("--capo", default="0", help="0 à 9, ou auto")
    ap.add_argument("--mesure", choices=["auto", *METERS], default="auto")
    ap.add_argument("--tempo", choices=["auto", "double", "moitie"], default="auto")
    ap.add_argument("--grille", choices=["auto", "croche", "double"], default="auto")
    ap.add_argument("--octave", choices=["auto", "-1", "0", "1"], default="auto", help="octave de la mélodie")
    ap.add_argument("--sans-separation", action="store_true", help="mode fidèle : garder tous les instruments")
    ap.add_argument("--sensibilite", type=float, default=0.5, help="0 = strict, 1 = capte tout (défaut 0.5)")
    ap.add_argument("--debut", type=float, help="début de l'extrait, en secondes")
    ap.add_argument("--fin", type=float, help="fin de l'extrait, en secondes")
    args = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")

    opts = Options.from_dict({
        "mode": args.mode, "level": args.niveau, "tuning": args.accordage, "capo": args.capo,
        "meter": args.mesure, "tempo": args.tempo, "grid": args.grille, "octave": args.octave,
        "separate": not args.sans_separation,
    })
    try:
        title = None
        if args.source.startswith(("http://", "https://")):
            print("Téléchargement de la vidéo…", file=sys.stderr)
            tmp = tempfile.TemporaryDirectory()
            src, title = download_youtube(args.source, Path(tmp.name))
            out = args.sortie or Path.cwd() / "youtube_tab"
        else:
            src = Path(args.source)
            if not src.is_file():
                print(f"Fichier introuvable : {src}", file=sys.stderr)
                return 1
            out = args.sortie or src.with_name(src.stem + "_tab")
        res = transcribe(src, out, opts, sensitivity=args.sensibilite, start=args.debut, end=args.fin,
                         title=title, progress=lambda m, f: print(m, file=sys.stderr))
    except UserError as exc:
        print(f"Erreur : {exc}", file=sys.stderr)
        return 1
    print(res["ascii"])
    for w in res["warnings"]:
        print(f"Attention : {w}", file=sys.stderr)
    for voice, origin in res["voices"].items():
        print(f"{voice} : {origin}", file=sys.stderr)
    print(f"{res['notes']} notes, {res['bars']} mesures, {res['bpm']} à la "
          f"{'noire pointée' if res['ternary'] else 'noire'}, mesure {res['meter']}, capo {res['capo']}, "
          f"tonalité {res['key']} -> {out}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
