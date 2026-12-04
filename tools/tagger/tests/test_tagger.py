"""Unit tests for Lain visual tagger taxonomy, frame filter, and HTTP API."""

from __future__ import annotations

import json
import sys
import threading
import time
import urllib.request
from pathlib import Path

import numpy as np
import pytest
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from frames import is_unusable_frame, seek_positions
from models import SUPPORTED_MODELS, preprocess_frames, preprocess_haruka
from server import MAX_BATCH_ITEMS, TaggerService, ThreadedHTTPServer, make_handler
from taxonomy import Taxonomy


def test_pov_synonyms_collapse_to_one_canonical_tag() -> None:
    tax = Taxonomy.load()
    frames = [
        {"pov": 0.72, "pov_crotch": 0.65, "pov_hands": 0.55},
        {"female_pov": 0.61, "character_pov": 0.52},
        {"pov": 0.50},
    ]
    hits = tax.aggregate(frames, model="joytag")
    names = [h.name for h in hits]
    assert names.count("POV") == 1
    assert len(names) == 1


def test_solo_suppressed_when_partner_present() -> None:
    tax = Taxonomy.load()
    frames = [
        {"solo": 0.90},
        {"solo": 0.85, "fellatio": 0.75, "1boy": 0.60},
        {"solo": 0.80},
    ]
    hits = tax.aggregate(frames, model="joytag")
    names = [h.name for h in hits]
    assert "Blowjob" in names
    assert "Solo" not in names


def test_mutual_exclusion_keeps_stronger_body_trait() -> None:
    tax = Taxonomy.load()
    frames = [
        {"large_breasts": 0.88, "small_breasts": 0.55, "blonde_hair": 0.90, "brown_hair": 0.60},
        {"large_breasts": 0.84, "small_breasts": 0.52, "blonde_hair": 0.88, "brown_hair": 0.58},
        {"large_breasts": 0.80, "small_breasts": 0.50, "blonde_hair": 0.85, "brown_hair": 0.56},
    ]
    hits = tax.aggregate(frames, model="joytag")
    names = [h.name for h in hits]
    assert "Big Breasts" in names
    assert "Small Breasts" not in names
    assert "Blonde" in names
    assert "Brunette" not in names


def test_cosplay_suffix_maps_to_cosplay() -> None:
    tax = Taxonomy.load()
    frames = [
        {"sample_hero_(cosplay)": 0.70},
        {"sample_hero_(cosplay)": 0.68},
    ]
    hits = tax.aggregate(frames, model="joytag")
    assert [h.name for h in hits] == ["Cosplay"]


def test_v4_franchise_suffix_and_censored_exclusion() -> None:
    tax = Taxonomy.load()
    assert tax.version == "v4"
    assert len(tax.rules) >= 190
    assert all("/" not in r.name for r in tax.rules)
    frames = [
        {"d.va_(overwatch)": 0.78, "uncensored": 0.85, "censored": 0.55, "female_ejaculation": 0.60},
        {"d.va_(overwatch)": 0.75, "uncensored": 0.82, "censored": 0.52},
    ]
    hits = tax.aggregate(frames, model="joytag")
    names = [h.name for h in hits]
    assert "Overwatch" in names
    assert "Squirting" in names
    assert "Uncensored" in names
    assert "Censored" not in names


def test_title_keywords_match_canonical_whole_words_without_false_positives() -> None:
    tax = Taxonomy.load()
    # Visual frames emit no matching tags; canonical title keywords fill them in.
    blank_frames = [{"1girl": 0.9}, {"1girl": 0.9}]

    hits = tax.aggregate(
        blank_frames,
        model="joytag",
        title="Hot Gótica & Garota Fantasma - Gothic Lolita [Decensored]",
    )
    names = {h.name for h in hits}
    assert {"Gothic", "Ghost", "Lolita", "Uncensored"} <= names
    assert "Censored" not in names

    # Whole-word boundaries prevent substring false positives ("analysis" != "anal", "self" != "elf").
    clean_hits = tax.aggregate(
        blank_frames,
        model="joytag",
        title="Self Analysis of a Running Canal",
    )
    assert clean_hits == []


def test_haruka_model_preprocessing_and_thresholds() -> None:
    assert "haruka" in SUPPORTED_MODELS
    img = Image.new("RGB", (640, 360), (255, 0, 0))
    arr = preprocess_haruka(img)
    assert arr.shape == (1, 3, 448, 448)
    assert arr.dtype == np.float32
    batch = preprocess_frames([img, img], model_name="haruka")
    assert batch.shape == (2, 3, 448, 448)

    tax = Taxonomy.load()
    # Haruka uses a 0.35 baseline (-0.05 shift from 0.40) and catches 98k tags like time_stop / goth_fashion.
    hits = tax.aggregate(
        [{"time_stop": 0.48, "goth_fashion": 0.42}, {"goth_fashion": 0.40}],
        model="haruka",
    )
    names = {h.name for h in hits}
    assert {"Time Stop", "Gothic"} <= names


def test_noise_tags_are_never_emitted() -> None:
    tax = Taxonomy.load()
    frames = [
        {"1girl": 0.99, "looking_at_viewer": 0.95, "open_mouth": 0.92, "shirt": 0.88, "blush": 0.85},
        {"1girl": 0.98, "looking_at_viewer": 0.91, "smile": 0.90, "simple_background": 0.87},
    ]
    assert tax.aggregate(frames, model="joytag") == []


def test_unusable_frame_detection() -> None:
    black = Image.new("RGB", (160, 90), (8, 8, 8))
    white = Image.new("RGB", (160, 90), (248, 248, 248))
    flat_blue = Image.new("RGB", (160, 90), (40, 80, 180))
    assert is_unusable_frame(black)
    assert is_unusable_frame(white)
    assert is_unusable_frame(flat_blue)

    rng = np.random.default_rng(7)
    textured = Image.fromarray(rng.integers(0, 255, size=(90, 160, 3), dtype=np.uint8), mode="RGB")
    assert not is_unusable_frame(textured)


def test_seek_positions_spreads_across_duration() -> None:
    pos = seek_positions(600.0, 8)
    assert len(pos) == 8
    assert pos[0] > 30.0
    assert pos[-1] < 570.0
    assert pos == sorted(pos)
    assert len(seek_positions(5.0, 8)) == 4


class _StubModels:
    def status(self) -> dict[str, object]:
        return {"loaded_model": "joytag", "device": "cpu", "models": ["joytag"]}

    def unload(self) -> bool:
        return True

    def infer(self, model: str, frames: list[Image.Image]) -> tuple[list[dict[str, float]], str]:
        return (
            [
                {"pov": 0.80, "fellatio": 0.72, "thighhighs": 0.70},
                {"pov_hands": 0.75, "oral": 0.65, "thighhighs": 0.68},
            ],
            "cpu",
        )


def test_http_api_round_trip(tmp_path: Path) -> None:
    media = tmp_path / "Clip.mp4"
    media.write_bytes(b"stub")

    def fake_extract(p: Path, max_frames: int):
        assert p == media
        return [Image.new("RGB", (64, 64), (120, 40, 200))] * 2, 2

    svc = TaggerService(Taxonomy.load(), _StubModels(), extractor=fake_extract)  # type: ignore[arg-type]
    srv = ThreadedHTTPServer(("127.0.0.1", 0), make_handler(svc))
    port = srv.server_address[1]
    t = threading.Thread(target=srv.serve_forever, daemon=True)
    t.start()
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/health") as r:
            health = json.loads(r.read())
        assert health["status"] == "ok"
        assert health["service"] == "lain-tagger"

        req = urllib.request.Request(
            f"http://127.0.0.1:{port}/tag",
            data=json.dumps({"path": str(media), "model": "joytag"}).encode(),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req) as r:
            ans = json.loads(r.read())
        assert set(ans["tags"]) == {"POV", "Blowjob", "Stockings"}
        assert ans["frames_used"] == 2
        assert ans["taxonomy_version"] == "v4"

        batch_req = urllib.request.Request(
            f"http://127.0.0.1:{port}/tag-batch",
            data=json.dumps({"items": [{"path": str(media), "model": "joytag"}], "workers": 2}).encode(),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(batch_req) as r:
            batch_ans = json.loads(r.read())
        assert len(batch_ans["results"]) == 1
        assert batch_ans["results"][0]["ok"] is True
        assert set(batch_ans["results"][0]["tags"]) == {"POV", "Blowjob", "Stockings"}
    finally:
        srv.shutdown()
        srv.server_close()


class _SerialTrackingModels:
    """Tracks GPU concurrency to ensure batch inference stays strictly serial."""

    def __init__(self) -> None:
        self._in_gpu = 0
        self.max_concurrent_gpu = 0
        self._lock = threading.Lock()
        self.calls = 0

    def status(self) -> dict[str, object]:
        return {"loaded_model": "joytag", "device": "cuda", "models": ["joytag"]}

    def unload(self) -> bool:
        return True

    def infer_preprocessed(self, model: str, batch: np.ndarray) -> tuple[list[dict[str, float]], str]:
        with self._lock:
            self._in_gpu += 1
            self.max_concurrent_gpu = max(self.max_concurrent_gpu, self._in_gpu)
            self.calls += 1
        try:
            assert batch.ndim == 4 and batch.shape[1:] == (3, 448, 448)
            time.sleep(0.015)
            # Encode distinct red channel level to distinguish each media clip.
            red_mean = float(batch[0, 0].mean())
            if red_mean > 0.5:
                return [{"pov": 0.85}, {"pov": 0.80}], "cuda"
            return [{"solo": 0.85, "lingerie": 0.82}, {"solo": 0.82, "lingerie": 0.80}], "cuda"
        finally:
            with self._lock:
                self._in_gpu -= 1


def test_tag_batch_parallel_cpu_serial_gpu_preserves_order_and_isolates_errors(tmp_path: Path) -> None:
    slow_clip = tmp_path / "slow.mp4"
    fast_clip = tmp_path / "fast.mp4"
    missing_clip = tmp_path / "missing.mp4"
    slow_clip.write_bytes(b"a")
    fast_clip.write_bytes(b"b")

    active_extractors = 0
    max_concurrent_extractors = 0
    ext_lock = threading.Lock()

    def fake_extract(p: Path, max_frames: int, workers: int = 2):
        nonlocal active_extractors, max_concurrent_extractors
        if not p.exists():
            raise FileNotFoundError(f"path not found: {p}")
        with ext_lock:
            active_extractors += 1
            max_concurrent_extractors = max(max_concurrent_extractors, active_extractors)
        try:
            if p == slow_clip:
                time.sleep(0.06)
                # Bright red -> red_mean > 0.5 -> POV
                return [Image.new("RGB", (64, 64), (250, 20, 20))] * 2, 2
            time.sleep(0.02)
            # Dark red -> red_mean <= 0.5 -> Solo + Lingerie
            return [Image.new("RGB", (64, 64), (10, 200, 200))] * 2, 2
        finally:
            with ext_lock:
                active_extractors -= 1

    models = _SerialTrackingModels()
    svc = TaggerService(Taxonomy.load(), models, extractor=fake_extract)  # type: ignore[arg-type]

    out = svc.tag_batch(
        items=[
            {"path": str(slow_clip), "model": "joytag"},
            {"path": str(missing_clip), "model": "joytag"},
            {"path": str(fast_clip), "model": "joytag"},
            {"path": str(slow_clip), "model": "bogus"},
        ],
        workers=4,
    )
    res = out["results"]
    assert len(res) == 4
    # Producers extracted concurrently while GPU stayed strictly serial.
    assert max_concurrent_extractors >= 2
    assert models.max_concurrent_gpu == 1
    assert models.calls == 2
    # Input order preserved even though fast_clip finished extraction first.
    assert res[0]["ok"] is True
    assert res[0]["tags"] == ["POV"]
    assert res[1]["ok"] is False and res[1]["status"] == 404
    assert res[2]["ok"] is True
    assert set(res[2]["tags"]) == {"Solo", "Lingerie"}
    assert res[3]["ok"] is False and res[3]["status"] == 400


def test_tag_batch_validation() -> None:
    svc = TaggerService(Taxonomy.load(), _StubModels())  # type: ignore[arg-type]
    assert svc.tag_batch([]) == {"results": [], "ms": 0, "gpu_ms": 0}
    with pytest.raises(ValueError, match="batch too large"):
        svc.tag_batch([{"path": "/tmp/a.mp4"}] * (MAX_BATCH_ITEMS + 1))
