"""Server smoke test on a throwaway jobs folder.

    python tests/smoke.py <guitab executable> <job folder to copy> [tablature file to import]

Copies the job folder (it must hold analysis.json and meta.json) into a temporary jobs
directory, starts `guitab serve` on it and exercises every route that needs no analysis.
Exits with status 1 on the first failed check."""
import json
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

exe, job_src = str(Path(sys.argv[1]).resolve()), Path(sys.argv[2]).resolve()


def free_port():
    import socket
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


port = free_port()
base = f"http://127.0.0.1:{port}"
job_id = job_src.name
checks = 0


def call(path, method="GET", data=None, headers=None):
    request = urllib.request.Request(base + path, data=data, method=method, headers=headers or {})
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            return response.status, {k.lower(): v for k, v in response.headers.items()}, response.read()
    except urllib.error.HTTPError as error:
        return error.code, {k.lower(): v for k, v in error.headers.items()}, error.read()


def check(label, condition, detail=""):
    global checks
    checks += 1
    if not condition:
        print(f"FAILED  {label}  {detail}")
        raise SystemExit(1)
    print(f"ok      {label}")


def form(fields, file=None):
    """Multipart body; file = (file name, bytes)."""
    boundary = "----smoke"
    body = "".join(f'--{boundary}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n' for k, v in fields.items()).encode()
    if file is not None:
        body += (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{file[0]}"\r\n'
                 "Content-Type: application/octet-stream\r\n\r\n").encode() + file[1] + b"\r\n"
    return body + f"--{boundary}--\r\n".encode(), {"Content-Type": f"multipart/form-data; boundary={boundary}"}


with tempfile.TemporaryDirectory() as tmp:
    jobs = Path(tmp) / "jobs"
    shutil.copytree(job_src, jobs / job_id)
    (jobs / "0000000000aa").mkdir()      # an analysis that never finished
    legacy = "schema" not in json.loads((jobs / job_id / "result.json").read_text(encoding="utf-8")) \
        if (jobs / job_id / "result.json").exists() else False
    server = subprocess.Popen([exe, "serve", "--port", str(port), "--jobs", str(jobs), "--no-browser"],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            try:
                urllib.request.urlopen(base + "/api/jobs", timeout=1).read()
                break
            except OSError:
                time.sleep(0.1)
        if server.poll() is not None:
            raise SystemExit(f"the server did not start on port {port}")

        status, _, body = call("/api/info")
        info = json.loads(body)
        check("GET /api/info", status == 200 and info["app"] == "guitab" and info["tunings"][-1] == {"id": "auto"}
              and info["tunings"][0] == {"id": "standard", "strings": [40, 45, 50, 55, 59, 64]}
              and info["defaults"]["level"] == "intermediaire" and info["max_minutes"] == 12, body[:300])
        status, _, body = call("/api/setup")
        setup = json.loads(body)
        check("GET /api/setup", status == 200 and setup["state"] == "idle" and setup["error"] is None
              and set(setup["needs"]) == {"python", "ffmpeg", "engine", "soundfonts"}
              and info["setup_needed"] == (setup["needs"]["engine"] or setup["needs"]["ffmpeg"] or not info["engine"]), body)
        print("        capabilities:", {k: info[k] for k in ("engine", "ffmpeg", "separation", "beats", "tracks", "solo", "youtube")})
        check("unfinished job folder removed at start", not (jobs / "0000000000aa").exists())

        status, _, body = call("/api/jobs")
        listed = json.loads(body)["jobs"]
        check("GET /api/jobs", status == 200 and len(listed) == 1 and listed[0]["id"] == job_id
              and listed[0]["origin"] in ("youtube", "file") and len(listed[0]["options"]) == 12
              and listed[0]["kind"] == "transcription" and "duration" in listed[0]["summary"]
              and (listed[0]["summary"]["key"] is None or set(listed[0]["summary"]["key"]) == {"tonic", "major"}), body[:400])

        status, _, body = call(f"/api/jobs/{job_id}")
        job = json.loads(body)
        result = job.get("result", {})
        opened = json.loads(call("/api/jobs")[2])["jobs"][0]
        check("opening a job does not touch its dates", opened["created"] == listed[0]["created"]
              and opened["modified"] == listed[0]["modified"] == listed[0]["created"])
        check("GET /api/jobs/{id}" + (" (legacy rebuild)" if legacy else ""),
              status == 200 and job["status"] == "done" and result.get("schema") == 2 and result["ascii"].count("\n") > 5
              and isinstance(result["warnings"], list) and job["audio"] is True, body[:300])
        on_disk = json.loads((jobs / job_id / "result.json").read_text(encoding="utf-8"))
        check("result.json rewritten with schema 2", on_disk.get("schema") == 2)
        before = result

        data, headers = form({**before["options"], "level": "debutant", "capo": "2", "separate": "true", "percussion": "true"})
        status, _, body = call(f"/api/jobs/{job_id}/options", "POST", data, headers)
        job = json.loads(body)
        check("POST options", status == 200 and job["result"]["options"]["level"] == "debutant" and job["result"]["capo"] == 2
              and job["result"]["edits"] == 0, body[:300])
        result = job["result"]

        state = json.loads((jobs / job_id / "notes.json").read_text(encoding="utf-8"))
        slot = state["notes"][len(state["notes"]) // 2]["slot"]
        status, _, body = call(f"/api/jobs/{job_id}/beat?slot={slot}")
        frets = json.loads(body)
        check("GET beat", status == 200 and frets["slot"] == slot and len(frets["frets"]) == 6
              and any(f is not None for f in frets["frets"]), body)

        wanted = [0, None, None, None, None, 1]
        payload = json.dumps({"slot": slot, "frets": wanted, "upper": True}).encode()
        status, _, body = call(f"/api/jobs/{job_id}/edit", "POST", payload, {"Content-Type": "application/json"})
        job = json.loads(body)
        check("POST edit", status == 200 and job["result"]["edits"] == 1 and job["result"]["can_undo"], body[:200])
        status, _, body = call(f"/api/jobs/{job_id}/beat?slot={slot}")
        check("edit visible on the beat", json.loads(body)["frets"] == wanted, body)

        status, _, body = call(f"/api/jobs/{job_id}/undo", "POST")
        job = json.loads(body)
        check("POST undo", status == 200 and job["result"]["edits"] == 0 and job["result"]["can_redo"]
              and job["result"]["alphatex"] == result["alphatex"], body[:200])
        status, _, body = call(f"/api/jobs/{job_id}/redo", "POST")
        job = json.loads(body)
        check("POST redo", status == 200 and job["result"]["edits"] == 1 and not job["result"]["can_redo"], body[:200])

        payload = json.dumps({"slot": slot, "frets": [99, None, None, None, None, None]}).encode()
        status, _, body = call(f"/api/jobs/{job_id}/edit", "POST", payload, {"Content-Type": "application/json"})
        detail = json.loads(body)["detail"]
        check("edit out of range -> 422 with code", status == 422 and detail["code"] == "edit_fret_range"
              and detail["params"]["max_fret"] == result["max_fret"], body)
        status, _, body = call(f"/api/jobs/{job_id}/edit", "POST", b"{", {"Content-Type": "application/json"})
        check("unreadable edit -> 400", status == 400 and json.loads(body)["detail"]["code"] == "edit_unreadable", body)

        status, headers, body = call(f"/api/jobs/{job_id}/file/txt")
        check("download txt", status == 200 and "attachment" in headers.get("content-disposition", headers.get("Content-Disposition", ""))
              and body.decode("utf-8").count("\n") > 5 and b"\r\n" not in body, str(headers))
        status, headers, body = call(f"/api/jobs/{job_id}/file/midi")
        check("download midi", status == 200 and body[:4] == b"MThd")
        status, headers, body = call(f"/api/jobs/{job_id}/file/audio", headers={"Range": "bytes=0-99"})
        check("download audio (range)", status == 206 and len(body) == 100, f"{status} {len(body)}")
        status, _, body = call(f"/api/jobs/{job_id}/file/nope")
        check("unknown file -> 404", status == 404 and json.loads(body)["detail"]["code"] == "file_not_found", body)

        status, _, body = call("/api/jobs/zzz")
        check("bad id -> 404", status == 404 and json.loads(body)["detail"] == {"code": "job_not_found", "params": {}}, body)
        status, _, body = call("/api/jobs/0123456789ab")
        check("unknown job -> 404", status == 404 and json.loads(body)["detail"]["code"] == "job_gone", body)

        data, headers = form({"url": "https://example.com/video"})
        status, _, body = call("/api/transcribe", "POST", data, headers)
        code = json.loads(body)["detail"]["code"]
        expected = "bad_youtube_url" if info["engine"] and info["ffmpeg"] else ("ffmpeg_missing" if info["engine"] else "engine_missing")
        check(f"transcribe refused cleanly ({code})", status in (400, 503) and code == expected, body)
        data, headers = form({"start": "2:00", "end": "1:00", "url": "https://youtu.be/x"})
        status, _, body = call("/api/transcribe", "POST", data, headers)
        if info["engine"] and info["ffmpeg"]:
            check("empty excerpt -> 400", status == 400 and json.loads(body)["detail"]["code"] == "empty_excerpt", body)
        check("no job folder left behind", sorted(p.name for p in jobs.iterdir() if p.is_dir()) == [job_id])

        status, _, body = call(f"/api/jobs/{job_id}/cancel", "POST")
        check("POST cancel (idle job)", status == 200 and json.loads(body) == {"ok": True}, body)
        status, _, body = call("/")
        check("static index", status in (200, 404))
        # ---- library: rename, bundle export / import, tablature import
        payload = json.dumps({"title": "  Renamed tab \u00e9  "}).encode()
        status, _, body = call(f"/api/jobs/{job_id}", "PATCH", payload, {"Content-Type": "application/json"})
        check("PATCH rename", status == 200 and json.loads(body)["title"] == "Renamed tab \u00e9", body)
        status, _, body = call(f"/api/jobs/{job_id}", "PATCH", b'{"title": "   "}', {"Content-Type": "application/json"})
        check("empty title -> bad_title", status == 400 and json.loads(body)["detail"]["code"] == "bad_title", body)
        status, _, body = call(f"/api/jobs/{job_id}")
        renamed = json.loads(body)["result"]
        check("renamed result keeps the edit", renamed["title"] == "Renamed tab \u00e9" and renamed["edits"] == 1
              and renamed["ascii"].startswith("Renamed tab"), body[:200])
        status, headers, _ = call(f"/api/jobs/{job_id}/file/txt")
        check("download named after the new title", "Renamed%20tab" in headers.get("content-disposition", ""), str(headers))

        original = json.loads((job_src / "meta.json").read_text(encoding="utf-8"))["created"]
        entry = json.loads(call("/api/jobs")[2])["jobs"][0]
        check("created never changes, modified does", entry["created"] == original and entry["modified"] > original
              and time.time() - entry["modified"] < 120, f"{entry['created']} {entry['modified']} {original}")

        status, headers, bundle = call(f"/api/jobs/{job_id}/file/bundle")
        packed = json.loads(bundle)
        check("export bundle", status == 200 and packed["guitab"] == 1 and packed["notes"]["edits"] == 1
              and ".guitab" in headers.get("content-disposition", "") and "analysis" in packed, str(headers))
        tex = (jobs / job_id / "tab.alphatex").read_bytes()

        status, _, body = call(f"/api/jobs/{job_id}", "DELETE")
        check("DELETE", status == 200 and not (jobs / job_id).exists(), body)
        status, _, body = call("/api/jobs")
        check("library empty after delete", json.loads(body) == {"jobs": []}, body)

        data, headers = form({}, ("song.guitab", bundle))
        status, _, body = call("/api/import", "POST", data, headers)
        check("import bundle", status == 200, body)
        copy_id = json.loads(body)["id"]
        status, _, body = call(f"/api/jobs/{copy_id}")
        copy = json.loads(body)
        check("imported bundle gives the same tablature, edit included",
              copy["result"]["alphatex"] == renamed["alphatex"] and copy["result"]["edits"] == 1
              and copy["result"]["can_undo"] and copy["result"]["title"] == renamed["title"]
              and copy["result"]["options"] == renamed["options"], body[:200])
        status, _, body = call(f"/api/jobs/{copy_id}/undo", "POST")
        check("undo works on the imported bundle", status == 200 and json.loads(body)["result"]["edits"] == 0, body[:200])
        data, headers = form({}, ("broken.guitab", b'{"guitab": 1, "analysis": {"version": 2}}'))
        status, _, body = call("/api/import", "POST", data, headers)
        check("broken bundle -> import_invalid", status == 400 and json.loads(body)["detail"]["code"] == "import_invalid", body)

        if len(sys.argv) > 3:
            tex = Path(sys.argv[3]).read_bytes()
        summary = json.dumps({"bpm": 96, "meter": "4/4", "bars": 12, "notes": 80, "capo": 0, "tuning": "standard", "junk": [1]})
        data, headers = form({"summary": summary}, ("My song.tex", tex))
        status, _, body = call("/api/import", "POST", data, headers)
        check("import .tex", status == 200, body)
        tex_id = json.loads(body)["id"]
        status, _, body = call("/api/jobs")
        listed = json.loads(body)["jobs"]
        entry = next(j for j in listed if j["id"] == tex_id)
        keys = {"bpm", "meter", "notes", "bars", "capo", "key", "tuning", "source", "mode_used", "difficulty", "edits", "duration"}
        check("library lists both kinds with full summaries",
              len(listed) == 2 and all(set(j["summary"]) == keys for j in listed)
              and entry["kind"] == "import" and entry["origin"] == "import" and entry["title"] == "My song"
              and entry["summary"]["bpm"] == 96 and entry["summary"]["key"] is None and entry["audio"] is False
              and listed[0]["id"] == tex_id
              and next(j for j in listed if j["id"] == copy_id)["summary"]["tuning"] == copy["result"]["tuning"]["id"]
              and next(j for j in listed if j["id"] == copy_id)["summary"]["duration"] > 0, body[:600])
        status, _, body = call(f"/api/jobs/{tex_id}")
        shown = json.loads(body)
        check("GET imported job", shown == {"status": "done", "id": tex_id, "kind": "import", "title": "My song",
              "created": entry["created"], "format": "tex", "file": f"/api/jobs/{tex_id}/file/imported",
              "summary": entry["summary"], "audio": False, "can_reanalyze": False}, body)
        status, headers, body = call(shown["file"])
        check("imported file downloads byte-identical", status == 200 and body == tex
              and "My%20song.tex" in headers.get("content-disposition", ""), str(headers))
        for route, method in (("options", "POST"), ("reanalyze", "POST"), ("beat?slot=0", "GET"), ("edit", "POST"),
                              ("undo", "POST"), ("redo", "POST")):
            payload, headers = (json.dumps({"slot": 0, "frets": [None] * 6}).encode(), {"Content-Type": "application/json"}) \
                if route == "edit" else (form({}) if method == "POST" else (None, {}))
            status, _, body = call(f"/api/jobs/{tex_id}/{route}", method, payload, headers)
            check(f"{route} on an import -> imported_tab", status == 409 and json.loads(body)["detail"]["code"] == "imported_tab", body)
        data, headers = form({}, ("notes.zip", b"PK"))
        status, _, body = call("/api/import", "POST", data, headers)
        check("unknown format -> import_unsupported", status == 415 and json.loads(body)["detail"]["code"] == "import_unsupported", body)
        data, headers = form({}, ("big.gp", b"0" * (26 * 1024 * 1024)))
        status, _, body = call("/api/import", "POST", data, headers)
        check("oversized import -> import_too_big", status == 413 and json.loads(body)["detail"]["code"] == "import_too_big", body[:200])
        payload = json.dumps({"title": "Imported, renamed"}).encode()
        status, _, body = call(f"/api/jobs/{tex_id}", "PATCH", payload, {"Content-Type": "application/json"})
        status, _, body = call(f"/api/jobs/{tex_id}")
        check("rename an import", json.loads(body)["title"] == "Imported, renamed", body)

        for n in range(34):
            data, headers = form({"title": f"Tab {n}"}, ("t.alphatex", tex))
            call("/api/import", "POST", data, headers)
        status, _, body = call("/api/jobs")
        listed = json.loads(body)["jobs"]
        created = [j["created"] for j in listed]
        check("more than 30 jobs kept, newest first", len(listed) == 36 and created == sorted(created, reverse=True)
              and len([p for p in jobs.iterdir() if p.is_dir()]) == 36, str(len(listed)))
        status, _, body = call(f"/api/jobs/{tex_id}", "DELETE")
        check("DELETE an import", status == 200 and not (jobs / tex_id).exists(), body)
    finally:
        server.kill()
        server.wait()
print(f"{checks} checks passed")
