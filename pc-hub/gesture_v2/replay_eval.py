#!/usr/bin/env python3
"""
Offline Replay, Confusion Matrix & 3D Histogram Evaluator for Zone-3 Hand Control v2.6 (Binary Open-vs-Fist).

Usage:
  python pc-hub/gesture_v2/replay_eval.py pc-hub/gesture_v2/recordings/zone3_v26_YYYYMMDD_HHMMSS.jsonl

Ground-truth classes:
  FIVE | FIST | ONE | FREE
"""

import json
import sys
from collections import Counter, defaultdict
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent))
from classifier import ClassifierThresholds, HandFeatureExtractor
from state_machine import GestureConfig, Zone3HandStateMachine

CLASSES = ("FIVE", "FIST", "ONE")


def to_pts(arr):
    if not arr:
        return None
    return [SimpleNamespace(x=p[0], y=p[1], z=p[2]) for p in arr]


def print_hist(title: str, vals, lo: float, hi: float, bins: int = 12):
    if not vals:
        return
    sv = sorted(vals)
    n = len(sv)
    p10 = sv[int(0.10 * (n - 1))]
    p50 = sv[int(0.50 * (n - 1))]
    p90 = sv[int(0.90 * (n - 1))]
    counts = [0] * bins
    for v in vals:
        idx = int((v - lo) / max(1e-6, hi - lo) * bins)
        idx = max(0, min(bins - 1, idx))
        counts[idx] += 1
    mx = max(counts) or 1
    bar = "".join(" .:-=+*#%@"[min(9, int(c / mx * 9))] for c in counts)
    print(f"  {title:<20} n={n:4d}  p10={p10:5.2f} p50={p50:5.2f} p90={p90:5.2f}  [{lo:.1f} {bar} {hi:.1f}]")


def evaluate(path: Path):
    extractor = HandFeatureExtractor(ClassifierThresholds())
    sm = Zone3HandStateMachine(GestureConfig(), start_awake=True)

    confusion = defaultdict(Counter)
    feat_avg = defaultdict(list)

    free_duration = 0.0
    free_events = 0
    prev_free_t = None

    with path.open("r", encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            row = json.loads(line)
            t = float(row["t"])
            gt = row.get("gt", "FREE")
            lm2d = to_pts(row.get("lm2d"))
            wlm3d = to_pts(row.get("wlm3d"))

            if lm2d is not None:
                feat = extractor.extract(lm2d, wlm3d, fist_currently_held=sm.is_fist_owned())
            else:
                extractor.reset()
                feat = None
            snap = sm.update(feat, t)

            if gt == "FREE":
                if prev_free_t is not None and 0 < (t - prev_free_t) < 1.0:
                    free_duration += (t - prev_free_t)
                prev_free_t = t
                action_evts = [e for e in snap["events"] if e.get("type") not in ("wake", "sleep")]
                free_events += len(action_evts)
            else:
                prev_free_t = None
                if feat and feat.valid:
                    confusion[gt][snap["pose"]] += 1
                    feat_avg[gt].append(feat.avg_ang)

    print(f"=== ZONE-3 v2.6 REPLAY EVALUATION: {path.name} ===")
    total_ok, total_n = 0, 0
    for gt in CLASSES:
        cnts = confusion[gt]
        n = sum(cnts.values())
        if n == 0:
            continue
        ok = cnts[gt]
        total_ok += ok
        total_n += n
        pct = 100.0 * ok / n
        top = ", ".join(f"{k}:{v}" for k, v in cnts.most_common(4))
        print(f"  GT={gt:<8}  acc={pct:5.1f}% ({ok}/{n})  preds=[{top}]")
    if total_n:
        print(f"  OVERALL LABELED ACCURACY: {100.0 * total_ok / total_n:.1f}% ({total_ok}/{total_n})")

    if free_duration > 1.0:
        per_10m = free_events * (600.0 / free_duration)
        print(f"  FREE MOVEMENT FALSE TRIGGERS: {free_events} in {free_duration:.1f}s -> {per_10m:.2f} / 10 min (target < 1.0)")

    print("\n=== FEATURE DISTRIBUTIONS (avg PIP deg) ===")
    for gt in CLASSES:
        if feat_avg[gt]:
            print_hist(f"{gt} avg_ang", feat_avg[gt], 40.0, 180.0)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print("Usage: python replay_eval.py <session.jsonl>")
        sys.exit(1)
    evaluate(Path(sys.argv[1]))
