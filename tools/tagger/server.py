#!/usr/bin/env python3
"""Local HTTP/1.1 daemon for Lain visual tagging (JoyTag).

Follows lain-parser's service layout: serves GET /health, GET /taxonomy,
POST /tag, POST /tag-batch, and POST /unload over both a Unix socket
(<data-dir>/tagger.sock) and loopback TCP (127.0.0.1:9378).
"""

from __future__ import annotations

import argparse
import inspect
import json
import logging
import os
import queue
import signal
import socket
import socketserver
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from typing import Callable

from frames import extract_media_frames
from models import SUPPORTED_MODELS, ModelManager, preprocess_frames
from taxonomy import DEFAULT_TAXONOMY_PATH, Taxonomy

log = logging.getLogger("lain-tagger")

MAX_BATCH_ITEMS = 64
DEFAULT_BATCH_WORKERS = 4
DEFAULT_QUEUE_SIZE = 6


def _default_title(media_path: Path) -> str:
    stem = media_path.stem.strip()
    if stem and len(stem) >= 4 and not stem.isdigit():
        return stem
    parent = media_path.parent.name.strip()
    return f"{parent} {stem}".strip() if parent else stem


class TaggerService:
    """Core request logic, separated from HTTP transport for easy testing."""

    def __init__(
        self,
        taxonomy: Taxonomy,
        models: ModelManager,
        extractor: Callable[..., tuple[list, int]] = extract_media_frames,
    ) -> None:
        self.taxonomy = taxonomy
        self.models = models
        self.extractor = extractor
        try:
            self._extractor_accepts_workers = "workers" in inspect.signature(extractor).parameters
        except (TypeError, ValueError):
            self._extractor_accepts_workers = False

    def _extract(self, media_path: Path, max_frames: int, workers: int) -> tuple[list, int]:
        if self._extractor_accepts_workers:
            return self.extractor(media_path, max_frames, workers=workers)
        return self.extractor(media_path, max_frames)

    def health(self) -> dict[str, object]:
        st = self.models.status()
        return {
            "status": "ok",
            "service": "lain-tagger",
            "taxonomy_version": self.taxonomy.version,
            "taxonomy_count": len(self.taxonomy.rules),
            **st,
        }

    def _format_result(
        self,
        model: str,
        device: str,
        extracted: int,
        used: int,
        frame_probs: list[dict[str, float]],
        elapsed_ms: int,
        include_raw: bool = False,
        title: str = "",
    ) -> dict[str, object]:
        if used == 0 or not frame_probs:
            return {
                "tags": [],
                "model": model,
                "device": "none",
                "frames_extracted": extracted,
                "frames_used": 0,
                "taxonomy_version": self.taxonomy.version,
                "ms": elapsed_ms,
            }
        hits = self.taxonomy.aggregate(frame_probs, model=model, title=title)
        out: dict[str, object] = {
            "tags": [h.name for h in hits],
            "model": model,
            "device": device,
            "frames_extracted": extracted,
            "frames_used": used,
            "taxonomy_version": self.taxonomy.version,
            "ms": elapsed_ms,
            "details": [
                {
                    "tag": h.name,
                    "category": h.category,
                    "score": h.score,
                    "peak": h.peak,
                    "hits": h.hits,
                }
                for h in hits
            ],
        }
        if include_raw:
            merged: dict[str, float] = {}
            for fp in frame_probs:
                for k, v in fp.items():
                    if v > merged.get(k, 0.0):
                        merged[k] = v
            top_raw = sorted(merged.items(), key=lambda kv: kv[1], reverse=True)[:25]
            out["raw_top"] = [{"tag": k, "peak": round(v, 4)} for k, v in top_raw]
        return out

    def tag_path(
        self,
        path: str,
        model: str = "joytag",
        max_frames: int = 8,
        include_raw: bool = False,
        title: str = "",
    ) -> dict[str, object]:
        if not path or not path.strip():
            raise ValueError("path is required")
        if model not in SUPPORTED_MODELS:
            raise ValueError(f"unsupported model {model!r}; expected one of {SUPPORTED_MODELS}")

        t0 = time.monotonic()
        media_path = Path(path)
        eff_title = title.strip() or _default_title(media_path)
        frames, extracted = self._extract(media_path, max_frames, workers=4)
        if not frames:
            return self._format_result(
                model=model,
                device="none",
                extracted=extracted,
                used=0,
                frame_probs=[],
                elapsed_ms=int((time.monotonic() - t0) * 1000),
                include_raw=include_raw,
                title=eff_title,
            )

        frame_probs, device = self.models.infer(model, frames)
        return self._format_result(
            model=model,
            device=device,
            extracted=extracted,
            used=len(frames),
            frame_probs=frame_probs,
            elapsed_ms=int((time.monotonic() - t0) * 1000),
            include_raw=include_raw,
            title=eff_title,
        )

    def tag_batch(
        self,
        items: list[dict[str, object]],
        workers: int = DEFAULT_BATCH_WORKERS,
        queue_size: int = DEFAULT_QUEUE_SIZE,
    ) -> dict[str, object]:
        """Tags a batch using a CPU producer pool feeding one GPU consumer queue.

        Multiple CPU worker threads extract video keyframes and preprocess tensors
        concurrently into a bounded queue while the caller thread drains the queue
        serially on the GPU, keeping GPU utilization high without duplicating VRAM.
        """
        if not isinstance(items, list):
            raise ValueError("items must be a list")
        if len(items) > MAX_BATCH_ITEMS:
            raise ValueError(f"batch too large ({len(items)} > {MAX_BATCH_ITEMS})")
        if not items:
            return {"results": [], "ms": 0, "gpu_ms": 0}

        t_batch = time.monotonic()
        n = len(items)
        num_workers = max(1, min(int(workers), 8, n))
        inner_workers = 2 if num_workers >= 2 else 4
        q_cap = max(2, min(int(queue_size), max(2, num_workers * 2)))
        ready_q: queue.Queue[tuple] = queue.Queue(maxsize=q_cap)
        cancel = threading.Event()
        use_preprocessed = hasattr(self.models, "infer_preprocessed")

        def _put_ready(entry: tuple) -> None:
            while not cancel.is_set():
                try:
                    ready_q.put(entry, timeout=0.2)
                    return
                except queue.Full:
                    continue

        def _produce(idx: int, spec: object) -> None:
            t_item = time.monotonic()
            if not isinstance(spec, dict):
                _put_ready((idx, "joytag", False, "", None, 0, 0, 400, "item must be an object", t_item))
                return
            media_path_str = str(spec.get("path", ""))
            model = str(spec.get("model", "joytag")).strip().lower() or "joytag"
            explicit_title = str(spec.get("title", "")).strip()
            try:
                max_frames = max(1, min(int(spec.get("max_frames", 8)), 16))
            except (TypeError, ValueError):
                _put_ready((idx, model, False, explicit_title, None, 0, 0, 400, "invalid max_frames", t_item))
                return
            include_raw = bool(spec.get("include_raw", False))

            if not media_path_str.strip():
                _put_ready((idx, model, include_raw, explicit_title, None, 0, 0, 400, "path is required", t_item))
                return
            if model not in SUPPORTED_MODELS:
                _put_ready(
                    (
                        idx,
                        model,
                        include_raw,
                        explicit_title,
                        None,
                        0,
                        0,
                        400,
                        f"unsupported model {model!r}; expected one of {SUPPORTED_MODELS}",
                        t_item,
                    )
                )
                return

            media_path = Path(media_path_str)
            eff_title = explicit_title or _default_title(media_path)
            try:
                frames, extracted = self._extract(media_path, max_frames, workers=inner_workers)
                used = len(frames)
                payload: object
                if not frames:
                    payload = None
                elif use_preprocessed:
                    payload = preprocess_frames(frames, model_name=model)
                else:
                    payload = frames
                _put_ready((idx, model, include_raw, eff_title, payload, extracted, used, 200, None, t_item))
            except FileNotFoundError as exc:
                _put_ready((idx, model, include_raw, eff_title, None, 0, 0, 404, str(exc), t_item))
            except ValueError as exc:
                _put_ready((idx, model, include_raw, eff_title, None, 0, 0, 400, str(exc), t_item))
            except Exception as exc:
                log.exception("batch frame extraction failed for idx=%d", idx)
                _put_ready((idx, model, include_raw, eff_title, None, 0, 0, 500, str(exc), t_item))

        results: list[dict[str, object] | None] = [None] * n
        gpu_ms = 0
        pool = ThreadPoolExecutor(max_workers=num_workers, thread_name_prefix="tagger-cpu")
        try:
            for idx, spec in enumerate(items):
                pool.submit(_produce, idx, spec)

            for _ in range(n):
                idx, model, include_raw, eff_title, payload, extracted, used, err_status, err_msg, t_item = ready_q.get()
                if err_msg is not None:
                    results[idx] = {"ok": False, "status": err_status, "error": err_msg}
                    continue
                if used == 0 or payload is None:
                    entry = self._format_result(
                        model=model,
                        device="none",
                        extracted=extracted,
                        used=0,
                        frame_probs=[],
                        elapsed_ms=int((time.monotonic() - t_item) * 1000),
                        include_raw=include_raw,
                        title=eff_title,
                    )
                    entry["ok"] = True
                    results[idx] = entry
                    continue
                try:
                    t_gpu = time.monotonic()
                    if use_preprocessed:
                        frame_probs, device = self.models.infer_preprocessed(model, payload)
                    else:
                        frame_probs, device = self.models.infer(model, payload)
                    gpu_ms += int((time.monotonic() - t_gpu) * 1000)
                    entry = self._format_result(
                        model=model,
                        device=device,
                        extracted=extracted,
                        used=used,
                        frame_probs=frame_probs,
                        elapsed_ms=int((time.monotonic() - t_item) * 1000),
                        include_raw=include_raw,
                        title=eff_title,
                    )
                    entry["ok"] = True
                    results[idx] = entry
                except Exception as exc:
                    log.exception("batch inference failed for idx=%d", idx)
                    results[idx] = {"ok": False, "status": 500, "error": str(exc)}
        finally:
            cancel.set()
            while True:
                try:
                    ready_q.get_nowait()
                except queue.Empty:
                    break
            pool.shutdown(wait=True)

        total_ms = int((time.monotonic() - t_batch) * 1000)
        return {
            "results": [r if r is not None else {"ok": False, "status": 500, "error": "missing result"} for r in results],
            "ms": total_ms,
            "gpu_ms": gpu_ms,
        }


def make_handler(service: TaggerService) -> type[BaseHTTPRequestHandler]:
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt: str, *args: object) -> None:
            log.debug(fmt, *args)

        def _send_json(self, status: int, payload: dict[str, object]) -> None:
            raw = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(raw)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(raw)

        def _read_json(self) -> dict[str, object]:
            length = int(self.headers.get("Content-Length", "0") or "0")
            if length <= 0:
                return {}
            if length > 1024 * 1024:
                raise ValueError("request body too large")
            raw = self.rfile.read(length)
            data = json.loads(raw.decode("utf-8"))
            if not isinstance(data, dict):
                raise ValueError("json object expected")
            return data

        def do_GET(self) -> None:  # noqa: N802
            path = self.path.split("?", 1)[0]
            if path == "/health":
                self._send_json(200, service.health())
                return
            if path == "/taxonomy":
                self._send_json(200, service.taxonomy.summary())
                return
            self._send_json(404, {"error": "not found"})

        def do_POST(self) -> None:  # noqa: N802
            path = self.path.split("?", 1)[0]
            if path == "/unload":
                unloaded = service.models.unload()
                self._send_json(200, {"status": "ok", "unloaded": unloaded})
                return
            if path == "/tag-batch":
                try:
                    body = self._read_json()
                    items = body.get("items")
                    if not isinstance(items, list):
                        raise ValueError("items list is required")
                    workers = int(body.get("workers", DEFAULT_BATCH_WORKERS))
                    queue_size = int(body.get("queue_size", DEFAULT_QUEUE_SIZE))
                    result = service.tag_batch(
                        items=items,
                        workers=workers,
                        queue_size=queue_size,
                    )
                    entries = result["results"]
                    ok_count = sum(1 for r in entries if isinstance(r, dict) and r.get("ok"))
                    fail_count = len(entries) - ok_count
                    devices = {
                        str(r.get("device"))
                        for r in entries
                        if isinstance(r, dict) and r.get("ok") and r.get("device") not in (None, "none")
                    }
                    device_str = ",".join(sorted(devices)) if devices else "none"
                    total_ms = int(result["ms"])
                    gpu_ms = int(result["gpu_ms"])
                    avg_ms = total_ms // max(1, len(entries))
                    log.info(
                        "tagged batch count=%d ok=%d failed=%d device=%s ms=%d avg_ms=%d gpu_ms=%d",
                        len(entries),
                        ok_count,
                        fail_count,
                        device_str,
                        total_ms,
                        avg_ms,
                        gpu_ms,
                    )
                    self._send_json(200, result)
                except ValueError as exc:
                    self._send_json(400, {"error": str(exc)})
                except Exception as exc:
                    log.exception("tag-batch failed")
                    self._send_json(500, {"error": str(exc)})
                return
            if path != "/tag":
                self._send_json(404, {"error": "not found"})
                return
            try:
                body = self._read_json()
                media_path = str(body.get("path", ""))
                model = str(body.get("model", "joytag")).strip().lower() or "joytag"
                max_frames = int(body.get("max_frames", 8))
                include_raw = bool(body.get("include_raw", False))
                title = str(body.get("title", ""))
                result = service.tag_path(
                    path=media_path,
                    model=model,
                    max_frames=max_frames,
                    include_raw=include_raw,
                    title=title,
                )
                log.info(
                    "tagged model=%s device=%s frames=%d/%d tags=%d ms=%d",
                    result["model"],
                    result["device"],
                    result["frames_used"],
                    result["frames_extracted"],
                    len(result["tags"]),
                    result["ms"],
                )
                self._send_json(200, result)
            except FileNotFoundError as exc:
                self._send_json(404, {"error": str(exc)})
            except ValueError as exc:
                self._send_json(400, {"error": str(exc)})
            except Exception as exc:
                log.exception("tag failed")
                self._send_json(500, {"error": str(exc)})

    return Handler


class ThreadedHTTPServer(socketserver.ThreadingMixIn, HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


class ThreadedUnixHTTPServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

    # BaseHTTPRequestHandler expects server_name/server_port on self.server.
    server_name = "localhost"
    server_port = 0

    def get_request(self):
        sock, _ = self.socket.accept()
        return sock, ("unix", 0)


def main() -> None:
    parser = argparse.ArgumentParser(description="Lain local visual tagger daemon")
    parser.add_argument("--host", default="127.0.0.1", help="TCP bind host (empty to disable)")
    parser.add_argument("--port", type=int, default=9378, help="TCP bind port")
    parser.add_argument(
        "--unix-socket",
        default="",
        help="Optional Unix socket path (e.g. ~/.local/share/lain/tagger.sock)",
    )
    parser.add_argument(
        "--taxonomy",
        default=str(DEFAULT_TAXONOMY_PATH),
        help="Path to taxonomy.json",
    )
    parser.add_argument(
        "--idle-unload",
        type=float,
        default=120.0,
        help="Seconds of inactivity before freeing GPU VRAM (0 disables)",
    )
    parser.add_argument("--cpu", action="store_true", help="Force CPUExecutionProvider")
    parser.add_argument("--log-level", default="INFO")
    args = parser.parse_args()

    logging.basicConfig(
        level=getattr(logging, args.log_level.upper(), logging.INFO),
        format="%(asctime)s %(levelname)s %(name)s: %(message)s",
    )

    taxonomy = Taxonomy.load(args.taxonomy)
    models = ModelManager(
        prefer_cuda=not args.cpu,
        idle_unload_secs=args.idle_unload,
    )
    service = TaggerService(taxonomy=taxonomy, models=models)
    handler_cls = make_handler(service)

    servers: list[socketserver.BaseServer] = []
    threads: list[threading.Thread] = []

    if args.host:
        tcp = ThreadedHTTPServer((args.host, args.port), handler_cls)
        servers.append(tcp)
        log.info("Listening on http://%s:%d", args.host, args.port)

    unix_path: Path | None = None
    if args.unix_socket:
        unix_path = Path(args.unix_socket).expanduser()
        unix_path.parent.mkdir(parents=True, exist_ok=True)
        if unix_path.exists():
            unix_path.unlink()
        unix_srv = ThreadedUnixHTTPServer(str(unix_path), handler_cls)
        os.chmod(unix_path, 0o666)
        servers.append(unix_srv)
        log.info("Listening on unix://%s", unix_path)

    if not servers:
        raise SystemExit("At least one of --host or --unix-socket must be configured")

    stop_event = threading.Event()

    def _shutdown(signum: int, _frame: object) -> None:
        log.info("Received signal %d; shutting down", signum)
        stop_event.set()
        for srv in servers:
            threading.Thread(target=srv.shutdown, daemon=True).start()

    signal.signal(signal.SIGINT, _shutdown)
    signal.signal(signal.SIGTERM, _shutdown)

    for idx, srv in enumerate(servers):
        t = threading.Thread(target=srv.serve_forever, name=f"tagger-http-{idx}", daemon=True)
        t.start()
        threads.append(t)

    try:
        while not stop_event.is_set():
            stop_event.wait(0.5)
    finally:
        for srv in servers:
            srv.server_close()
        models.close()
        if unix_path and unix_path.exists():
            unix_path.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
