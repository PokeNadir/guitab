"""Command line of the analysis engine. One JSON object per line on standard output:

    {"event": "progress", "step": "<code>", "fraction": 0.42}
    {"event": "done", ...}
    {"event": "error", "code": "<code>", "params": {...}}      (exit status 2)

Libraries print freely to both streams; the caller ignores every line that is not JSON."""
from __future__ import annotations

import argparse
import json
import logging
import sys
from pathlib import Path


def emit(**event) -> None:
    sys.stdout.write(json.dumps(event, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def main() -> int:
    parser = argparse.ArgumentParser(prog="guitab_engine")
    commands = parser.add_subparsers(dest="command", required=True)
    one = commands.add_parser("analyze")
    one.add_argument("--src", type=Path, required=True)
    one.add_argument("--out", type=Path, required=True)
    one.add_argument("--sensitivity", type=float, default=0.5)
    one.add_argument("--start", type=float)
    one.add_argument("--end", type=float)
    two = commands.add_parser("download")
    two.add_argument("--url", required=True)
    two.add_argument("--out", type=Path, required=True)
    commands.add_parser("info")
    args = parser.parse_args()

    logging.basicConfig(stream=sys.stderr, level=logging.WARNING, format="%(asctime)s %(levelname)s %(message)s")
    from . import audio

    if args.command == "info":
        import importlib.util
        emit(ffmpeg=audio.ffmpeg_available(), separation=audio.demucs_available(),
             beats=audio.beat_tracker_available(), tracks=audio.tracks_model_available(),
             solo=audio.guitar_model_available(), youtube=importlib.util.find_spec("yt_dlp") is not None)
        return 0
    try:
        if args.command == "download":
            emit(event="progress", step="download", fraction=0.01)
            path, title = audio.download_youtube(args.url, args.out)
            emit(event="done", file=path.name, title=title)
        else:
            from .analyze import analyze
            analyze(args.src, args.out, sensitivity=args.sensitivity, start=args.start, end=args.end,
                    progress=lambda step, fraction: emit(event="progress", step=step, fraction=fraction))
            emit(event="done")
    except audio.EngineError as exc:
        emit(event="error", code=exc.code, params=exc.params)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
