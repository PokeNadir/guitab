"""Serveur web local : python -m guitab.server

Les transcriptions sont conservées sur disque (dossier jobs/) : elles survivent à un
redémarrage et leurs réglages peuvent être modifiés sans refaire l'analyse."""
from __future__ import annotations

import json
import logging
import re
import shutil
import socket
import threading
import time
import urllib.request
import uuid
import webbrowser
from dataclasses import asdict
from pathlib import Path

from fastapi import FastAPI, File, Form, HTTPException, Request, UploadFile
from fastapi.responses import FileResponse, JSONResponse
from fastapi.staticfiles import StaticFiles

from . import audio, edits, fingering, pipeline
from .audio import UserError
from .pipeline import Cancelled, Options

ROOT = Path(__file__).resolve().parent
JOBS_DIR = ROOT.parent / "jobs"
MAX_UPLOAD = 2 * 1024 ** 3      # 2 Go
KEEP_JOBS = 30                  # transcriptions conservées dans l'historique
OPTION_KEYS = tuple(asdict(Options()))

JOBS_DIR.mkdir(exist_ok=True)
log = logging.getLogger("guitab")
if not log.handlers:
    _handler = logging.FileHandler(JOBS_DIR / "guitab.log", encoding="utf-8")
    _handler.setFormatter(logging.Formatter("%(asctime)s %(levelname)s %(message)s"))
    log.addHandler(_handler)
    log.setLevel(logging.INFO)
    log.propagate = False

app = FastAPI(title="Guitab")
running: dict[str, dict] = {}          # transcriptions en cours ou en attente
_worker_lock = threading.Lock()        # une analyse à la fois
_build_lock = threading.Lock()


@app.exception_handler(Exception)
async def unexpected(request: Request, exc: Exception):
    log.exception("erreur inattendue sur %s", request.url.path)
    return JSONResponse({"detail": "Une erreur inattendue est survenue. Réessayez ; si elle revient, "
                                   "relancez Guitab."}, status_code=500)


# ------------------------------------------------------------------ stockage

def _job_dir(job_id: str) -> Path:
    if not re.fullmatch(r"[0-9a-f]{12}", job_id):
        raise HTTPException(404, "Transcription introuvable.")
    return JOBS_DIR / job_id


def _read(path: Path) -> dict | None:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def _write(path: Path, data: dict) -> None:
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
    tmp.replace(path)


def _source(job_dir: Path) -> Path | None:
    files = [f for f in job_dir.glob("source.*") if f.suffix not in (".part", ".tmp")]
    return files[0] if files else None


def _history() -> list[dict]:
    items = []
    for meta_file in JOBS_DIR.glob("*/meta.json"):
        meta = _read(meta_file)
        busy = running.get(meta.get("id") if meta else "", {}).get("status") in ("queued", "running")
        if meta and not busy:
            items.append(meta)
    return sorted(items, key=lambda m: m.get("created", 0), reverse=True)


def _prune() -> None:
    """Supprime les dossiers orphelins et ne garde que les transcriptions récentes."""
    kept = {m["id"] for m in _history()[:KEEP_JOBS]}
    for folder in JOBS_DIR.iterdir():
        if folder.is_dir() and folder.name not in kept and folder.name not in running:
            shutil.rmtree(folder, ignore_errors=True)


def _save_done(job_id: str, job_dir: Path, result: dict, params: dict, origin: str) -> None:
    _write(job_dir / "result.json", result)
    _write(job_dir / "meta.json", {
        "id": job_id, "title": result["title"], "created": time.time(), "origin": origin,
        "params": params, "options": result["options"],
        "summary": {k: result[k] for k in ("bpm", "meter", "notes", "bars", "capo", "key")},
        "audio": (job_dir / "ecoute.mp3").exists(),
    })


def _public(job_id: str, result: dict, job_dir: Path) -> dict:
    meta = _read(job_dir / "meta.json") or {}
    return {"status": "done", "id": job_id, "result": result, "params": meta.get("params", {}),
            "audio": (job_dir / "ecoute.mp3").exists(), "can_reanalyze": _source(job_dir) is not None}


# ------------------------------------------------------------------ travail de fond

def _friendly(exc: Exception) -> str:
    text = str(exc)
    low = text.lower()
    if isinstance(exc, MemoryError) or "out of memory" in low or "alloc" in low:
        return ("L'ordinateur a manqué de mémoire pendant l'analyse. Fermez d'autres programmes ou "
                "choisissez un extrait plus court dans les réglages avancés.")
    if "urlopen" in low or "connection" in low or "getaddrinfo" in low or "huggingface" in low:
        return ("Un modèle d'analyse doit être téléchargé au premier lancement et Internet semble "
                "indisponible. Vérifiez la connexion puis réessayez.")
    return ("Une erreur inattendue a interrompu l'analyse. Réessayez ; si elle revient, essayez un "
            f"extrait plus court ou un autre fichier. (Détail technique : {type(exc).__name__})")


def _run(job_id: str, job_dir: Path, url: str, title: str, opts: Options, params: dict) -> None:
    job = running[job_id]

    def check() -> None:
        if job.get("cancel"):
            raise Cancelled()

    def progress(message: str, fraction: float) -> None:
        job.update(step=message, progress=round(fraction, 2))

    with _worker_lock:
        try:
            check()
            job.update(status="running", started=time.time())
            src = _source(job_dir)
            origin = job.get("origin", "fichier")
            if src is None:
                progress("Téléchargement depuis YouTube…", 0.01)
                src, title = audio.download_youtube(url, job_dir)
                check()
            analysis = pipeline.analyze(src, job_dir, sensitivity=params["sensitivity"],
                                        start=params["start"], end=params["end"],
                                        progress=progress, check=check)
            progress("Écriture de la tablature…", 0.96)
            result = pipeline.build(analysis, opts, title, job_dir)
            _save_done(job_id, job_dir, result, params, origin)
            job.update(status="done", step="Terminé", progress=1.0)
        except Cancelled:
            job.update(status="cancelled")
        except UserError as exc:
            job.update(status="error", error=str(exc))
        except Exception as exc:
            log.exception("échec de la transcription %s", job_id)
            job.update(status="error", error=_friendly(exc))
        finally:
            if job["status"] != "done" and not (job_dir / "meta.json").exists():
                shutil.rmtree(job_dir, ignore_errors=True)       # rien à garder
            job["finished"] = time.time()
    _prune()


def _launch(job_id: str, job_dir: Path, url: str, title: str, opts: Options, params: dict,
            origin: str) -> None:
    running[job_id] = {"status": "queued", "step": "En attente…", "progress": 0.0, "origin": origin,
                       "queued": time.time()}
    threading.Thread(target=_run, args=(job_id, job_dir, url, title, opts, params), daemon=True).start()


def _params(sensitivity: float, start: str, end: str) -> dict:
    def seconds(text: str) -> float | None:
        """Accepte « 90 », « 1:30 » ou « 1:02:03 » ; vide = pas de limite."""
        text = (text or "").strip().replace(",", ".")
        if not text:
            return None
        try:
            parts = [float(p) for p in text.split(":")]
        except ValueError:
            raise HTTPException(400, "Les temps de l'extrait doivent s'écrire en minutes:secondes, "
                                     "par exemple 1:30.")
        if len(parts) > 3 or any(p < 0 for p in parts):
            raise HTTPException(400, "Les temps de l'extrait doivent s'écrire en minutes:secondes, "
                                     "par exemple 1:30.")
        value = 0.0
        for p in parts:
            value = value * 60 + p
        return value or None

    a, b = seconds(start), seconds(end)
    if a is not None and b is not None and b <= a:
        raise HTTPException(400, "L'extrait est vide : la fin doit être après le début.")
    return {"sensitivity": min(1.0, max(0.0, float(sensitivity))), "start": a, "end": b}


# ------------------------------------------------------------------ API

@app.get("/api/info")
def info():
    gpu = False
    try:
        import torch
        gpu = bool(torch.cuda.is_available())
    except Exception:
        pass
    return {
        "app": "guitab",
        "ffmpeg": audio.ffmpeg_available(),
        "separation": audio.demucs_available(),
        "mesures": audio.beat_tracker_available(),
        "gpu": gpu,
        "max_minutes": pipeline.MAX_MINUTES,
        "tunings": [{"id": k, "label": v[0]} for k, v in fingering.TUNINGS.items()]
                   + [{"id": "auto", "label": "Automatique (cherche le plus adapté)"}],
        "meters": list(pipeline.METERS),
        "defaults": asdict(Options()),
    }


@app.post("/api/transcribe")
async def start(request: Request, file: UploadFile | None = File(None), url: str = Form(""),
                sensitivity: float = Form(0.5), start: str = Form(""), end: str = Form("")):
    form = await request.form()
    opts = Options.from_dict({k: form[k] for k in OPTION_KEYS if k in form})
    params = _params(sensitivity, start, end)
    url = url.strip()
    if file is None and not url:
        raise HTTPException(400, "Choisissez un fichier ou collez un lien YouTube.")
    if file is None and not audio.is_youtube_url(url):
        raise HTTPException(400, "Ce lien n'est pas un lien YouTube valide. Il doit ressembler à "
                                 "https://www.youtube.com/watch?v=… ou https://youtu.be/…")
    if not audio.ffmpeg_available():
        raise HTTPException(503, "ffmpeg n'est pas installé : Guitab ne peut pas lire les fichiers. "
                                 "Installez ffmpeg puis relancez Guitab.")
    if shutil.disk_usage(JOBS_DIR).free < 500 * 1024 ** 2:
        raise HTTPException(507, "Il reste moins de 500 Mo sur le disque. Libérez de la place puis réessayez.")

    job_id = uuid.uuid4().hex[:12]
    job_dir = JOBS_DIR / job_id
    job_dir.mkdir(parents=True)
    title, origin = "", "YouTube"
    if file is not None:
        origin = "fichier"
        name = Path(file.filename or "audio").name
        title = Path(name).stem[:120] or "Sans titre"
        suffix = re.sub(r"[^A-Za-z0-9.]", "", Path(name).suffix)[:10]
        size = 0
        try:
            with (job_dir / f"source{suffix}").open("wb") as out:
                while chunk := await file.read(1024 * 1024):
                    size += len(chunk)
                    if size > MAX_UPLOAD:
                        raise HTTPException(413, "Ce fichier dépasse 2 Go. Utilisez un fichier plus léger.")
                    out.write(chunk)
            if size == 0:
                raise HTTPException(400, "Ce fichier est vide.")
        except BaseException:
            shutil.rmtree(job_dir, ignore_errors=True)
            raise
    _launch(job_id, job_dir, url, title, opts, params, origin)
    return {"id": job_id}


@app.get("/api/jobs")
def history():
    return {"jobs": _history()[:KEEP_JOBS]}


@app.get("/api/jobs/{job_id}")
def status(job_id: str):
    job_dir = _job_dir(job_id)
    job = running.get(job_id)
    if job and job["status"] in ("queued", "running"):
        waiting = sum(1 for j in running.values()
                      if j["status"] in ("queued", "running") and j["queued"] < job["queued"])
        return {"status": job["status"], "step": job["step"], "progress": job["progress"], "ahead": waiting}
    if job and job["status"] in ("error", "cancelled"):
        running.pop(job_id, None)      # signalé une fois ; un ancien résultat éventuel reste lisible
        return {"status": job["status"], "error": job.get("error", "")}
    result = _read(job_dir / "result.json")
    if result is None:
        raise HTTPException(404, "Cette transcription n'existe plus. Relancez-la.")
    running.pop(job_id, None)
    return _public(job_id, result, job_dir)


@app.post("/api/jobs/{job_id}/options")
async def rebuild(job_id: str, request: Request):
    """Applique de nouveaux réglages à une transcription déjà analysée (rapide)."""
    job_dir = _job_dir(job_id)
    form = await request.form()
    opts = Options.from_dict({k: form[k] for k in OPTION_KEYS if k in form})
    analysis = pipeline.load_analysis(job_dir)
    meta = _read(job_dir / "meta.json")
    if analysis is None or meta is None:
        raise HTTPException(404, "Cette transcription n'existe plus. Relancez-la.")
    with _build_lock:
        try:
            result = pipeline.build(analysis, opts, meta["title"], job_dir)
        except UserError as exc:
            raise HTTPException(422, str(exc))
        _save_done(job_id, job_dir, result, meta.get("params", {}), meta.get("origin", "fichier"))
    return _public(job_id, result, job_dir)


# ------------------------------------------------------------------ retouches manuelles

def _retouch(job_id: str, change) -> dict:
    """Applique une transformation aux notes retouchées et redessine la tablature."""
    job_dir = _job_dir(job_id)
    analysis = pipeline.load_analysis(job_dir)
    meta = _read(job_dir / "meta.json")
    if analysis is None or meta is None:
        raise HTTPException(404, "Cette transcription n'existe plus. Relancez-la.")
    with _build_lock:
        state = edits.load(job_dir)
        if state is None:
            raise HTTPException(409, "Cette tablature a été créée avant l'arrivée des retouches. Changez un "
                                     "réglage (par exemple le niveau, puis remettez-le) pour la reconstruire.")
        try:
            result = pipeline.build(analysis, Options.from_dict(meta["options"]), meta["title"], job_dir,
                                    edited=state, change=change)
        except UserError as exc:
            raise HTTPException(422, str(exc))
        _save_done(job_id, job_dir, result, meta.get("params", {}), meta.get("origin", "fichier"))
    return _public(job_id, result, job_dir)


@app.get("/api/jobs/{job_id}/beat")
def beat(job_id: str, slot: int):
    """Cases jouées sur un temps, de la corde grave à la corde aiguë."""
    state = edits.load(_job_dir(job_id))
    if state is None:
        raise HTTPException(409, "Cette tablature a été créée avant l'arrivée des retouches. Changez un "
                                 "réglage (par exemple le niveau, puis remettez-le) pour la reconstruire.")
    return {"slot": slot, "frets": edits.beat(state, slot)}


@app.post("/api/jobs/{job_id}/edit")
async def edit(job_id: str, request: Request):
    """Remplace les notes d'un temps : {slot, frets: [corde 6 … corde 1], upper}."""
    try:
        data = await request.json()
        slot = int(data["slot"])
        frets = [None if f is None or f == "" else int(f) for f in data["frets"]]
        upper = bool(data.get("upper", True))
    except (ValueError, KeyError, TypeError):
        raise HTTPException(400, "Retouche illisible.")
    return _retouch(job_id, lambda state, guitar, grid: edits.set_beat(state, slot, frets, guitar, grid, upper))


@app.post("/api/jobs/{job_id}/undo")
def undo(job_id: str):
    return _retouch(job_id, lambda state, guitar, grid: edits.undo(state))


@app.post("/api/jobs/{job_id}/redo")
def redo(job_id: str):
    return _retouch(job_id, lambda state, guitar, grid: edits.redo(state))


@app.post("/api/jobs/{job_id}/reanalyze")
async def reanalyze(job_id: str, request: Request, sensitivity: float = Form(0.5),
                    start: str = Form(""), end: str = Form("")):
    """Refait l'analyse du même morceau (autre sensibilité ou autre extrait)."""
    job_dir = _job_dir(job_id)
    meta = _read(job_dir / "meta.json")
    if meta is None or _source(job_dir) is None:
        raise HTTPException(404, "Le fichier d'origine n'est plus disponible. Déposez-le de nouveau.")
    if job_id in running and running[job_id]["status"] in ("queued", "running"):
        raise HTTPException(409, "Cette transcription est déjà en cours.")
    form = await request.form()
    opts = Options.from_dict({k: form[k] for k in OPTION_KEYS if k in form})
    _launch(job_id, job_dir, "", meta["title"], opts, _params(sensitivity, start, end),
            meta.get("origin", "fichier"))
    return {"id": job_id}


@app.post("/api/jobs/{job_id}/cancel")
def cancel(job_id: str):
    _job_dir(job_id)
    job = running.get(job_id)
    if job and job["status"] in ("queued", "running"):
        job["cancel"] = True
    return {"ok": True}


@app.delete("/api/jobs/{job_id}")
def delete(job_id: str):
    job_dir = _job_dir(job_id)
    job = running.get(job_id)
    if job and job["status"] in ("queued", "running"):
        raise HTTPException(409, "Cette transcription est en cours : annulez-la d'abord.")
    running.pop(job_id, None)
    shutil.rmtree(job_dir, ignore_errors=True)
    return {"ok": True}


@app.get("/api/jobs/{job_id}/file/{kind}")
def download(job_id: str, kind: str):
    files = {"midi": ("tab.mid", "audio/midi", ".mid"), "txt": ("tab.txt", "text/plain; charset=utf-8", ".txt"),
             "audio": ("ecoute.mp3", "audio/mpeg", None)}
    job_dir = _job_dir(job_id)
    if kind not in files or not (job_dir / files[kind][0]).exists():
        raise HTTPException(404, "Fichier introuvable.")
    filename, mime, ext = files[kind]
    if ext is None:
        return FileResponse(job_dir / filename, media_type=mime)
    meta = _read(job_dir / "meta.json") or {}
    title = re.sub(r'[\\/:*?"<>|\x00-\x1f]', "_", meta.get("title", "tab")).strip(" .") or "tab"
    return FileResponse(job_dir / filename, media_type=mime, filename=f"{title}{ext}")


app.mount("/", StaticFiles(directory=ROOT / "static", html=True), name="static")


# ------------------------------------------------------------------ lancement

def _already_running(port: int) -> bool:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/info", timeout=1.5) as resp:
            return json.loads(resp.read()).get("app") == "guitab"
    except Exception:
        return False


def _port_free(port: int) -> bool:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        try:
            s.bind(("127.0.0.1", port))
            return True
        except OSError:
            return False


def open_browser(address: str) -> None:
    """Ouvre Guitab dans Google Chrome s'il est installé, sinon dans le navigateur par défaut."""
    import os
    import subprocess

    candidates = [Path(os.environ.get(var, "")) / "Google/Chrome/Application/chrome.exe"
                  for var in ("PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA") if os.environ.get(var)]
    for chrome in candidates:
        if chrome.is_file():
            try:
                subprocess.Popen([str(chrome), address])
                return
            except OSError:
                break
    webbrowser.open(address)


def main() -> None:
    import sys

    import uvicorn

    for stream in (sys.stdout, sys.stderr):          # accents lisibles dans la console Windows
        try:
            stream.reconfigure(encoding="utf-8")
        except Exception:
            pass
    if _already_running(8000):
        print("Guitab est déjà lancé : ouverture dans le navigateur.")
        open_browser("http://127.0.0.1:8000")
        return
    port = next((p for p in range(8000, 8020) if _port_free(p)), None)
    if port is None:
        print("Aucun port libre entre 8000 et 8019 : fermez les programmes qui les utilisent.")
        return
    if not audio.ffmpeg_available():
        print("ATTENTION : ffmpeg est introuvable. Guitab s'ouvre, mais ne pourra lire aucun fichier\n"
              "tant que ffmpeg n'est pas installé (https://ffmpeg.org).")
    _prune()
    address = f"http://127.0.0.1:{port}"
    print(f"Guitab est prêt : {address}\nLaissez cette fenêtre ouverte ; fermez-la pour arrêter Guitab.")
    threading.Timer(1.0, lambda: open_browser(address)).start()
    uvicorn.run(app, host="127.0.0.1", port=port, log_level="warning")


if __name__ == "__main__":
    main()
