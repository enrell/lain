"""ONNX Runtime model runner for JoyTag and Haruka-Tagger.

Designed for 4 GB GPUs (e.g. RTX 3050 Ti) that share VRAM with desktop apps:
- Lazy-loads one model at a time:
  - `joytag` (`fancyfeast/joytag`, ~349 MB ONNX, 5.8k tags)
  - `haruka` (`KaraKaraWitch/haruka-tagger`, EVA02-Base-448, ~822 MB ONNX, 98.8k tags)
- Runs adaptive batching on CUDA (batch=4, shrinking automatically to 2 -> 1
  if VRAM is tight, falling back to CPU only if batch=1 still OOMs).
- Idle auto-unload releases 100% of VRAM after inactivity.
"""

from __future__ import annotations

import gc
import json
import logging
import os
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Sequence

import numpy as np
from huggingface_hub import hf_hub_download
from PIL import Image

log = logging.getLogger("lain-tagger.models")

SUPPORTED_MODELS = ("joytag", "haruka")
JOYTAG_REPO = "fancyfeast/joytag"
HARUKA_REPO = "KaraKaraWitch/haruka-tagger"

JOYTAG_MEAN = np.array([0.48145466, 0.4578275, 0.40821073], dtype=np.float32).reshape(3, 1, 1)
JOYTAG_STD = np.array([0.26862954, 0.26130258, 0.27577711], dtype=np.float32).reshape(3, 1, 1)

HARUKA_MEAN = np.array([0.485, 0.456, 0.406], dtype=np.float32).reshape(3, 1, 1)
HARUKA_STD = np.array([0.229, 0.224, 0.225], dtype=np.float32).reshape(3, 1, 1)

# Minimum raw sigmoid probability retained in per-frame dicts.
MIN_KEEP_PROB = 0.15


def _to_rgb_white_bg(img: Image.Image) -> Image.Image:
    if img.mode == "RGB":
        return img
    rgba = img.convert("RGBA")
    bg = Image.new("RGBA", rgba.size, (255, 255, 255, 255))
    bg.alpha_composite(rgba)
    return bg.convert("RGB")


def preprocess_joytag(img: Image.Image, target_size: int = 448) -> np.ndarray:
    """Matches fancyfeast/joytag Space app.py exactly."""
    rgb = _to_rgb_white_bg(img)
    w, h = rgb.size
    max_dim = max(w, h)
    padded = Image.new("RGB", (max_dim, max_dim), (255, 255, 255))
    padded.paste(rgb, ((max_dim - w) // 2, (max_dim - h) // 2))
    if max_dim != target_size:
        padded = padded.resize((target_size, target_size), Image.Resampling.BICUBIC)
    arr = np.asarray(padded, dtype=np.float32).transpose(2, 0, 1) / 255.0
    arr = (arr - JOYTAG_MEAN) / JOYTAG_STD
    return arr[np.newaxis, :, :, :]


def preprocess_haruka(img: Image.Image, target_size: int = 448) -> np.ndarray:
    """Matches KaraKaraWitch/haruka-tagger haruka_infer.py exactly."""
    rgb = _to_rgb_white_bg(img)
    w, h = rgb.size
    if w != target_size or h != target_size:
        scale = min(target_size / w, target_size / h)
        nw, nh = max(1, int(w * scale)), max(1, int(h * scale))
        resized = rgb.resize((nw, nh), Image.Resampling.BICUBIC)
        canvas = Image.new("RGB", (target_size, target_size), (255, 255, 255))
        canvas.paste(resized, ((target_size - nw) // 2, (target_size - nh) // 2))
        rgb = canvas
    arr = np.asarray(rgb, dtype=np.float32).transpose(2, 0, 1) / 255.0
    arr = (arr - HARUKA_MEAN) / HARUKA_STD
    return arr[np.newaxis, :, :, :]


def preprocess_frames(
    frames: Sequence[Image.Image],
    model_name: str = "joytag",
    target_size: int = 448,
) -> np.ndarray:
    """Preprocesses a sequence of PIL images into one contiguous (N, 3, H, W) tensor.

    Intended to run on CPU producer threads outside the GPU lock so the single
    CUDA consumer only executes ONNX inference.
    """
    if not frames:
        return np.empty((0, 3, target_size, target_size), dtype=np.float32)
    fn = preprocess_haruka if model_name == "haruka" else preprocess_joytag
    return np.ascontiguousarray(
        np.concatenate([fn(f, target_size=target_size) for f in frames], axis=0),
        dtype=np.float32,
    )


def _sigmoid(logits: np.ndarray) -> np.ndarray:
    x = np.clip(logits.astype(np.float32), -60.0, 60.0)
    return 1.0 / (1.0 + np.exp(-x))


def _ensure_ort():
    import onnxruntime as ort

    if hasattr(ort, "preload_dlls"):
        try:
            ort.preload_dlls()
        except Exception as exc:
            log.debug("ort.preload_dlls skipped: %s", exc)
    return ort


def _create_session(model_path: Path, prefer_cuda: bool = True):
    ort = _ensure_ort()
    sess_opts = ort.SessionOptions()
    sess_opts.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    sess_opts.enable_mem_pattern = True
    sess_opts.enable_cpu_mem_arena = False
    cpu_threads = max(1, min(4, (os.cpu_count() or 4) // 2))
    sess_opts.intra_op_num_threads = cpu_threads
    sess_opts.inter_op_num_threads = 1

    available = ort.get_available_providers()
    if prefer_cuda and "CUDAExecutionProvider" in available:
        cuda_opts = {
            "device_id": 0,
            "arena_extend_strategy": "kSameAsRequested",
            "cudnn_conv_algo_search": "HEURISTIC",
            "do_copy_in_default_stream": "1",
        }
        try:
            sess = ort.InferenceSession(
                str(model_path),
                sess_options=sess_opts,
                providers=[("CUDAExecutionProvider", cuda_opts), "CPUExecutionProvider"],
            )
            active = sess.get_providers()
            device = "cuda" if "CUDAExecutionProvider" in active else "cpu"
            return sess, device
        except Exception as exc:
            log.warning("CUDA session init failed for %s (%s); falling back to CPU", model_path.name, exc)

    sess = ort.InferenceSession(
        str(model_path),
        sess_options=sess_opts,
        providers=["CPUExecutionProvider"],
    )
    return sess, "cpu"


@dataclass
class _LoadedModel:
    name: str
    device: str
    session: object
    input_name: str
    output_name: str
    tags: list[str]
    loaded_at: float
    batch_size: int = 1


class ModelManager:
    """Lazy JoyTag ONNX inference manager with adaptive batching and idle unload."""

    def __init__(
        self,
        prefer_cuda: bool = True,
        idle_unload_secs: float = 120.0,
    ) -> None:
        self.prefer_cuda = prefer_cuda
        self.idle_unload_secs = float(idle_unload_secs)

        self._lock = threading.RLock()
        self._loaded: _LoadedModel | None = None
        self._last_used = 0.0
        self._stop = threading.Event()
        self._reaper: threading.Thread | None = None
        if self.idle_unload_secs > 0:
            self._reaper = threading.Thread(
                target=self._idle_loop, name="tagger-idle-reaper", daemon=True
            )
            self._reaper.start()

    def status(self) -> dict[str, object]:
        with self._lock:
            return {
                "loaded_model": self._loaded.name if self._loaded else None,
                "device": self._loaded.device if self._loaded else None,
                "batch_size": self._loaded.batch_size if self._loaded else None,
                "models": list(SUPPORTED_MODELS),
                "prefer_cuda": self.prefer_cuda,
            }

    def close(self) -> None:
        self._stop.set()
        self.unload()

    def unload(self) -> bool:
        with self._lock:
            if self._loaded is None:
                return False
            name = self._loaded.name
            self._loaded = None
            gc.collect()
            log.info("Unloaded model %s (VRAM freed)", name)
            return True

    def _idle_loop(self) -> None:
        while not self._stop.wait(15.0):
            with self._lock:
                if (
                    self._loaded is not None
                    and self._last_used > 0
                    and (time.monotonic() - self._last_used) >= self.idle_unload_secs
                ):
                    log.info(
                        "Idle timeout (%.0fs) reached; unloading %s",
                        self.idle_unload_secs,
                        self._loaded.name,
                    )
                    self._loaded = None
                    gc.collect()

    def _download_joytag(self) -> tuple[Path, list[str]]:
        onnx_path = Path(hf_hub_download(repo_id=JOYTAG_REPO, filename="model.onnx"))
        tags_path = Path(hf_hub_download(repo_id=JOYTAG_REPO, filename="top_tags.txt"))
        with tags_path.open("r", encoding="utf-8") as fh:
            tags = [line.strip().lower() for line in fh if line.strip()]
        return onnx_path, tags

    def _download_haruka(self) -> tuple[Path, list[str]]:
        onnx_path = Path(hf_hub_download(repo_id=HARUKA_REPO, filename="haruka-tagger.onnx"))
        meta_path = Path(hf_hub_download(repo_id=HARUKA_REPO, filename="haruka-tagger_metadata.json"))
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
        idx_to_tag = meta["idx_to_tag"]
        total = len(idx_to_tag)
        tags = [str(idx_to_tag[str(i)]).strip().lower() for i in range(total)]
        return onnx_path, tags

    def _ensure_loaded(self, model_name: str = "joytag", force_cpu: bool = False) -> _LoadedModel:
        if model_name not in SUPPORTED_MODELS:
            raise ValueError(f"unknown model {model_name!r}; expected one of {SUPPORTED_MODELS}")

        if (
            self._loaded is not None
            and self._loaded.name == model_name
            and (not force_cpu or self._loaded.device == "cpu")
        ):
            self._last_used = time.monotonic()
            return self._loaded

        if self._loaded is not None:
            self._loaded = None
            gc.collect()

        t0 = time.monotonic()
        prefer_cuda = self.prefer_cuda and not force_cpu
        if model_name == "haruka":
            onnx_path, tags = self._download_haruka()
        else:
            onnx_path, tags = self._download_joytag()
        session, device = _create_session(onnx_path, prefer_cuda=prefer_cuda)
        input_name = session.get_inputs()[0].name
        output_name = session.get_outputs()[0].name
        batch_size = 4 if device == "cuda" else 1
        self._loaded = _LoadedModel(
            name=model_name,
            device=device,
            session=session,
            input_name=input_name,
            output_name=output_name,
            tags=tags,
            loaded_at=time.monotonic(),
            batch_size=batch_size,
        )
        self._last_used = time.monotonic()
        log.info(
            "Loaded model %s (%s) on %s (batch=%d) in %.2fs (%d tags)",
            model_name,
            onnx_path.name,
            device,
            batch_size,
            time.monotonic() - t0,
            len(tags),
        )
        return self._loaded

    def _run_preprocessed(self, loaded: _LoadedModel, batch: np.ndarray) -> list[dict[str, float]]:
        results: list[dict[str, float]] = []
        bs = max(1, loaded.batch_size)
        n = int(batch.shape[0])
        for start in range(0, n, bs):
            chunk = batch[start : start + bs]
            raw_out = loaded.session.run([loaded.output_name], {loaded.input_name: chunk})[0]
            logits_batch = np.asarray(raw_out)
            if logits_batch.ndim == 1:
                logits_batch = logits_batch[np.newaxis, :]
            probs_batch = _sigmoid(logits_batch)
            for row in probs_batch:
                idxs = np.flatnonzero(row >= MIN_KEEP_PROB)
                results.append({loaded.tags[int(i)]: float(row[int(i)]) for i in idxs})
        return results

    def infer_preprocessed(
        self,
        model_name: str,
        batch: np.ndarray,
    ) -> tuple[list[dict[str, float]], str]:
        """Runs adaptive-batch inference on a prebuilt (N, 3, H, W) float32 tensor."""
        if batch.size == 0 or batch.shape[0] == 0:
            return [], "none"
        with self._lock:
            loaded = self._ensure_loaded(model_name)
            while True:
                try:
                    out = self._run_preprocessed(loaded, batch)
                    self._last_used = time.monotonic()
                    return out, loaded.device
                except Exception as exc:
                    if loaded.device == "cuda" and loaded.batch_size > 1:
                        next_bs = max(1, loaded.batch_size // 2)
                        log.warning(
                            "CUDA batch=%d failed for %s (%s); shrinking to batch=%d",
                            loaded.batch_size,
                            model_name,
                            exc,
                            next_bs,
                        )
                        loaded.batch_size = next_bs
                        continue
                    if loaded.device == "cuda":
                        log.warning(
                            "CUDA inference failed for %s (%s); retrying on CPU",
                            model_name,
                            exc,
                        )
                        loaded = self._ensure_loaded(model_name, force_cpu=True)
                        out = self._run_preprocessed(loaded, batch)
                        self._last_used = time.monotonic()
                        return out, loaded.device
                    raise

    def infer(self, model_name: str, frames: Sequence[Image.Image]) -> tuple[list[dict[str, float]], str]:
        """Preprocesses frames on the caller thread, then runs GPU inference."""
        if not frames:
            return [], "none"
        batch = preprocess_frames(frames, model_name=model_name)
        return self.infer_preprocessed(model_name, batch)
