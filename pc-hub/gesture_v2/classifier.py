"""
Ultra-Clean Binary 3D World-Landmark Classifier for Zone-3 Hand Control v2.6.

Removed THUMB_UP completely (no more Fist <-> Thumb-Up confusion!).
Classifies ONLY ultra-separated 3D hand states:
  1. FIST : All 4 fingers curled (<= 108 deg; release hysteresis >= 126 deg) — thumb position IGNORED!
  2. FIVE : All 4 fingers open (>= 138 deg, pinky >= 130 deg) — Air-Cursor & Wake (upright -fy >= 0.55)
  3. ONE  : Index straight (>= 155 deg), others curled (<= 115 deg) — Optional 1-finger Air-Cursor
  4. TRANSITION : Dead-zone (108..138 deg) -> emits nothing!
"""

import math
from dataclasses import dataclass
from typing import Optional, Tuple


def dist2d(a, b) -> float:
    return math.hypot(a.x - b.x, a.y - b.y)


def dist3d(a, b) -> float:
    dx = a.x - b.x
    dy = a.y - b.y
    dz = a.z - b.z
    return math.sqrt(dx * dx + dy * dy + dz * dz)


def angle3d_deg(a, b, c) -> float:
    """Interior angle at vertex b formed by segments b->a and b->c, in degrees [0..180]."""
    ux, uy, uz = a.x - b.x, a.y - b.y, a.z - b.z
    vx, vy, vz = c.x - b.x, c.y - b.y, c.z - b.z
    nu = math.sqrt(ux * ux + uy * uy + uz * uz)
    nv = math.sqrt(vx * vx + vy * vy + vz * vz)
    if nu < 1e-7 or nv < 1e-7:
        return 0.0
    cos_t = (ux * vx + uy * vy + uz * vz) / (nu * nv)
    cos_t = max(-1.0, min(1.0, cos_t))
    return math.degrees(math.acos(cos_t))


def finger_axis_3d(src) -> Tuple[float, float, float]:
    """Normalized 3D axis wrist (0) -> middle MCP (9). MediaPipe: +X right, +Y down, +Z away."""
    fx, fy, fz = src[9].x - src[0].x, src[9].y - src[0].y, src[9].z - src[0].z
    nf = math.sqrt(fx * fx + fy * fy + fz * fz)
    return (0.0, -1.0, 0.0) if nf < 1e-7 else (fx / nf, fy / nf, fz / nf)


@dataclass
class ClassifierThresholds:
    min_hand_scale_2d: float = 0.090
    # Pure Open-vs-Fist PIP angles (degrees) — thumb position completely ignored!
    fist_engage_max: float = 108.0
    fist_release_min: float = 126.0
    one_idx_min: float = 140.0
    one_idx_hold_min: float = 114.0
    one_other_max: float = 115.0
    five_main_min: float = 132.0
    five_pinky_min: float = 118.0
    wake_upright_fy_min: float = 0.42


@dataclass
class HandFeatures:
    valid: bool
    raw_pose: str                      # FIVE | FIST | ONE | TRANSITION | TOO_FAR
    is_upright: bool
    scale_3d: float
    scale_2d: float
    idx_ang: float
    mid_ang: float
    rng_ang: float
    pnk_ang: float
    avg_ang: float
    anchor_2d: Tuple[float, float]
    palm_2d: Tuple[float, float]
    thumb_index_span_3d: float = 0.45  # normalized 3D distance dist(thumb_tip 4, index_tip 8) / scale_3d


class HandFeatureExtractor:
    def __init__(self, thresh: Optional[ClassifierThresholds] = None):
        self.t = thresh or ClassifierThresholds()

    def reset(self):
        return

    def extract(
        self,
        lm_2d,
        wlm_3d=None,
        fist_currently_held: bool = False,
        zoom_currently_held: bool = False,
    ) -> HandFeatures:
        s2d = max(dist2d(lm_2d[0], lm_2d[9]), dist2d(lm_2d[5], lm_2d[17]), 1e-5)
        palm_x = (lm_2d[0].x + lm_2d[5].x + lm_2d[9].x + lm_2d[17].x) * 0.25
        palm_y = (lm_2d[0].y + lm_2d[5].y + lm_2d[9].y + lm_2d[17].y) * 0.25
        anc_x = 0.55 * lm_2d[5].x + 0.45 * palm_x
        anc_y = 0.55 * lm_2d[5].y + 0.45 * palm_y

        src = wlm_3d if (wlm_3d is not None and len(wlm_3d) >= 21) else lm_2d
        s3d = max(dist3d(src[0], src[9]), dist3d(src[5], src[17]), 1e-6)
        span_3d = min(2.0, max(0.0, dist3d(src[4], src[8]) / s3d))

        idx_ang = angle3d_deg(src[5], src[6], src[7])
        mid_ang = angle3d_deg(src[9], src[10], src[11])
        rng_ang = angle3d_deg(src[13], src[14], src[15])
        pnk_ang = angle3d_deg(src[17], src[18], src[19])
        avg_ang = (idx_ang + mid_ang + rng_ang + pnk_ang) * 0.25

        fx, fy, _ = finger_axis_3d(src)
        is_upright = ((-fy) >= self.t.wake_upright_fy_min and (-fy) >= abs(fx) * 0.85)

        if s2d < self.t.min_hand_scale_2d:
            return HandFeatures(
                valid=False, raw_pose="TOO_FAR", is_upright=False,
                scale_3d=s3d, scale_2d=s2d,
                idx_ang=idx_ang, mid_ang=mid_ang, rng_ang=rng_ang, pnk_ang=pnk_ang, avg_ang=avg_ang,
                anchor_2d=(anc_x, anc_y), palm_2d=(palm_x, palm_y),
                thumb_index_span_3d=span_3d,
            )

        t = self.t
        if fist_currently_held:
            is_fist = (avg_ang < t.fist_release_min and idx_ang < t.fist_release_min + 8.0)
        else:
            is_fist = (
                idx_ang <= t.fist_engage_max
                and mid_ang <= t.fist_engage_max
                and rng_ang <= t.fist_engage_max
                and pnk_ang <= t.fist_engage_max + 8.0
            )

        idx_min_one = t.one_idx_hold_min if zoom_currently_held else t.one_idx_min
        if is_fist:
            raw_pose = "FIST"
        elif (idx_ang >= idx_min_one
                and mid_ang <= t.one_other_max
                and rng_ang <= t.one_other_max
                and pnk_ang <= t.one_other_max + 5.0):
            raw_pose = "ONE"
        elif (idx_ang >= t.five_main_min
                and mid_ang >= t.five_main_min
                and rng_ang >= t.five_main_min
                and pnk_ang >= t.five_pinky_min):
            raw_pose = "FIVE"
        else:
            raw_pose = "TRANSITION"

        return HandFeatures(
            valid=True,
            raw_pose=raw_pose,
            is_upright=is_upright,
            scale_3d=s3d,
            scale_2d=s2d,
            idx_ang=idx_ang,
            mid_ang=mid_ang,
            rng_ang=rng_ang,
            pnk_ang=pnk_ang,
            avg_ang=avg_ang,
            anchor_2d=(anc_x, anc_y),
            palm_2d=(palm_x, palm_y),
            thumb_index_span_3d=span_3d,
        )
