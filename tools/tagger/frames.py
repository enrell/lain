"""Keyframe extraction and unusable-frame filtering for media files."""

from __future__ import annotations

import io
import subprocess
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Sequence

import numpy as np
from PIL import Image

VIDEO_EXTS = frozenset({
    ".mp4", ".mkv", ".webm", ".mov", ".avi", ".m4v",
    ".wmv", ".flv", ".ts", ".m2ts", ".mpg", ".mpeg", ".ogv",
})
IMAGE_EXTS = frozenset({".jpg", ".jpeg", ".png", ".webp", ".bmp"})
ARCHIVE_EXTS = frozenset({".cbz", ".zip"})

# Positions across the body of a video, avoiding black intro/outro cards.
DEFAULT_FRACTIONS: tuple[float, ...] = (0.10, 0.21, 0.32, 0.44, 0.56, 0.68, 0.79, 0.89)


def analyze_image(img: Image.Image) -> tuple[float, float, float, float]:
    """Returns (luma_std, near_black_share, near_white_share, dominant_share).

    Mirrors Lain's Rust thumbnail frame detector so black fades, white flashes,
    and flat solid title cards are rejected before model inference.
    """
    small = img.convert("RGB").resize((96, 54), Image.Resampling.BILINEAR)
    arr = np.asarray(small, dtype=np.float32)  # (54, 96, 3)
    luma = 0.299 * arr[:, :, 0] + 0.587 * arr[:, :, 1] + 0.114 * arr[:, :, 2]
    luma_std = float(luma.std())
    near_black = float((luma <= 24.0).mean())
    near_white = float((luma >= 232.0).mean())

    # Quantize to 16-level buckets to find the dominant color, then measure share
    # within +-20 RGB tolerance.
    u8 = arr.astype(np.int16)
    q = ((u8[:, :, 0] >> 4) << 8) | ((u8[:, :, 1] >> 4) << 4) | (u8[:, :, 2] >> 4)
    counts = np.bincount(q.ravel(), minlength=4096)
    top_bucket = int(counts.argmax())
    r0 = ((top_bucket >> 8) & 0xF) * 16 + 8
    g0 = ((top_bucket >> 4) & 0xF) * 16 + 8
    b0 = (top_bucket & 0xF) * 16 + 8
    close = (
        (np.abs(u8[:, :, 0] - r0) <= 20)
        & (np.abs(u8[:, :, 1] - g0) <= 20)
        & (np.abs(u8[:, :, 2] - b0) <= 20)
    )
    dominant = float(close.mean())
    return luma_std, near_black, near_white, dominant


def is_unusable_frame(img: Image.Image) -> bool:
    """True when a frame is mostly black, white, flat, or single-color."""
    luma_std, near_black, near_white, dominant = analyze_image(img)
    return (
        luma_std < 10.0
        or near_black >= 0.90
        or near_white >= 0.90
        or dominant >= 0.90
    )


def probe_duration(path: Path, timeout: float = 10.0) -> float:
    """Returns duration in seconds via ffprobe, or 0.0 if unknown."""
    try:
        proc = subprocess.run(
            [
                "ffprobe",
                "-v", "error",
                "-show_entries", "format=duration",
                "-of", "default=noprint_wrappers=1:nokey=1",
                str(path),
            ],
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
        if proc.returncode != 0:
            return 0.0
        val = float(proc.stdout.strip())
        return val if val > 0.0 and np.isfinite(val) else 0.0
    except (OSError, ValueError, subprocess.TimeoutExpired):
        return 0.0


def seek_positions(duration: float, max_frames: int) -> list[float]:
    """Spreads timestamps across a video's body."""
    count = max(1, min(int(max_frames), 16))
    if duration <= 0.0:
        return [0.0]
    if duration < 8.0:
        count = min(count, 4)
    elif duration < 25.0:
        count = min(count, 6)

    if count == len(DEFAULT_FRACTIONS):
        fracs: Sequence[float] = DEFAULT_FRACTIONS
    elif count == 1:
        fracs = (0.35,)
    else:
        lo, hi = 0.08, 0.90
        step = (hi - lo) / (count - 1)
        fracs = [lo + i * step for i in range(count)]

    # Clamp to [0.5, duration - 0.5] when duration allows.
    out: list[float] = []
    for f in fracs:
        t = duration * f
        if duration > 2.0:
            t = max(0.5, min(duration - 0.5, t))
        out.append(round(t, 2))
    return out


def _grab_frame(path: Path, sec: float, timeout: float = 15.0) -> Image.Image | None:
    def _run(skip_nokey: bool) -> bytes | None:
        cmd = [
            "ffmpeg",
            "-hide_banner",
            "-loglevel", "error",
            "-nostdin",
            "-threads", "1",
        ]
        if skip_nokey:
            cmd += ["-skip_frame", "nokey"]
        cmd += [
            "-ss", f"{sec:.2f}",
            "-i", str(path),
            "-frames:v", "1",
            "-an", "-sn", "-dn",
            "-vf", "scale='min(672,iw)':-2",
            "-f", "image2pipe",
            "-vcodec", "mjpeg",
            "-q:v", "4",
            "pipe:1",
        ]
        proc = subprocess.run(cmd, capture_output=True, timeout=timeout, check=False)
        if proc.returncode != 0 or not proc.stdout:
            return None
        return proc.stdout

    try:
        # Prefer keyframe-only decoding (avoids decoding full GOPs of B/P frames
        # on seeks), falling back to full decode if a container yields no frame.
        raw = _run(skip_nokey=True) or _run(skip_nokey=False)
        if not raw:
            return None
        with Image.open(io.BytesIO(raw)) as im:
            im.load()
            return im.copy()
    except (OSError, ValueError, subprocess.TimeoutExpired):
        return None


def extract_video_frames(
    path: Path,
    max_frames: int = 8,
    workers: int = 4,
) -> tuple[list[Image.Image], int]:
    """Extracts usable spread keyframes from a video.

    Returns (usable_frames, total_extracted). If every sampled frame looks dark
    or flat, returns the highest-contrast frame so dark scenes still tag.
    """
    duration = probe_duration(path)
    positions = seek_positions(duration, max_frames)
    nudge = max(1.5, duration * 0.025) if duration > 10.0 else 0.8

    usable: list[Image.Image] = []
    fallback: list[tuple[float, Image.Image]] = []
    extracted = 0

    def _fetch_one(sec: float) -> tuple[Image.Image | None, list[tuple[float, Image.Image]], int]:
        local_fb: list[tuple[float, Image.Image]] = []
        im = _grab_frame(path, sec)
        if im is None:
            return None, local_fb, 0
        count = 1
        if not is_unusable_frame(im):
            return im, local_fb, count

        luma_std, _, _, _ = analyze_image(im)
        local_fb.append((luma_std, im))
        alt = sec + nudge
        if duration <= 0.0 or alt < duration - 0.3:
            im2 = _grab_frame(path, alt)
            if im2 is not None:
                count += 1
                if not is_unusable_frame(im2):
                    return im2, local_fb, count
                luma_std2, _, _, _ = analyze_image(im2)
                local_fb.append((luma_std2, im2))
        return None, local_fb, count

    pool_workers = max(1, min(int(workers), len(positions)))
    if pool_workers <= 1:
        results = [_fetch_one(sec) for sec in positions]
    else:
        with ThreadPoolExecutor(max_workers=pool_workers) as pool:
            results = list(pool.map(_fetch_one, positions))

    for im, fb, count in results:
        extracted += count
        if im is not None:
            usable.append(im)
        fallback.extend(fb)

    if not usable and fallback:
        fallback.sort(key=lambda pair: pair[0], reverse=True)
        usable.append(fallback[0][1])

    return usable, extracted


def extract_archive_frames(path: Path, max_frames: int = 8) -> tuple[list[Image.Image], int]:
    """Samples evenly spaced image pages from a CBZ/ZIP archive."""
    count = max(1, min(int(max_frames), 16))
    usable: list[Image.Image] = []
    extracted = 0
    try:
        with zipfile.ZipFile(path, "r") as zf:
            names = sorted(
                n for n in zf.namelist()
                if not n.endswith("/") and Path(n).suffix.lower() in IMAGE_EXTS
            )
            if not names:
                return [], 0
            if len(names) <= count:
                picks = names
            else:
                idxs = np.linspace(0, len(names) - 1, num=count, dtype=int)
                picks = [names[i] for i in dict.fromkeys(idxs.tolist())]
            for name in picks:
                try:
                    raw = zf.read(name)
                    with Image.open(io.BytesIO(raw)) as im:
                        im.load()
                        copy = im.copy()
                    extracted += 1
                    if not is_unusable_frame(copy):
                        usable.append(copy)
                except (OSError, ValueError, KeyError):
                    continue
    except (OSError, zipfile.BadZipFile):
        return [], 0
    return usable, extracted


def extract_media_frames(
    path: Path,
    max_frames: int = 8,
    workers: int = 4,
) -> tuple[list[Image.Image], int]:
    """Dispatches frame extraction for video, comic archive, image, or folder."""
    if not path.exists():
        raise FileNotFoundError(f"path not found: {path}")

    if path.is_dir():
        imgs = sorted(
            p for p in path.iterdir()
            if p.is_file() and p.suffix.lower() in IMAGE_EXTS
        )
        if not imgs:
            return [], 0
        count = max(1, min(int(max_frames), 16))
        if len(imgs) <= count:
            picks = imgs
        else:
            idxs = np.linspace(0, len(imgs) - 1, num=count, dtype=int)
            picks = [imgs[i] for i in dict.fromkeys(idxs.tolist())]
        usable: list[Image.Image] = []
        extracted = 0
        for p in picks:
            try:
                with Image.open(p) as im:
                    im.load()
                    copy = im.copy()
                extracted += 1
                if not is_unusable_frame(copy):
                    usable.append(copy)
            except (OSError, ValueError):
                continue
        return usable, extracted

    ext = path.suffix.lower()
    if ext in VIDEO_EXTS:
        return extract_video_frames(path, max_frames=max_frames, workers=workers)
    if ext in ARCHIVE_EXTS:
        return extract_archive_frames(path, max_frames=max_frames)
    if ext in IMAGE_EXTS:
        with Image.open(path) as im:
            im.load()
            return [im.copy()], 1
    raise ValueError(f"unsupported media type: {ext or path.name}")
