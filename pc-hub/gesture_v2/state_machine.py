"""
Zone-3-Only "Nắm = Chạm, Bung = Nhả" State Machine with Continuous Drag & Edge Prediction (v2.6).

4 targeted upgrades over v2.5:
  1. Snappy Open-Hand Gate: reduced from 150 ms -> 60 ms (~2 frames) so grabbing feels instant,
     while STILL ignoring a closed fist entering straight from outside the camera!
  2. Removed THUMB_UP completely -> pure Open (🖐/☝️) vs Fist (✊) separation (ZERO thumb-vs-fist confusion!).
  3. Continuous Vertical Drag while holding FIST (TikTok / YT Shorts / Media):
       - Crossing >= 0.55 S vertically fires 1 video/track AND moves the anchor point so keeping your fist
         closed and dragging further up or down continues stepping video-by-video (with 0.25s step debounce)!
  4. Small-FOV Camera Edge-Hold & Out-of-Box Direction Prediction:
       - Edge-Hold Auto-Continue: if you keep holding ✊ past the top/bottom ROI border in your drag direction,
         it automatically keeps stepping (TikTok/Shorts/Media every 0.70 s) or smoothly auto-scrolling (YT/Google)
         until you open your hand or move back inside!
       - Out-of-Box Predictive Coast: if your fist exits the camera frame completely (tracking lost >= 100 ms)
         while moving toward any edge (top/bottom/left/right), it predicts 1 final step in that exact direction
         (1 more video / 1 web scroll chunk / 1 tab switch) and cleanly stops so it never runs away!
"""

import math
from collections import Counter, deque
from dataclasses import dataclass
from typing import Any, Deque, Dict, List, Optional, Tuple

from classifier import HandFeatures
from filters import OneEuroFilter2D

TABS = ["youtube", "tiktok", "google", "media"]
TAB_LABELS = {
    "youtube": "YouTube",
    "tiktok": "TikTok",
    "google": "Google",
    "media": "Media",
}


@dataclass
class GestureConfig:
    roi_margin_x: float = 0.10          # wider ROI inside small laptop webcam, leaves 10% edge border!
    roi_margin_y: float = 0.10
    # Wake / True 15s Inactivity Auto-Sleep
    wake_hold_sec: float = 0.40
    sleep_timeout_sec: float = 15.0
    activity_cursor_eps: float = 0.025
    # Snappy Open-Hand Gate (reduced from 150 ms -> 60 ms!)
    blur_freeze_speed_s: float = 2.6
    cursor_lookback_sec: float = 0.10
    open_gate_min_sec: float = 0.06     # 60 ms (~2 frames) open hand before Fist engages
    open_bridge_max_sec: float = 0.30
    # Distance-separated Tap vs Drag
    tap_max_sec: float = 0.35
    tap_max_disp_s: float = 0.30
    drag_deadzone_s: float = 0.32       # slightly snappier deadzone for small webcam FOV
    drag_vert_step_s: float = 0.55      # each 0.55 S vertical drag = 1 video (repeatable while holding FIST!)
    drag_horiz_tab_s: float = 0.62      # horizontal drag >= 0.62 S = 1 tab switch
    step_debounce_sec: float = 0.25     # prevents 1 sudden jerk from jumping 2 videos in 1 frame
    invert_vertical: bool = False       # False: drag UP = Next; True: drag DOWN = Next
    grab_reengage_cd: float = 0.05
    # Edge-Hold Auto-Continue & Out-of-Box Predictive Coast + Resumable Ratchet (for small phone camera FOV!)
    edge_border_y: float = 0.16         # top <= 0.16 or bottom >= 0.84 triggers edge auto-continue
    edge_repeat_sec: float = 0.70       # step interval while holding fist past top/bottom ROI edge
    edge_scroll_px: int = 18            # smooth auto-scroll pixels/frame when holding fist past edge
    oob_grace_sec: float = 0.14         # wait 140 ms before treating tracking loss as out-of-box exit
    oob_predict_disp_s: float = 0.24    # min displacement toward edge to trigger 1 predicted coast step
    oob_predict_vel_s: float = 0.85     # OR min velocity toward edge (S/s)
    ratchet_resume_sec: float = 2.50    # if closed fist exits frame & returns within 2.5s -> resume same ratchet dir!
    hold_drift_s: float = 0.55          # natural mid-air hand micro-drift allowance during 0.40s wake hold
    wake_speed_max_s: float = 2.1       # allow slight settling motion while holding 5 fingers up
    wake_miss_grace_sec: float = 0.35   # survive 1 backlit/noisy frame without wiping 70% -> 0%!
    # Hybrid TikTok Caliper Zoom:
    #   1) Short close -> open (< 0.65 s): Instant Toggle 1.00x <-> 1.06x Clean Mode (0 ms delay; resets any zoom -> 1.00x)
    #   2) Hold closed (<= 0.36 S) for 0.65 s: Unlock Continuous Free-Zoom (1.00x <-> 2.00x by finger span)
    #      with 3 shields: EMA+deadzone anti-jitter, Pan-locked 4-way drag, and 150 ms exit lookback!
    zoom_hold_sec: float = 0.14              # ~2 frames steady caliper pose (ONE) to enter Zoom/Pan
    zoom_close_arm: float = 0.36             # close thumb+index <= 0.36 S -> arm toggle & start Free-Zoom hold
    zoom_close_hold_max: float = 0.42        # hysteresis ceiling while holding closed toward 0.65 s
    zoom_open_fire: float = 0.58             # open thumb+index >= 0.58 S while armed -> instant 1.00x <-> 1.06x toggle
    zoom_clean_scale: float = 1.06           # > 1.05f activates Clean Mode + Pan on Android APK (no rebuild needed!)
    zoom_free_hold_sec: float = 0.65         # steady closed pinch duration to unlock Continuous Free-Zoom
    zoom_step_cd_sec: float = 0.35           # debounce between short toggles
    zoom_step_max_speed_s: float = 1.25      # lock short toggle while panning hand quickly
    zoom_free_span_min: float = 0.30         # Free-Zoom span <= 0.30 S -> 1.00x
    zoom_free_span_max: float = 0.86         # Free-Zoom span >= 0.86 S -> 2.00x
    zoom_free_ema_alpha: float = 0.32        # low-pass filter on finger span (kills 320x240 micro-jitter)
    zoom_free_deadzone: float = 0.04         # min scale delta before live update (steady hand = zero shake)
    zoom_free_pan_lock_speed_s: float = 0.90 # lock zoom level while panning hand (> 0.90 S/s)
    zoom_free_pan_settle_sec: float = 0.18   # brief settle window after fast pan before resuming live zoom
    zoom_free_exit_lookback_sec: float = 0.15 # commit scale from 150 ms before exit (zero slip on FIVE/release)
    zoom_pan_disarm_dist: float = 0.055      # deliberate pan (>= 5.5% frame) disarms closed-finger toggle/hold
    zoom_pan_deadzone: float = 0.008         # min normalized palm move to pan zoomed video
    zoom_pan_gain: float = 1.65              # responsive 4-way pan inside small phone FOV up to 2.0x
    zoom_trans_grace_sec: float = 0.16       # survive 1 noisy TRANSITION frame while pinching tightly


class Zone3HandStateMachine:
    def __init__(
        self,
        config: Optional[GestureConfig] = None,
        start_awake: bool = False,
        production_mode: bool = False,
        phone_mode: bool = False,
    ):
        self.cfg = config or GestureConfig()
        self.production_mode: bool = production_mode
        self.phone_mode: bool = phone_mode
        self.cursor_filter = OneEuroFilter2D(min_cutoff=1.45 if phone_mode else 1.35, beta=0.06, d_cutoff=1.0)

        # Wake / True Inactivity Auto-Sleep
        self.awake: bool = start_awake
        self.last_activity_ts: float = 0.0
        self.last_activity_cursor: Tuple[float, float] = (0.5, 0.5)

        # Zone 3 Mock / Synced State
        self.tab_idx: int = 1                  # TikTok default
        self.playing: bool = True
        self.muted: bool = False
        self.tiktok_idx: int = 1
        self.yt_mode: str = "home"             # "home" | "video" | "shorts"
        self.yt_video_title: str = ""
        self.yt_shorts_idx: int = 1
        self.yt_scroll_y: int = 0
        self.google_page: str = "search"       # "search" | "article"
        self.google_title: str = ""
        self.google_scroll_y: int = 0
        self.media_idx: int = 1

        # Arbitrator (adaptive 2-of-3 vote for 7-15 FPS phone camera; 3-of-5 for 30 FPS PC webcam)
        self.owner: str = "IDLE"               # IDLE | FIST
        self.vote_buf: Deque[str] = deque(maxlen=3 if phone_mode else 5)
        self.vote_needed: int = 2 if phone_mode else 3
        self.voted_pose: str = "NONE"
        self.last_hand_ts: float = 0.0

        # Snappy 60 ms Open-Hand Gate
        self.open_since_ts: float = 0.0
        self.open_qualified_ts: float = 0.0

        # Cursor & Palm kinematics (signed vx_s, vy_s for Out-of-Box direction prediction!)
        self.cursor_xy: Tuple[float, float] = (0.5, 0.5)
        self.cursor_hist: Deque[Tuple[float, float, float]] = deque(maxlen=20)
        self.prev_palm_2d: Optional[Tuple[float, float]] = None
        self.prev_t: float = 0.0
        self.palm_speed_s: float = 0.0
        self.palm_vx_s: float = 0.0
        self.palm_vy_s: float = 0.0

        # Fist Touch / Continuous Drag / Edge-Hold / Out-of-Box Coast state
        self.fist_start_ts: float = 0.0
        self.fist_start_palm: Tuple[float, float] = (0.5, 0.5)
        self.fist_last_palm: Tuple[float, float] = (0.5, 0.5)
        self.fist_anchor_y: float = 0.5        # moves after each vertical video step for continuous drag!
        self.fist_start_cursor: Tuple[float, float] = (0.5, 0.5)
        self.fist_start_scale: float = 0.15
        self.fist_max_disp_s: float = 0.0
        self.fist_locked_axis: str = ""        # "" | "H" | "V"
        self.fist_horiz_fired: bool = False
        self.fist_last_step_ts: float = 0.0
        self.fist_last_vert_dir: int = 0       # -1 = UP, +1 = DOWN (for web scroll edge-hold)
        self.fist_ratchet_dir: int = 0         # Locked 1-direction ratchet (-1 UP only, +1 DOWN only) for video players!
        self.fist_prev_palm_y: float = 0.5
        self.fist_cooldown_until: float = 0.0
        self.fist_missing_since: float = 0.0
        self.edge_zone_dir: int = 0            # -1 = top edge active, +1 = bottom edge active, 0 = inside
        self.edge_next_ts: float = 0.0
        # Resumable Ratchet Session across camera out-of-box exit & re-entry while still holding FIST!
        self.ratchet_resume_dir: int = 0       # -1 = UP only, +1 = DOWN only, 0 = none
        self.ratchet_resume_until: float = 0.0
        self.ratchet_resume_scale: float = 0.15

        # Wake Hold (FIVE upright 0.40 s with 1-frame flicker grace)
        self.wake_start_ts: float = 0.0
        self.wake_last_ok_ts: float = 0.0
        self.wake_anchor_palm: Optional[Tuple[float, float]] = None

        # Hybrid TikTok Zoom: 1-Beat Toggle (1.00x <-> 1.06x Clean Mode) + 0.65s Pinch-Hold Free-Zoom (1.00..2.00x)
        self.zoom_scale: float = 1.00
        self.zoom_entry_since: float = 0.0
        self.zoom_armed: bool = False
        self.zoom_pinch_since: float = 0.0
        self.zoom_arm_palm: Optional[Tuple[float, float]] = None
        self.zoom_pan_disarmed: bool = False
        self.zoom_trans_since: float = 0.0
        self.zoom_last_step_ts: float = 0.0
        self.zoom_prev_palm: Optional[Tuple[float, float]] = None
        # Free-Zoom continuous state + 3 anti-jitter/anti-slip shields
        self.zoom_free_mode: bool = False
        self.zoom_free_span_ema: float = 0.30
        self.zoom_free_entry_span: float = 0.30
        self.zoom_free_moved: bool = False
        self.zoom_free_last_sent: float = 1.00
        self.zoom_free_pan_lock_until: float = 0.0
        self.zoom_scale_hist: Deque[Tuple[float, float]] = deque(maxlen=24)

    def is_fist_owned(self) -> bool:
        return self.owner == "FIST"

    def is_zoom_owned(self) -> bool:
        return self.owner == "ZOOM"

    def _get_zoom_exit_lookback(self, ref_t: float) -> float:
        if not self.zoom_scale_hist:
            return self.zoom_scale
        target_t = ref_t - self.cfg.zoom_free_exit_lookback_sec
        best = self.zoom_scale_hist[0][1]
        for ts, sc in self.zoom_scale_hist:
            if ts <= target_t:
                best = sc
            else:
                break
        return best

    def _clear_zoom_session(self):
        self.zoom_entry_since = 0.0
        self.zoom_armed = False
        self.zoom_pinch_since = 0.0
        self.zoom_arm_palm = None
        self.zoom_pan_disarmed = False
        self.zoom_trans_since = 0.0
        self.zoom_prev_palm = None
        self.zoom_free_mode = False
        self.zoom_free_moved = False
        self.zoom_free_pan_lock_until = 0.0
        self.zoom_scale_hist.clear()

    def _finish_zoom_lock(self, now: float, events: List[Dict[str, Any]]):
        if self.zoom_free_mode:
            ref_t = self.zoom_trans_since if self.zoom_trans_since > 0.0 else now
            locked = round(max(1.00, min(2.00, self._get_zoom_exit_lookback(ref_t))), 2)
            self.zoom_scale = locked
            self.zoom_free_last_sent = locked
            lbl = "🔍 Về mặc định 1.00×" if locked <= 1.02 else f"🔒 Khóa Zoom {locked:.2f}×"
            events.append({
                "type": "tiktok_zoom",
                "scale": locked,
                "final": True,
                "label": lbl,
            })
        self.owner = "IDLE"
        self._clear_zoom_session()
        self.open_qualified_ts = 0.0
        self.fist_cooldown_until = now + 0.18

    def set_awake(self, awake: bool, now: float):
        self.awake = awake
        self.last_activity_ts = now if awake else 0.0
        self.last_activity_cursor = self.cursor_xy
        self._clear_fist_state()
        self._clear_ratchet_resume()
        self.wake_anchor_palm = None
        self.wake_last_ok_ts = 0.0
        self._clear_zoom_session()

    def _clear_ratchet_resume(self):
        self.ratchet_resume_dir = 0
        self.ratchet_resume_until = 0.0

    def _clear_fist_state(self):
        self.owner = "IDLE"
        self.fist_locked_axis = ""
        self.fist_horiz_fired = False
        self.fist_last_vert_dir = 0
        self.fist_ratchet_dir = 0
        self.fist_missing_since = 0.0
        self.edge_zone_dir = 0
        self.edge_next_ts = 0.0

    def sync_context(self, tab: str, yt_shorts: bool = False):
        """Sync real Android Zone-3 tab & YouTube Shorts URL state into the state machine."""
        if tab in TABS:
            self.tab_idx = TABS.index(tab)
        if tab == "youtube":
            self.yt_mode = "shorts" if yt_shorts else "home"

    def _touch_activity(self, now: float):
        if self.awake:
            self.last_activity_ts = now
            self.last_activity_cursor = self.cursor_xy

    def _map_roi(self, pt: Tuple[float, float]) -> Tuple[float, float]:
        mx, my = self.cfg.roi_margin_x, self.cfg.roi_margin_y
        nx = (pt[0] - mx) / max(0.1, 1.0 - 2.0 * mx)
        ny = (pt[1] - my) / max(0.1, 1.0 - 2.0 * my)
        return max(0.0, min(1.0, nx)), max(0.0, min(1.0, ny))

    def _get_lookback_cursor(self, now: float) -> Tuple[float, float]:
        target_t = now - self.cfg.cursor_lookback_sec
        best = self.cursor_xy
        for t, cx, cy in self.cursor_hist:
            if t <= target_t:
                best = (cx, cy)
            else:
                break
        return best

    def _reset_tracking(self):
        self.cursor_filter.reset()
        self._clear_fist_state()
        self.vote_buf.clear()
        self.voted_pose = "NONE"
        self.prev_palm_2d = None
        self.palm_speed_s = 0.0
        self.palm_vx_s = 0.0
        self.palm_vy_s = 0.0
        self.cursor_hist.clear()
        self.open_since_ts = 0.0
        self.open_qualified_ts = 0.0
        self.wake_anchor_palm = None
        self.wake_last_ok_ts = 0.0
        self._clear_zoom_session()

    def _can_web_scroll(self, tab: str) -> bool:
        return tab == "google" or (tab == "youtube" and self.yt_mode != "shorts")

    def _can_vertical_step(self, tab: str) -> bool:
        return tab in ("tiktok", "media") or (tab == "youtube" and self.yt_mode == "shorts")

    def _is_clean_video_tab(self, tab: str) -> bool:
        return tab == "tiktok" or (tab == "youtube" and self.yt_mode == "shorts")

    def _emit_vertical_step(self, tab: str, phys_dir: int, via: str, events: List[Dict[str, Any]]):
        """phys_dir: -1 = hand moved UP, +1 = hand moved DOWN."""
        go_next = (phys_dir > 0) if self.cfg.invert_vertical else (phys_dir < 0)
        if tab == "tiktok":
            if go_next:
                self.tiktok_idx += 1
                events.append({"type": "tiktok_next", "video": self.tiktok_idx,
                               "label": f"{via} • TikTok #{self.tiktok_idx} ▼"})
            else:
                self.tiktok_idx = max(1, self.tiktok_idx - 1)
                events.append({"type": "tiktok_prev", "video": self.tiktok_idx,
                               "label": f"{via} • TikTok #{self.tiktok_idx} ▲"})
        elif tab == "youtube" and self.yt_mode == "shorts":
            if go_next:
                self.yt_shorts_idx += 1
                events.append({"type": "shorts_next", "video": self.yt_shorts_idx,
                               "label": f"{via} • YT Shorts #{self.yt_shorts_idx} ▼"})
            else:
                self.yt_shorts_idx = max(1, self.yt_shorts_idx - 1)
                events.append({"type": "shorts_prev", "video": self.yt_shorts_idx,
                               "label": f"{via} • YT Shorts #{self.yt_shorts_idx} ▲"})
        elif tab == "media":
            if go_next:
                self.media_idx += 1
                events.append({"type": "media_next", "track": self.media_idx,
                               "label": f"{via} • Bài #{self.media_idx} ⏭"})
            else:
                self.media_idx = max(1, self.media_idx - 1)
                events.append({"type": "media_prev", "track": self.media_idx,
                               "label": f"{via} • Bài #{self.media_idx} ⏮"})

    def _emit_web_scroll(self, tab: str, px_scroll: int, via: str, events: List[Dict[str, Any]]):
        if px_scroll == 0:
            return
        if tab == "youtube":
            self.yt_scroll_y = max(0, min(2500, self.yt_scroll_y + px_scroll))
            cur_sy = self.yt_scroll_y
        else:
            self.google_scroll_y = max(0, min(2500, self.google_scroll_y + px_scroll))
            cur_sy = self.google_scroll_y
        events.append({
            "type": "web_scroll",
            "tab": tab,
            "dy": px_scroll,
            "scroll_y": cur_sy,
            "label": f"{via} xuống" if px_scroll > 0 else f"{via} lên",
        })

    def _predict_out_of_box(self, active_tab: str, now: float, events: List[Dict[str, Any]]):
        """
        Called when tracking is lost (>= oob_grace_sec) while actively holding FIST:
        1. If locked in vertical ratchet on TikTok/Shorts/Media, saves a 2.5s Resumable Ratchet Session
           so bringing the STILL-CLOSED fist back into frame resumes the SAME locked drag direction!
        2. Predicts 1 final step ONLY if hand genuinely moved toward the matching edge (>= oob_predict_disp_s).
        """
        lx, ly = self.fist_last_palm
        dx_s = (lx - self.fist_start_palm[0]) / max(0.05, self.fist_start_scale)
        dy_s = (ly - self.fist_anchor_y) / max(0.05, self.fist_start_scale)
        tot_dy_s = (ly - self.fist_start_palm[1]) / max(0.05, self.fist_start_scale)
        vx, vy = self.palm_vx_s, self.palm_vy_s
        d_min = self.cfg.oob_predict_disp_s
        v_min = self.cfg.oob_predict_vel_s

        # Preserve resumable ratchet direction when exiting frame during video-player vertical drag!
        if self.fist_locked_axis == "V" and self._can_vertical_step(active_tab) and self.fist_ratchet_dir != 0:
            self.ratchet_resume_dir = self.fist_ratchet_dir
            self.ratchet_resume_until = now + self.cfg.ratchet_resume_sec
            self.ratchet_resume_scale = self.fist_start_scale

        exited_top = (ly <= 0.28) and (dy_s <= -d_min or (vy <= -v_min and dy_s <= -0.10))
        exited_bot = (ly >= 0.72) and (dy_s >= d_min or (vy >= v_min and dy_s >= 0.10))
        exited_left = (lx <= 0.24) and (dx_s <= -d_min or (vx <= -v_min and dx_s <= -0.10))
        exited_right = (lx >= 0.76) and (dx_s >= d_min or (vx >= v_min and dx_s >= 0.10))

        # 1. Vertical Out-of-Box Exit -> predict 1 more video step (strictly matching ratchet_dir!) or web scroll chunk!
        if (exited_top or exited_bot) and self.fist_locked_axis in ("", "V"):
            if self.fist_locked_axis == "V" or abs(tot_dy_s) >= abs(dx_s) * 0.85 or abs(vy) >= abs(vx):
                phys_dir = -1 if exited_top else +1
                if self._can_vertical_step(active_tab):
                    if self.fist_ratchet_dir != 0 and phys_dir != self.fist_ratchet_dir:
                        return
                    if (now - self.fist_last_step_ts) >= self.cfg.step_debounce_sec:
                        self._touch_activity(now)
                        via = "✊ Đoán ra mép trên" if phys_dir < 0 else "✊ Đoán ra mép dưới"
                        self._emit_vertical_step(active_tab, phys_dir, via, events)
                elif self._can_web_scroll(active_tab):
                    self._touch_activity(now)
                    px = 280 if phys_dir < 0 else -280
                    if self.cfg.invert_vertical:
                        px = -px
                    self._emit_web_scroll(active_tab, px, "✊ Đoán ra mép • Cuộn", events)
                return

        # 2. Horizontal Out-of-Box Exit -> predict 1 tab switch if not yet switched!
        if (exited_left or exited_right) and self.fist_locked_axis in ("", "H") and not self.fist_horiz_fired:
            self._touch_activity(now)
            if exited_left:
                self.tab_idx = (self.tab_idx + 1) % len(TABS)
                nt = TABS[self.tab_idx]
                events.append({"type": "tab_switch", "dir": "next", "tab": nt,
                               "label": f"✊ Đoán ra mép trái ➔ {TAB_LABELS[nt]}"})
            else:
                self.tab_idx = (self.tab_idx - 1) % len(TABS)
                nt = TABS[self.tab_idx]
                events.append({"type": "tab_switch", "dir": "prev", "tab": nt,
                               "label": f"✊ Đoán ra mép phải ➔ {TAB_LABELS[nt]}"})

    def update(self, feat: Optional[HandFeatures], now: float) -> Dict[str, Any]:
        events: List[Dict[str, Any]] = []
        active_tab = TABS[self.tab_idx]

        # Handle missing / out-of-frame hand
        if feat is None or not feat.valid:
            if self.awake and self.owner == "ZOOM":
                self._finish_zoom_lock(now, events)
            # Out-of-Box Direction Prediction if hand exits camera while holding FIST!
            if self.awake and self.owner == "FIST":
                if self.fist_missing_since <= 0.0:
                    self.fist_missing_since = now
                if (now - self.fist_missing_since) >= self.cfg.oob_grace_sec:
                    self._predict_out_of_box(active_tab, now, events)
                    self._clear_fist_state()
                    self.fist_cooldown_until = now + 0.15
                else:
                    return self._snapshot(False, None, 0, "OOB_WAIT", events, now)

            miss_reset_s = 0.50 if self.phone_mode else 0.35
            if now - self.last_hand_ts > miss_reset_s:
                self._reset_tracking()
            if self.awake and self.last_activity_ts > 0.0:
                if (now - self.last_activity_ts) >= self.cfg.sleep_timeout_sec:
                    self.awake = False
                    events.append({"type": "sleep", "label": "💤 Tự ngủ (15s không thao tác)"})
            # Preserve wake ring smoothly across a single dropped low-FPS frame!
            wake_hold_keep = 0
            if (not self.awake and self.wake_anchor_palm is not None
                    and (now - self.wake_last_ok_ts) <= self.cfg.wake_miss_grace_sec):
                elapsed = max(0.0, self.wake_last_ok_ts - self.wake_start_ts)
                wake_hold_keep = max(0, min(95, int(round((elapsed / self.cfg.wake_hold_sec) * 100.0))))
            return self._snapshot(wake_hold_keep > 0, None, wake_hold_keep, "WAKE" if wake_hold_keep > 0 else "", events, now)

        self.last_hand_ts = now
        self.fist_missing_since = 0.0
        s2d = max(feat.scale_2d, 0.05)

        # 1. Signed scale-invariant palm velocity (vx_s, vy_s, speed_s)
        if self.prev_palm_2d is not None and self.prev_t > 0.0:
            dt = max(1e-3, now - self.prev_t)
            vx = ((feat.palm_2d[0] - self.prev_palm_2d[0]) / s2d) / dt
            vy = ((feat.palm_2d[1] - self.prev_palm_2d[1]) / s2d) / dt
            # Mild smoothing on signed velocity so edge exit prediction is super clean
            self.palm_vx_s = 0.65 * vx + 0.35 * self.palm_vx_s
            self.palm_vy_s = 0.65 * vy + 0.35 * self.palm_vy_s
            self.palm_speed_s = math.hypot(vx, vy)
        else:
            self.palm_vx_s = 0.0
            self.palm_vy_s = 0.0
            self.palm_speed_s = 0.0
        self.prev_palm_2d = feat.palm_2d
        self.prev_t = now

        # 2. Smooth Air-Cursor across 100% of Zone 3
        roi_anc = self._map_roi(feat.anchor_2d)
        cx, cy = self.cursor_filter.filter(roi_anc[0], roi_anc[1], now)
        self.cursor_xy = (cx, cy)
        self.cursor_hist.append((now, cx, cy))

        # True 15s inactivity auto-sleep (even if hand stays motionless in frame!)
        if self.awake:
            if self.last_activity_ts <= 0.0:
                self._touch_activity(now)
            else:
                cur_move = math.hypot(cx - self.last_activity_cursor[0], cy - self.last_activity_cursor[1])
                if cur_move >= self.cfg.activity_cursor_eps:
                    self._touch_activity(now)
                elif (now - self.last_activity_ts) >= self.cfg.sleep_timeout_sec:
                    self.awake = False
                    self._clear_fist_state()
                    events.append({"type": "sleep", "label": "💤 Tự ngủ (15s đứng yên không thao tác)"})
                    return self._snapshot(True, feat, 0, "", events, now)

        # Expire stale resumable ratchet session after 2.5s
        if self.ratchet_resume_dir != 0 and now > self.ratchet_resume_until:
            self._clear_ratchet_resume()

        # 3. Motion-Blur Freeze (> 2.6 S/s) + Majority Vote (2-of-3 on 15 FPS phone cam; 3-of-5 on 30 FPS PC cam)
        if self.palm_speed_s <= self.cfg.blur_freeze_speed_s or self.voted_pose == "NONE":
            self.vote_buf.append(feat.raw_pose)
            if len(self.vote_buf) >= self.vote_needed:
                top_pose, top_cnt = Counter(self.vote_buf).most_common(1)[0]
                if top_cnt >= self.vote_needed and top_pose != self.voted_pose:
                    self.voted_pose = top_pose

        pose = self.voted_pose

        # Snappy 60 ms Open-Hand Gate (opening hand also clears any resumable OOB ratchet!)
        if pose in ("FIVE", "ONE"):
            self._clear_ratchet_resume()
            if self.open_since_ts <= 0.0:
                self.open_since_ts = now
            if (now - self.open_since_ts) >= self.cfg.open_gate_min_sec:
                self.open_qualified_ts = now
        else:
            self.open_since_ts = 0.0

        # =====================================================================
        # SLEEP MODE: ONLY listen for FIVE (upright) steady hold for 0.40 s!
        # Resilient against low-FPS cadence & 1-frame backlit flicker (never stalls at 60-75%!).
        # =====================================================================
        if not self.awake:
            hold_pct = 0
            wake_ok = (pose == "FIVE" and feat.is_upright) or (
                self.wake_anchor_palm is not None
                and feat.raw_pose == "FIVE"
                and feat.is_upright
            )
            if wake_ok:
                if self.wake_anchor_palm is None:
                    # In phone_mode, 2-of-3 vote already required 1 prior FIVE frame (~80-140ms)
                    lead_credit = 0.08 if self.phone_mode else 0.0
                    self.wake_start_ts = now - lead_credit
                    self.wake_last_ok_ts = now
                    self.wake_anchor_palm = feat.palm_2d
                    elapsed = lead_credit
                    hold_pct = max(0, min(100, int(round((elapsed / self.cfg.wake_hold_sec) * 100.0))))
                else:
                    drift_s = math.hypot(
                        feat.palm_2d[0] - self.wake_anchor_palm[0],
                        feat.palm_2d[1] - self.wake_anchor_palm[1],
                    ) / s2d
                    if self.palm_speed_s > self.cfg.wake_speed_max_s:
                        # Fast wave passing by -> restart wake cleanly
                        self.wake_start_ts = now
                        self.wake_last_ok_ts = now
                        self.wake_anchor_palm = feat.palm_2d
                    else:
                        if drift_s > self.cfg.hold_drift_s:
                            # Mild natural mid-air shift -> re-anchor gently instead of wiping to 0%
                            self.wake_anchor_palm = feat.palm_2d
                        self.wake_last_ok_ts = now
                        elapsed = now - self.wake_start_ts
                        hold_pct = max(0, min(100, int(round((elapsed / self.cfg.wake_hold_sec) * 100.0))))
                        if elapsed >= self.cfg.wake_hold_sec:
                            self.awake = True
                            self._touch_activity(now)
                            self.wake_anchor_palm = None
                            self.wake_last_ok_ts = 0.0
                            self.open_qualified_ts = now
                            hold_pct = 100
                            events.append({"type": "wake", "label": "⚡ Đã đánh thức điều khiển Ô 3!"})
            elif (feat.raw_pose != "FIST"
                  and self.wake_anchor_palm is not None
                  and (now - self.wake_last_ok_ts) <= self.cfg.wake_miss_grace_sec):
                # 1-frame backlit/angle flicker grace: hold progress without resetting to 0%
                elapsed = max(0.0, self.wake_last_ok_ts - self.wake_start_ts)
                hold_pct = max(0, min(95, int(round((elapsed / self.cfg.wake_hold_sec) * 100.0))))
            else:
                self.wake_anchor_palm = None
                self.wake_last_ok_ts = 0.0
            return self._snapshot(True, feat, hold_pct, "WAKE" if hold_pct > 0 else "", events, now)

        # =====================================================================
        # AWAKE -> OWNER = ZOOM
        #   - Short close->open (< 0.65 s): Instant Toggle 1.00x <-> 1.06x Clean Mode (0 ms delay!)
        #   - Steady closed pinch hold (0.65 s): Unlock Continuous Free-Zoom (1.00x..2.00x by finger span)
        #     with EMA+deadzone anti-jitter, Pan-locked 4-way drag, and 150 ms exit lookback!
        # =====================================================================
        if self.owner == "ZOOM":
            if active_tab != "tiktok" or feat.raw_pose in ("FIVE", "FIST"):
                self._finish_zoom_lock(now, events)
                return self._snapshot(True, feat, 0, "", events, now)
            if feat.raw_pose != "ONE":
                if self.zoom_trans_since <= 0.0:
                    self.zoom_trans_since = now
                if (now - self.zoom_trans_since) >= self.cfg.zoom_trans_grace_sec:
                    self._finish_zoom_lock(now, events)
                    return self._snapshot(True, feat, 0, "", events, now)
                # 1-frame noisy TRANSITION grace while tightly pinching: hold ZOOM without false pan/zoom
                self.zoom_prev_palm = feat.palm_2d
                return self._snapshot(True, feat, 0, "ZOOM", events, now)
            self.zoom_trans_since = 0.0

            span = feat.thumb_index_span_3d
            zoom_hold_pct = 0

            if self.zoom_free_mode:
                # --- CONTINUOUS FREE-ZOOM MODE (1.00x <-> 2.00x by finger span) ---
                # Shield 2: Automatically lock zoom scale while hand is actively panning (> 0.90 S/s)
                if self.palm_speed_s > self.cfg.zoom_free_pan_lock_speed_s:
                    self.zoom_free_pan_lock_until = now + self.cfg.zoom_free_pan_settle_sec
                pan_locked = (now < self.zoom_free_pan_lock_until)

                if not pan_locked:
                    if not self.zoom_free_moved:
                        if abs(span - self.zoom_free_entry_span) >= 0.06 or span >= (self.cfg.zoom_free_span_min + 0.06):
                            self.zoom_free_moved = True
                            self.zoom_free_span_ema = span
                    if self.zoom_free_moved:
                        # Shield 1: Low-pass EMA + 0.04x deadzone -> zero micro-jitter when hand is steady
                        a = self.cfg.zoom_free_ema_alpha
                        self.zoom_free_span_ema = a * span + (1.0 - a) * self.zoom_free_span_ema
                        s_lo = self.cfg.zoom_free_span_min
                        s_hi = max(s_lo + 0.10, self.cfg.zoom_free_span_max)
                        frac = max(0.0, min(1.0, (self.zoom_free_span_ema - s_lo) / (s_hi - s_lo)))
                        raw_scale = 1.00 + frac * 1.00
                        cand = round(raw_scale * 50.0) / 50.0
                        cand = max(1.00, min(2.00, cand))
                        at_end = (cand <= 1.01 and self.zoom_free_last_sent > 1.01) or (cand >= 1.99 and self.zoom_free_last_sent < 1.99)
                        if abs(cand - self.zoom_free_last_sent) >= self.cfg.zoom_free_deadzone or at_end:
                            self.zoom_scale = 1.00 if cand <= 1.01 else (2.00 if cand >= 1.99 else cand)
                            self.zoom_free_last_sent = self.zoom_scale
                            self._touch_activity(now)
                            events.append({
                                "type": "tiktok_zoom",
                                "scale": self.zoom_scale,
                                "final": False,
                                "label": "",
                            })

                # Shield 3: Rolling history for 150 ms lookback when exiting Free-Zoom
                self.zoom_scale_hist.append((now, self.zoom_scale))
            else:
                # --- DEFAULT TOGGLE MODE (Short Close->Open = 1.00x <-> 1.06x | Hold Closed 0.65s = Free-Zoom) ---
                if self.zoom_pan_disarmed and span >= 0.45:
                    self.zoom_pan_disarmed = False

                steady_for_step = (self.palm_speed_s <= self.cfg.zoom_step_max_speed_s)

                # Track closed pinch arming & 0.65s hold toward Free-Zoom
                if steady_for_step and not self.zoom_pan_disarmed and span <= self.cfg.zoom_close_arm:
                    if not self.zoom_armed:
                        self.zoom_armed = True
                        self.zoom_pinch_since = now
                        self.zoom_arm_palm = feat.palm_2d
                    elif self.zoom_pinch_since <= 0.0:
                        self.zoom_pinch_since = now
                        self.zoom_arm_palm = feat.palm_2d
                elif span > self.cfg.zoom_close_hold_max or not steady_for_step:
                    # Finger opened out of pinch zone or hand moved quickly -> cancel 0.65s Free-Zoom hold
                    self.zoom_pinch_since = 0.0

                # Check if closed pinch has been held steadily >= 0.65 s -> UNLOCK FREE-ZOOM!
                if self.zoom_pinch_since > 0.0 and steady_for_step and not self.zoom_pan_disarmed:
                    drift_ok = True
                    if self.zoom_arm_palm is not None:
                        drift_ok = (
                            math.hypot(feat.palm_2d[0] - self.zoom_arm_palm[0],
                                       feat.palm_2d[1] - self.zoom_arm_palm[1]) < self.cfg.zoom_pan_disarm_dist
                        )
                    if not drift_ok:
                        self.zoom_pinch_since = 0.0
                        self.zoom_armed = False
                        self.zoom_arm_palm = None
                        self.zoom_pan_disarmed = True
                    else:
                        held = now - self.zoom_pinch_since
                        zoom_hold_pct = max(0, min(100, int(round((held / self.cfg.zoom_free_hold_sec) * 100.0))))
                        if held >= self.cfg.zoom_free_hold_sec:
                            self.zoom_free_mode = True
                            self.zoom_armed = False
                            self.zoom_pinch_since = 0.0
                            self.zoom_arm_palm = None
                            self.zoom_free_span_ema = span
                            self.zoom_free_entry_span = span
                            self.zoom_free_moved = False
                            self.zoom_free_pan_lock_until = 0.0
                            if self.zoom_scale < self.cfg.zoom_clean_scale:
                                self.zoom_scale = self.cfg.zoom_clean_scale
                            self.zoom_free_last_sent = self.zoom_scale
                            self.zoom_scale_hist.clear()
                            self.zoom_scale_hist.append((now, self.zoom_scale))
                            self._touch_activity(now)
                            events.append({
                                "type": "tiktok_zoom",
                                "scale": self.zoom_scale,
                                "final": True,
                                "label": f"🔍 Mở Zoom tự do ({self.zoom_scale:.2f}×)",
                            })
                            self.zoom_prev_palm = feat.palm_2d
                            return self._snapshot(True, feat, 100, "ZOOM_FREE", events, now)

                # Short close -> open (< 0.65 s): Instant 0 ms Toggle 1.00x <-> 1.06x Clean Mode!
                if (steady_for_step
                        and self.zoom_armed
                        and span >= self.cfg.zoom_open_fire
                        and (now - self.zoom_last_step_ts) >= self.cfg.zoom_step_cd_sec):
                    self.zoom_armed = False
                    self.zoom_pinch_since = 0.0
                    self.zoom_arm_palm = None
                    self.zoom_last_step_ts = now
                    self._touch_activity(now)
                    if self.zoom_scale <= 1.02:
                        self.zoom_scale = self.cfg.zoom_clean_scale
                        lbl = f"✦ Xem sạch {self.zoom_scale:.2f}× • Ẩn tiêu đề"
                    else:
                        self.zoom_scale = 1.00
                        lbl = "🔍 Về mặc định 1.00×"
                    events.append({
                        "type": "tiktok_zoom",
                        "scale": self.zoom_scale,
                        "final": True,
                        "label": lbl,
                    })

            # While zoomed in (> 1.05x), moving the hand pans video freely Left/Right/Up/Down (both Toggle & Free-Zoom!)
            if self.zoom_scale > 1.05 and self.zoom_prev_palm is not None:
                dx = feat.palm_2d[0] - self.zoom_prev_palm[0]
                dy = feat.palm_2d[1] - self.zoom_prev_palm[1]
                if math.hypot(dx, dy) >= self.cfg.zoom_pan_deadzone:
                    if not self.zoom_free_mode and self.zoom_armed and self.zoom_arm_palm is not None:
                        if math.hypot(
                            feat.palm_2d[0] - self.zoom_arm_palm[0],
                            feat.palm_2d[1] - self.zoom_arm_palm[1],
                        ) >= self.cfg.zoom_pan_disarm_dist:
                            self.zoom_armed = False
                            self.zoom_pinch_since = 0.0
                            self.zoom_arm_palm = None
                            self.zoom_pan_disarmed = True
                    gain = self.cfg.zoom_pan_gain * (1.0 + 0.35 * max(0.0, self.zoom_scale - 1.0))
                    self._touch_activity(now)
                    events.append({
                        "type": "tiktok_pan",
                        "dnx": round(dx * gain, 4),
                        "dny": round(dy * gain, 4),
                        "label": "",
                    })
            self.zoom_prev_palm = feat.palm_2d
            return self._snapshot(True, feat, zoom_hold_pct, "ZOOM_FREE" if self.zoom_free_mode else "ZOOM", events, now)

        # =====================================================================
        # AWAKE -> OWNER = FIST (Tap | Continuous Vertical Drag | Edge Auto-Repeat | Tab Drag!)
        # =====================================================================
        if self.owner == "FIST":
            self.fist_last_palm = feat.palm_2d
            elapsed_fist = now - self.fist_start_ts
            dx_s = (feat.palm_2d[0] - self.fist_start_palm[0]) / self.fist_start_scale
            dy_s = (feat.palm_2d[1] - self.fist_start_palm[1]) / self.fist_start_scale
            disp_s = math.hypot(dx_s, dy_s)
            self.fist_max_disp_s = max(self.fist_max_disp_s, disp_s)
            released = (feat.raw_pose != "FIST")

            if released:
                locked_axis = self.fist_locked_axis
                max_d = self.fist_max_disp_s
                f_cx, f_cy = self.fist_start_cursor
                self._clear_fist_state()
                self._clear_ratchet_resume()
                self.fist_cooldown_until = now + self.cfg.grab_reengage_cd

                if locked_axis == "" and elapsed_fist <= self.cfg.tap_max_sec and max_d < self.cfg.tap_max_disp_s:
                    self._touch_activity(now)
                    self._emit_tap(active_tab, f_cx, f_cy, events)
                elif locked_axis != "":
                    self._touch_activity(now)
                return self._snapshot(True, feat, 0, "", events, now)

            # Lock dominant axis once displacement >= 0.32 S
            if self.fist_locked_axis == "" and disp_s >= self.cfg.drag_deadzone_s:
                self.fist_locked_axis = "H" if abs(dx_s) >= abs(dy_s) else "V"
                self.fist_prev_palm_y = feat.palm_2d[1]
                if self.fist_locked_axis == "V":
                    vdir = -1 if dy_s < 0 else +1
                    self.fist_last_vert_dir = vdir
                    if self._can_vertical_step(active_tab):
                        self.fist_ratchet_dir = vdir  # Lock 1-direction ratchet for entire fist hold!
                self._touch_activity(now)

            # Axis H: Horizontal Drag >= 0.62 S -> Switch 4 Zone-3 Tabs (1 grab = 1 tab!)
            if self.fist_locked_axis == "H" and not self.fist_horiz_fired:
                if abs(dx_s) >= self.cfg.drag_horiz_tab_s:
                    self.fist_horiz_fired = True
                    self._touch_activity(now)
                    if dx_s < 0:
                        self.tab_idx = (self.tab_idx + 1) % len(TABS)
                        nt = TABS[self.tab_idx]
                        events.append({"type": "tab_switch", "dir": "next", "tab": nt,
                                       "label": f"✊ Kéo trái ➔ {TAB_LABELS[nt]}"})
                    else:
                        self.tab_idx = (self.tab_idx - 1) % len(TABS)
                        nt = TABS[self.tab_idx]
                        events.append({"type": "tab_switch", "dir": "prev", "tab": nt,
                                       "label": f"✊ Kéo phải ➔ {TAB_LABELS[nt]}"})

            # Axis V: 1-Direction Ratchet Vertical Drag (TikTok/Shorts/Media) OR Bidirectional Web Scroll (YT/Google)!
            elif self.fist_locked_axis == "V":
                py = feat.palm_2d[1]

                if self._can_vertical_step(active_tab):
                    rdir = self.fist_ratchet_dir if self.fist_ratchet_dir != 0 else (-1 if dy_s < 0 else +1)
                    self.fist_ratchet_dir = rdir
                    self.fist_last_vert_dir = rdir
                    # Signed progress ONLY along locked ratchet direction!
                    signed_prog_s = ((py - self.fist_anchor_y) * rdir) / self.fist_start_scale

                    if signed_prog_s < -0.04:
                        # Hand moving OPPOSITE while still holding FIST -> IGNORE reverse & slide anchor back (ratchet reset!)
                        self.fist_anchor_y = py
                    elif signed_prog_s >= self.cfg.drag_vert_step_s and (now - self.fist_last_step_ts) >= self.cfg.step_debounce_sec:
                        # Pull again in locked ratchet direction -> fire next step!
                        self.fist_anchor_y = py
                        self.fist_last_step_ts = now
                        self.edge_next_ts = now + self.cfg.edge_repeat_sec
                        self._touch_activity(now)
                        via = "✊ Kéo lên" if rdir < 0 else "✊ Kéo xuống"
                        self._emit_vertical_step(active_tab, rdir, via, events)

                    # Edge-Hold Auto-Continue strictly matching locked ratchet direction!
                    at_matching_edge = (
                        (rdir < 0 and py <= self.cfg.edge_border_y)
                        or (rdir > 0 and py >= (1.0 - self.cfg.edge_border_y))
                    )
                    if at_matching_edge:
                        if self.edge_zone_dir != rdir:
                            self.edge_zone_dir = rdir
                            self.edge_next_ts = max(self.edge_next_ts, now + self.cfg.edge_repeat_sec)
                        elif now >= self.edge_next_ts:
                            self.edge_next_ts = now + self.cfg.edge_repeat_sec
                            self.fist_last_step_ts = now
                            self.fist_anchor_y = py
                            self._touch_activity(now)
                            via = "✊ Giữ mép trên" if rdir < 0 else "✊ Giữ mép dưới"
                            self._emit_vertical_step(active_tab, rdir, via, events)
                    else:
                        self.edge_zone_dir = 0

                elif self._can_web_scroll(active_tab):
                    step_dy_s = (py - self.fist_anchor_y) / self.fist_start_scale
                    if abs(step_dy_s) >= 0.14:
                        self.fist_last_vert_dir = -1 if step_dy_s < 0 else +1
                    at_top_edge = (py <= self.cfg.edge_border_y) and (self.fist_last_vert_dir == -1)
                    at_bot_edge = (py >= (1.0 - self.cfg.edge_border_y)) and (self.fist_last_vert_dir == +1)
                    new_edge = -1 if at_top_edge else (+1 if at_bot_edge else 0)

                    # 1. Normal bidirectional smooth web scroll (UNCHANGED!)
                    scroll_dy_s = (py - self.fist_prev_palm_y) / self.fist_start_scale
                    if abs(scroll_dy_s) >= 0.06:
                        px_scroll = int(round(-scroll_dy_s * 360.0))
                        if self.cfg.invert_vertical:
                            px_scroll = -px_scroll
                        self.fist_prev_palm_y = py
                        self._touch_activity(now)
                        self._emit_web_scroll(active_tab, px_scroll, "✊ Cuộn", events)

                    # 2. Edge-Hold continuous auto-scroll when holding fist past top/bottom ROI edge!
                    if new_edge != 0:
                        self.edge_zone_dir = new_edge
                        px_edge = self.cfg.edge_scroll_px if new_edge < 0 else -self.cfg.edge_scroll_px
                        if self.cfg.invert_vertical:
                            px_edge = -px_edge
                        self._touch_activity(now)
                        self._emit_web_scroll(active_tab, px_edge, "✊ Mép tự cuộn", events)
                    else:
                        self.edge_zone_dir = 0

            drag_kind = ""
            if self.fist_locked_axis == "H":
                drag_kind = "TAB_DONE" if self.fist_horiz_fired else "DRAG_H"
            elif self.fist_locked_axis == "V":
                if self.edge_zone_dir != 0:
                    drag_kind = "EDGE_UP" if self.edge_zone_dir < 0 else "EDGE_DOWN"
                else:
                    drag_kind = "SCROLL" if self._can_web_scroll(active_tab) else "DRAG_V"
            return self._snapshot(True, feat, 0, drag_kind, events, now)

        # =====================================================================
        # AWAKE -> TikTok 1-Hand Thumb+Index Caliper Zoom/Pan Entry (~0.14s steady ONE pose)
        # =====================================================================
        if active_tab == "tiktok" and pose == "ONE" and feat.raw_pose == "ONE":
            if self.zoom_entry_since <= 0.0:
                self.zoom_entry_since = now
            elif (now - self.zoom_entry_since) >= self.cfg.zoom_hold_sec:
                self.owner = "ZOOM"
                self.open_qualified_ts = 0.0
                self._clear_ratchet_resume()
                self._clear_zoom_session()
                if feat.thumb_index_span_3d <= self.cfg.zoom_close_arm:
                    self.zoom_armed = True
                    # Give 0.10 s credit from the 0.14 s entry hold so real-world pinch-hold feels dead-on 0.65 s!
                    self.zoom_pinch_since = now - 0.10
                    self.zoom_arm_palm = feat.palm_2d
                self.zoom_prev_palm = feat.palm_2d
                self._touch_activity(now)
                return self._snapshot(True, feat, 0, "ZOOM", events, now)
        else:
            self.zoom_entry_since = 0.0

        # =====================================================================
        # AWAKE -> Resumable Out-of-Box Ratchet OR Snappy 60 ms Open-Hand Gate -> FIST ENGAGE
        # =====================================================================
        if pose == "FIST" and feat.raw_pose == "FIST" and now >= self.fist_cooldown_until:
            # Priority A: Still-closed FIST returning after exiting frame during vertical ratchet -> RESUME SAME DIR!
            if (self.ratchet_resume_dir != 0
                    and now <= self.ratchet_resume_until
                    and self._can_vertical_step(active_tab)):
                rdir = self.ratchet_resume_dir
                rscale = max(s2d, self.ratchet_resume_scale * 0.70)
                self._clear_ratchet_resume()
                self.owner = "FIST"
                self.fist_start_ts = now
                self.fist_start_palm = feat.palm_2d
                self.fist_last_palm = feat.palm_2d
                self.fist_anchor_y = feat.palm_2d[1]   # Must travel >= drag_vert_step_s AFTER re-entry!
                self.fist_start_cursor = self.cursor_xy
                self.fist_start_scale = rscale
                self.fist_max_disp_s = self.cfg.drag_deadzone_s
                self.fist_locked_axis = "V"
                self.fist_horiz_fired = False
                self.fist_last_step_ts = now
                self.fist_last_vert_dir = rdir
                self.fist_ratchet_dir = rdir
                self.fist_prev_palm_y = feat.palm_2d[1]
                self.fist_missing_since = 0.0
                self.edge_zone_dir = 0
                self.edge_next_ts = now + self.cfg.edge_repeat_sec
                self._touch_activity(now)
                return self._snapshot(True, feat, 0, "DRAG_V", events, now)

            # Priority B: Normal FIST engage after >= 60 ms open hand
            if self.open_qualified_ts > 0.0 and (now - self.open_qualified_ts) <= self.cfg.open_bridge_max_sec:
                lb_cx, lb_cy = self._get_lookback_cursor(now)
                self.owner = "FIST"
                self.open_qualified_ts = 0.0
                self.fist_start_ts = now
                self.fist_start_palm = feat.palm_2d
                self.fist_last_palm = feat.palm_2d
                self.fist_anchor_y = feat.palm_2d[1]
                self.fist_start_cursor = (lb_cx, lb_cy)
                self.fist_start_scale = s2d
                self.fist_max_disp_s = 0.0
                self.fist_locked_axis = ""
                self.fist_horiz_fired = False
                self.fist_last_step_ts = 0.0
                self.fist_last_vert_dir = 0
                self.fist_ratchet_dir = 0
                self.fist_prev_palm_y = feat.palm_2d[1]
                self.fist_missing_since = 0.0
                self.edge_zone_dir = 0
                self.edge_next_ts = 0.0
                return self._snapshot(True, feat, 0, "", events, now)

        return self._snapshot(True, feat, 0, "", events, now)

    def _emit_tap(self, tab: str, cx: float, cy: float, events: List[Dict[str, Any]]):
        # Production mode (real Android Zone 3): emit real coordinate click or direct Play/Pause!
        if self.production_mode:
            # Top toolbar OR TikTok right-side 32dp action rail -> real coordinate click!
            if cy < 0.11 or (tab == "tiktok" and cx >= 0.87):
                events.append({"type": "click_at", "nx": round(cx, 4), "ny": round(cy, 4), "label": "✊ Bấm nút"})
                return
            if tab in ("tiktok", "media") or (tab == "youtube" and self.yt_mode == "shorts"):
                self.playing = not self.playing
                events.append({"type": "play_pause", "playing": self.playing, "label": "✊ Nắm–bung • Dừng / Phát ⏯"})
                return
            events.append({"type": "click_at", "nx": round(cx, 4), "ny": round(cy, 4), "label": "✊ Click"})
            return

        if cy < 0.14:
            if 0.72 <= cx < 0.86:
                self._do_back(tab, events)
                return
            if cx >= 0.86:
                self.muted = not self.muted
                events.append({
                    "type": "mute",
                    "muted": self.muted,
                    "label": "✊ Bấm ♪ • 🔇 Tắt tiếng" if self.muted else "✊ Bấm ♪ • 🔊 Bật tiếng",
                })
                return
            t_idx = min(3, max(0, int((cx / 0.72) * 4)))
            self.tab_idx = t_idx
            nt = TABS[t_idx]
            events.append({"type": "tab_switch", "tab": nt, "label": f"✊ Bấm tab {TAB_LABELS[nt]}"})
            return

        if tab in ("tiktok", "media") or (tab == "youtube" and self.yt_mode == "shorts"):
            self.playing = not self.playing
            events.append({
                "type": "play_pause",
                "playing": self.playing,
                "label": "✊ Nắm–bung • ▶ Phát" if self.playing else "✊ Nắm–bung • ❚❚ Dừng",
            })
            return

        if tab == "youtube":
            if self.yt_mode == "home":
                if cy < 0.44:
                    self.yt_mode = "shorts"
                    events.append({"type": "open_shorts", "nx": round(cx, 3), "ny": round(cy, 3),
                                   "label": "✊ Click • Mở YouTube Shorts"})
                else:
                    vid_num = 1 if cy < 0.72 else 2
                    self.yt_mode = "video"
                    self.yt_video_title = f"Video YouTube #{vid_num}"
                    events.append({"type": "open_at", "tab": "youtube", "nx": round(cx, 3), "ny": round(cy, 3),
                                   "label": f"✊ Click • Mở {self.yt_video_title}"})
            else:
                self.playing = not self.playing
                events.append({
                    "type": "play_pause",
                    "playing": self.playing,
                    "label": "✊ Click video • ▶ Phát" if self.playing else "✊ Click video • ❚❚ Dừng",
                })
        elif tab == "google":
            if self.google_page == "search":
                art_num = 1 if cy < 0.46 else (2 if cy < 0.72 else 3)
                self.google_page = "article"
                self.google_title = f"Trang web kết quả #{art_num}"
                events.append({"type": "open_at", "tab": "google", "nx": round(cx, 3), "ny": round(cy, 3),
                               "label": f"✊ Click • Mở {self.google_title}"})
            else:
                events.append({"type": "open_at", "tab": "google", "nx": round(cx, 3), "ny": round(cy, 3),
                               "label": f"✊ Click link ({int(cx*100)}%, {int(cy*100)}%)"})

    def _do_back(self, tab: str, events: List[Dict[str, Any]]):
        if tab == "youtube" and self.yt_mode != "home":
            self.yt_mode = "home"
            self.yt_video_title = ""
            events.append({"type": "web_back", "tab": "youtube", "label": "✊ Bấm ◁ • Về trang chủ YouTube"})
        elif tab == "google" and self.google_page != "search":
            self.google_page = "search"
            self.google_title = ""
            events.append({"type": "web_back", "tab": "google", "label": "✊ Bấm ◁ • Về tìm kiếm Google"})
        else:
            events.append({"type": "web_back", "tab": tab, "label": "✊ Bấm ◁ Quay lại"})

    def _snapshot(
        self,
        hand: bool,
        feat: Optional[HandFeatures],
        hold_pct: int,
        hold_kind: str,
        events: List[Dict[str, Any]],
        now: float,
    ) -> Dict[str, Any]:
        rem = 0.0
        if self.awake and self.last_activity_ts > 0.0:
            rem = max(0.0, self.cfg.sleep_timeout_sec - (now - self.last_activity_ts))
        tab = TABS[self.tab_idx]
        cx, cy = self.cursor_xy
        # Always show Air-Cursor on ALL Zone-3 tabs including TikTok & YouTube Shorts!
        show_cursor = bool(hand and (self.awake or hold_pct > 5))
        return {
            "hand": hand,
            "awake": self.awake,
            "sleep_in_s": round(rem, 1),
            "owner": self.owner,
            "pose": self.voted_pose if hand else "NONE",
            "raw_pose": feat.raw_pose if feat else "NONE",
            "open_ready": self.open_qualified_ts > 0.0 and (now - self.open_qualified_ts) <= self.cfg.open_bridge_max_sec,
            "angles": [
                round(feat.idx_ang, 0),
                round(feat.mid_ang, 0),
                round(feat.rng_ang, 0),
                round(feat.pnk_ang, 0),
            ] if feat else [0, 0, 0, 0],
            "avg_ang": round(feat.avg_ang, 0) if feat else 0,
            "speed_s": round(self.palm_speed_s, 2),
            "fist_active": self.owner == "FIST",
            "locked_axis": f"Z{self.zoom_scale:.2f}" if self.owner == "ZOOM" else self.fist_locked_axis,
            "zoom_scale": round(self.zoom_scale, 2),
            "edge_dir": self.edge_zone_dir,
            "cursor": [round(cx, 4), round(cy, 4)],
            "show_cursor": show_cursor,
            "hold_pct": hold_pct,
            "hold_kind": hold_kind,
            "invert_vertical": self.cfg.invert_vertical,
            "events": events,
            "zone3": {
                "tab_idx": self.tab_idx,
                "tab": tab,
                "playing": self.playing,
                "muted": self.muted,
                "tiktok_idx": self.tiktok_idx,
                "yt_mode": self.yt_mode,
                "yt_video_title": self.yt_video_title,
                "yt_shorts_idx": self.yt_shorts_idx,
                "yt_scroll_y": self.yt_scroll_y,
                "google_page": self.google_page,
                "google_title": self.google_title,
                "google_scroll_y": self.google_scroll_y,
                "media_idx": self.media_idx,
            },
        }
