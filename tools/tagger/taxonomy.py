"""Curated standard tag taxonomy and multi-frame consensus aggregation.

JoyTag emits ~5.8k Danbooru-style tags, including near-duplicates (e.g. `pov`,
`pov_crotch`, `pov_hands`, `female_pov`) and low-signal framing details
(`1girl`, `open_mouth`, `shirt`). This module maps multi-frame probabilities
into a clean, canonical vocabulary so libraries stay browsable without
duplicate or one-off noise tags.
"""

from __future__ import annotations

import json
import re
import unicodedata
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping, Sequence


DEFAULT_TAXONOMY_PATH = Path(__file__).with_name("taxonomy.json")

_NON_ALNUM_RE = re.compile(r"[^a-z0-9]+")


def normalize_title(text: str) -> str:
    """Normalizes a title/filename into space-padded lowercase ASCII words."""
    if not text:
        return ""
    decomposed = unicodedata.normalize("NFKD", text)
    ascii_text = "".join(ch for ch in decomposed if not unicodedata.combining(ch)).lower()
    cleaned = _NON_ALNUM_RE.sub(" ", ascii_text).strip()
    return f" {cleaned} " if cleaned else ""


@dataclass(frozen=True)
class TagRule:
    name: str
    category: str
    aliases: frozenset[str]
    suffixes: tuple[str, ...]
    title_keywords: tuple[str, ...]
    threshold: float
    min_frames: int
    min_ratio: float
    strong_peak: float | None
    suppress_on_partner: bool


@dataclass(frozen=True)
class TagHit:
    name: str
    category: str
    score: float
    peak: float
    hits: int
    frames: int


class Taxonomy:
    """Loaded canonical tag specification."""

    def __init__(self, data: Mapping[str, object]) -> None:
        self.version = str(data.get("version", "v1"))
        self.max_tags = int(data.get("max_tags", 10))
        self.model_defaults: dict[str, dict[str, float]] = {
            str(k): {str(mk): float(mv) for mk, mv in v.items()}
            for k, v in dict(data.get("model_defaults", {})).items()
        }
        self.partner_signals = frozenset(
            str(s).strip().lower() for s in list(data.get("partner_signals", []))
        )
        self.mutual_exclusions: tuple[tuple[str, ...], ...] = tuple(
            tuple(str(x) for x in grp)
            for grp in list(data.get("mutual_exclusions", []))
        )
        rules: list[TagRule] = []
        for raw in list(data.get("tags", [])):
            rules.append(
                TagRule(
                    name=str(raw["name"]),
                    category=str(raw.get("category", "general")),
                    aliases=frozenset(
                        str(a).strip().lower() for a in raw.get("aliases", [])
                    ),
                    suffixes=tuple(
                        str(s).strip().lower() for s in raw.get("suffixes", [])
                    ),
                    title_keywords=tuple(
                        kw
                        for kw in (
                            normalize_title(str(k)) for k in raw.get("title_keywords", [])
                        )
                        if kw
                    ),
                    threshold=float(raw.get("threshold", 0.40)),
                    min_frames=int(raw.get("min_frames", 1)),
                    min_ratio=float(raw.get("min_ratio", 0.0)),
                    strong_peak=(
                        float(raw["strong_peak"])
                        if raw.get("strong_peak") is not None
                        else None
                    ),
                    suppress_on_partner=bool(raw.get("suppress_on_partner", False)),
                )
            )
        self.rules: tuple[TagRule, ...] = tuple(rules)
        self._rule_by_name = {r.name: r for r in self.rules}

    @classmethod
    def load(cls, path: Path | str | None = None) -> "Taxonomy":
        p = Path(path) if path else DEFAULT_TAXONOMY_PATH
        with p.open("r", encoding="utf-8") as fh:
            return cls(json.load(fh))

    def tag_names(self) -> list[str]:
        return [r.name for r in self.rules]

    def summary(self) -> dict[str, object]:
        return {
            "version": self.version,
            "max_tags": self.max_tags,
            "count": len(self.rules),
            "tags": [
                {
                    "name": r.name,
                    "category": r.category,
                    "aliases": sorted(r.aliases),
                }
                for r in self.rules
            ],
        }

    def aggregate(
        self,
        frame_probs: Sequence[Mapping[str, float]],
        model: str = "joytag",
        title: str = "",
    ) -> list[TagHit]:
        """Aggregates per-frame raw tag probabilities (plus optional canonical
        title keywords) into canonical TagHits.

        Each frame contributes its highest-scoring alias for each canonical tag.
        A canonical tag passes when either:
          - enough frames exceed its threshold (`min_frames` and `min_ratio`), OR
          - a single frame reaches `strong_peak` (for transient acts like Facial
            or Creampie that only appear near the end of a clip), OR
          - an exact whole-word canonical `title_keyword` appears in `title`.
        """
        n_frames = len(frame_probs)
        if n_frames == 0:
            return []

        norm_title = normalize_title(title)
        defaults = self.model_defaults.get(model, {})
        # Scale rule thresholds relative to the taxonomy baseline (0.40).
        model_shift = float(defaults.get("threshold", 0.40)) - 0.40

        # Check whether any frame shows strong partner/multi-person evidence
        # (used to suppress false `Solo` tags when a camera shows one face
        # during a couple scene).
        partner_detected = False
        partner_thresh = max(0.35, 0.45 + model_shift)
        for fp in frame_probs:
            for sig in self.partner_signals:
                if fp.get(sig, 0.0) >= partner_thresh:
                    partner_detected = True
                    break
            if partner_detected:
                break

        candidates: list[TagHit] = []
        for rule in self.rules:
            if rule.suppress_on_partner and partner_detected:
                continue

            thresh = max(0.20, min(0.85, rule.threshold + model_shift))
            strong = (
                max(0.30, min(0.92, rule.strong_peak + model_shift))
                if rule.strong_peak is not None
                else None
            )

            per_frame: list[float] = []
            for fp in frame_probs:
                best = 0.0
                for alias in rule.aliases:
                    v = fp.get(alias)
                    if v is not None and v > best:
                        best = v
                if rule.suffixes:
                    for tag, v in fp.items():
                        if v > best and tag.endswith(rule.suffixes):
                            best = v
                per_frame.append(best)

            hits = sum(1 for v in per_frame if v >= thresh)
            peak = max(per_frame)
            needed_frames = min(rule.min_frames, n_frames)
            if rule.min_ratio > 0.0:
                needed_frames = max(needed_frames, int((n_frames * rule.min_ratio) + 0.999))
                needed_frames = min(needed_frames, n_frames)

            visual_passed = hits >= needed_frames or (strong is not None and peak >= strong)
            title_matched = bool(
                norm_title
                and rule.title_keywords
                and any(kw in norm_title for kw in rule.title_keywords)
            )
            if not visual_passed and not title_matched:
                continue

            if visual_passed:
                hitting = [v for v in per_frame if v >= thresh]
                mean_hit = sum(hitting) / len(hitting) if hitting else peak
                coverage = hits / n_frames
                score = round(0.50 * peak + 0.35 * mean_hit + 0.15 * coverage, 4)
                if title_matched:
                    score = round(min(1.0, score + 0.08), 4)
            else:
                # Exact canonical keyword from the media title/filename.
                score = 0.72
                peak = round(max(peak, 0.72), 4)
                hits = max(hits, 1)

            candidates.append(
                TagHit(
                    name=rule.name,
                    category=rule.category,
                    score=score,
                    peak=round(peak, 4),
                    hits=hits,
                    frames=n_frames,
                )
            )

        # Resolve mutual exclusions: keep only the strongest tag in each group.
        by_name = {c.name: c for c in candidates}
        dropped: set[str] = set()
        for group in self.mutual_exclusions:
            present = [by_name[n] for n in group if n in by_name]
            if len(present) > 1:
                present.sort(key=lambda h: (h.hits, h.score, h.peak), reverse=True)
                for loser in present[1:]:
                    dropped.add(loser.name)

        kept = [c for c in candidates if c.name not in dropped]
        # Prefer acts/framing/themes slightly over generic body traits when capping,
        # while keeping score ordering dominant.
        category_bonus = {
            "act": 0.05,
            "framing": 0.04,
            "franchise": 0.04,
            "theme": 0.03,
            "outfit": 0.02,
            "setting": 0.01,
            "genre": 0.02,
            "body": 0.0,
            "technical": -0.02,
        }
        kept.sort(
            key=lambda h: (h.score + category_bonus.get(h.category, 0.0), h.hits, h.peak),
            reverse=True,
        )
        return kept[: self.max_tags]
