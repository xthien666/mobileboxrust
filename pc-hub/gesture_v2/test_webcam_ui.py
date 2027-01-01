#!/usr/bin/env python3
"""
Zone-3-Only "Nắm = Chạm, Bung = Nhả" Tester with Continuous Drag & Edge Prediction (v2.6).
Run: python pc-hub/gesture_v2/test_webcam_ui.py
Open: http://127.0.0.1:8769/

v2.6 upgrades:
  - Pure Open (🖐/☝️) vs Fist (✊) classifier — removed THUMB_UP completely (ZERO thumb-vs-fist confusion!)
  - Snappy 60 ms open-hand gate (down from 150 ms) while still blocking offscreen fists
  - Continuous vertical drag while holding ✊ (each 0.55 S jumps another video without reopening!)
  - Small-FOV Edge-Hold Auto-Continue (hold ✊ past top/bottom edge -> auto-repeats every 0.70 s / auto-scrolls web)
    + Out-of-Box Direction Prediction (fist exits frame -> predicts 1 final step in exit direction & stops!)
"""

import argparse
import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

import cv2
import mediapipe as mp
from mediapipe.tasks import python as mp_python
from mediapipe.tasks.python import vision

sys.path.insert(0, str(Path(__file__).resolve().parent))
from classifier import ClassifierThresholds, HandFeatureExtractor
from state_machine import GestureConfig, Zone3HandStateMachine

HAND_CONNECTIONS = [
    (0, 1), (1, 2), (2, 3), (3, 4),
    (0, 5), (5, 6), (6, 7), (7, 8),
    (5, 9), (9, 10), (10, 11), (11, 12),
    (9, 13), (13, 14), (14, 15), (15, 16),
    (13, 17), (17, 18), (18, 19), (19, 20),
    (0, 17),
]


class WebcamPipeline:
    def __init__(self, model_path: Path, cam_index: int = 0):
        self.model_path = model_path
        self.cam_index = cam_index
        self.thresh = ClassifierThresholds()
        self.extractor = HandFeatureExtractor(self.thresh)
        self.cfg = GestureConfig()
        self.sm = Zone3HandStateMachine(self.cfg, start_awake=False)
        self.lock = threading.Lock()
        self.running = True
        self.mirror = True

        self.pending_exposure_cmd = None
        self.rec_dir = Path(__file__).resolve().parent / "recordings"
        self.rec_file = None
        self.rec_path_str = ""
        self.rec_frames = 0
        self.gt_label = "FREE"

        self.latest_jpeg: bytes = b""
        self.latest_state: dict = self.sm._snapshot(False, None, 0, "", [], time.monotonic())
        self.event_seq: int = 0
        self.recent_events: list = []
        self.fps: float = 0.0
        self.infer_ms: float = 0.0

    def start(self):
        threading.Thread(target=self._loop, daemon=True, name="WebcamZone3V26").start()

    def stop(self):
        self.running = False
        self.stop_recording()

    def start_recording(self) -> str:
        with self.lock:
            if self.rec_file is not None:
                return self.rec_path_str
            self.rec_dir.mkdir(parents=True, exist_ok=True)
            name = f"zone3_v26_{time.strftime('%Y%m%d_%H%M%S')}.jsonl"
            p = self.rec_dir / name
            self.rec_file = p.open("w", encoding="utf-8")
            self.rec_path_str = str(p)
            self.rec_frames = 0
            return self.rec_path_str

    def stop_recording(self) -> dict:
        with self.lock:
            path = self.rec_path_str
            cnt = self.rec_frames
            if self.rec_file is not None:
                try:
                    self.rec_file.flush()
                    self.rec_file.close()
                except Exception:
                    pass
                self.rec_file = None
            return {"path": path, "frames": cnt}

    def _draw_overlay(self, frame, lm_2d, snap: dict):
        h, w = frame.shape[:2]
        mx = int(w * self.cfg.roi_margin_x)
        my = int(h * self.cfg.roi_margin_y)
        awake = snap.get("awake", False)
        edge_dir = snap.get("edge_dir", 0)

        # Highlight top/bottom Edge Auto-Continue zone when dragging vertically
        ey_top = int(h * self.cfg.edge_border_y)
        ey_bot = int(h * (1.0 - self.cfg.edge_border_y))
        if snap.get("fist_active") and snap.get("locked_axis") == "V":
            c_top = (180, 70, 255) if edge_dir < 0 else (55, 65, 95)
            c_bot = (180, 70, 255) if edge_dir > 0 else (55, 65, 95)
            cv2.line(frame, (0, ey_top), (w, ey_top), c_top, 2 if edge_dir < 0 else 1)
            cv2.line(frame, (0, ey_bot), (w, ey_bot), c_bot, 2 if edge_dir > 0 else 1)
            if edge_dir < 0:
                cv2.putText(frame, "MEP TREN: TU DONG TIEP TUC ^", (w // 2 - 125, ey_top - 6),
                            cv2.FONT_HERSHEY_SIMPLEX, 0.45, (180, 120, 255), 1, cv2.LINE_AA)
            elif edge_dir > 0:
                cv2.putText(frame, "MEP DUOI: TU DONG TIEP TUC v", (w // 2 - 125, ey_bot + 16),
                            cv2.FONT_HERSHEY_SIMPLEX, 0.45, (180, 120, 255), 1, cv2.LINE_AA)

        roi_col = (56, 210, 140) if awake else (80, 130, 220)
        cv2.rectangle(frame, (mx, my), (w - mx, h - my), roi_col, 2 if awake else 1)
        tb_y = my + int((h - 2 * my) * 0.14)
        cv2.line(frame, (mx, tb_y), (w - mx, tb_y), (90, 110, 160), 1)
        lbl_roi = f"O 3: AWAKE (ngu sau {snap.get('sleep_in_s', 0):.0f}s)" if awake else "SLEEP — Gio 5 ngon DUNG THANG 0.4s de danh thuc"
        cv2.putText(frame, lbl_roi, (mx + 8, my + 18), cv2.FONT_HERSHEY_SIMPLEX, 0.46, roi_col, 1, cv2.LINE_AA)

        if lm_2d:
            pts = [(int(p.x * w), int(p.y * h)) for p in lm_2d]
            pose = snap.get("pose", "NONE")
            skel_col = (244, 114, 182) if snap.get("fist_active") else ((248, 189, 56) if awake else (120, 140, 170))
            for a, b in HAND_CONNECTIONS:
                cv2.line(frame, pts[a], pts[b], skel_col, 2, cv2.LINE_AA)
            for i, (px, py) in enumerate(pts):
                col, rad = (255, 255, 255), 3
                if i == 5:
                    col, rad = (52, 211, 153), 6
                cv2.circle(frame, (px, py), rad, col, -1, cv2.LINE_AA)

            tag, ocol = "", (224, 242, 254)
            if snap.get("fist_active"):
                ax = snap.get("locked_axis", "")
                ocol = (244, 114, 182)
                if edge_dir < 0:
                    tag = "FIST: GIU MEP TREN ^"
                elif edge_dir > 0:
                    tag = "FIST: GIU MEP DUOI v"
                elif ax:
                    tag = f"FIST: KEO LIEN TUC [{ax}]"
                else:
                    tag = "FIST: CHAM (TAP / KEO)"
            elif pose == "FIST":
                ocol = (148, 163, 184)
                tag = "FIST: BO QUA (chua mo tay 60ms)"
            elif pose == "FIVE":
                ocol = (52, 211, 153)
                tag = "FIVE: SAN SANG" if snap.get("open_ready") else "FIVE: MO TAY..."
            elif pose == "ONE":
                ocol = (250, 204, 21)
                tag = "ONE: CON TRO"

            if tag:
                wx, wy = max(10, min(w - 260, pts[9][0] - 70)), max(62, pts[9][1] - 20)
                cv2.rectangle(frame, (wx - 4, wy - 16), (wx + 245, wy + 5), (12, 18, 36), -1)
                cv2.putText(frame, tag, (wx, wy), cv2.FONT_HERSHEY_SIMPLEX, 0.44, ocol, 1, cv2.LINE_AA)

        # Two-line 3D telemetry HUD
        cv2.rectangle(frame, (0, 0), (w, 48), (10, 14, 28), -1)
        ang = snap.get("angles", [0, 0, 0, 0])
        st_txt = "AWAKE" if awake else "SLEEP"
        ax_txt = f"[{snap.get('locked_axis')}]" if snap.get("locked_axis") else ""
        line1 = (
            f"{st_txt} | FPS:{self.fps:4.1f} AI:{self.infer_ms:4.1f}ms | "
            f"POSE:{snap.get('pose','NONE')} | OWN:{snap.get('owner','IDLE')}{ax_txt}"
        )
        line2 = (
            f"PIP[{ang[0]:.0f}/{ang[1]:.0f}/{ang[2]:.0f}/{ang[3]:.0f}] avg:{snap.get('avg_ang',0):.0f} | "
            f"open60:{'OK' if snap.get('open_ready') else '-'} | edge:{edge_dir:+d} | v:{snap.get('speed_s',0.0):.1f}S/s"
        )
        cv2.putText(frame, line1, (8, 17), cv2.FONT_HERSHEY_SIMPLEX, 0.43, (224, 242, 254), 1, cv2.LINE_AA)
        cv2.putText(frame, line2, (8, 37), cv2.FONT_HERSHEY_SIMPLEX, 0.41, (167, 243, 208), 1, cv2.LINE_AA)

        hp = snap.get("hold_pct", 0)
        if hp > 2:
            cv2.rectangle(frame, (0, h - 8), (int(w * hp / 100.0), h), (56, 189, 248), -1)

        if self.rec_file is not None:
            cv2.circle(frame, (w - 18, 22), 7, (60, 60, 255), -1)
            cv2.putText(frame, f"REC [{self.gt_label}] #{self.rec_frames}", (w - 220, h - 14),
                        cv2.FONT_HERSHEY_SIMPLEX, 0.48, (90, 90, 255), 2, cv2.LINE_AA)

    def _loop(self):
        cap = cv2.VideoCapture(self.cam_index, cv2.CAP_DSHOW)
        if not cap.isOpened():
            cap = cv2.VideoCapture(self.cam_index)
        if not cap.isOpened():
            return

        cap.set(cv2.CAP_PROP_FRAME_WIDTH, 640)
        cap.set(cv2.CAP_PROP_FRAME_HEIGHT, 480)
        cap.set(cv2.CAP_PROP_FPS, 30)

        opts = vision.HandLandmarkerOptions(
            base_options=mp_python.BaseOptions(model_asset_path=str(self.model_path)),
            running_mode=vision.RunningMode.VIDEO,
            num_hands=1,
            min_hand_detection_confidence=0.60,
            min_hand_presence_confidence=0.55,
            min_tracking_confidence=0.55,
        )
        landmarker = vision.HandLandmarker.create_from_options(opts)
        last_ts_ms = 0
        fps_t0 = time.monotonic()
        fps_cnt = 0

        try:
            while self.running:
                cmd = self.pending_exposure_cmd
                if cmd is not None:
                    self.pending_exposure_cmd = None
                    mode, val = cmd
                    if mode == "auto":
                        cap.set(cv2.CAP_PROP_AUTO_EXPOSURE, 0.75)
                    else:
                        cap.set(cv2.CAP_PROP_AUTO_EXPOSURE, 0.25)
                        cap.set(cv2.CAP_PROP_EXPOSURE, float(val))

                ok, frame = cap.read()
                if not ok or frame is None:
                    time.sleep(0.015)
                    continue
                if self.mirror:
                    frame = cv2.flip(frame, 1)

                now = time.monotonic()
                ts_ms = int(now * 1000)
                if ts_ms <= last_ts_ms:
                    ts_ms = last_ts_ms + 1
                last_ts_ms = ts_ms

                t_inf = time.perf_counter()
                small = cv2.resize(frame, (384, 288))
                rgb = cv2.cvtColor(small, cv2.COLOR_BGR2RGB)
                mp_img = mp.Image(image_format=mp.ImageFormat.SRGB, data=rgb)
                res = landmarker.detect_for_video(mp_img, ts_ms)
                self.infer_ms = (time.perf_counter() - t_inf) * 1000.0

                lm_2d = res.hand_landmarks[0] if (res.hand_landmarks and len(res.hand_landmarks) > 0) else None
                wlm_3d = res.hand_world_landmarks[0] if (res.hand_world_landmarks and len(res.hand_world_landmarks) > 0) else None

                with self.lock:
                    if lm_2d is not None:
                        feat = self.extractor.extract(lm_2d, wlm_3d, fist_currently_held=self.sm.is_fist_owned())
                    else:
                        self.extractor.reset()
                        feat = None
                    snap = self.sm.update(feat, now)
                    snap["fps"] = round(self.fps, 1)
                    snap["infer_ms"] = round(self.infer_ms, 1)
                    snap["recording"] = self.rec_file is not None
                    snap["rec_frames"] = self.rec_frames
                    snap["gt_label"] = self.gt_label
                    if snap["events"]:
                        for ev in snap["events"]:
                            self.event_seq += 1
                            entry = {"seq": self.event_seq, "ts": time.strftime("%H:%M:%S"), **ev}
                            self.recent_events.append(entry)
                            if len(self.recent_events) > 25:
                                self.recent_events.pop(0)
                    snap["recent_events"] = list(self.recent_events[-12:])
                    self.latest_state = snap

                    if self.rec_file is not None:
                        rec = {
                            "t": round(now, 4),
                            "gt": self.gt_label,
                            "hand": lm_2d is not None,
                            "lm2d": [[round(p.x, 5), round(p.y, 5), round(p.z, 5)] for p in lm_2d] if lm_2d else None,
                            "wlm3d": [[round(p.x, 5), round(p.y, 5), round(p.z, 5)] for p in wlm_3d] if wlm_3d else None,
                            "pred_raw": feat.raw_pose if feat else "NONE",
                            "pred_vote": snap["pose"],
                            "owner": snap["owner"],
                            "locked_axis": snap["locked_axis"],
                            "angles": snap["angles"],
                            "events": [e.get("type") for e in snap["events"]],
                        }
                        self.rec_file.write(json.dumps(rec) + "\n")
                        self.rec_frames += 1

                self._draw_overlay(frame, lm_2d, snap)
                ok_enc, buf = cv2.imencode(".jpg", frame, [int(cv2.IMWRITE_JPEG_QUALITY), 75])
                if ok_enc:
                    with self.lock:
                        self.latest_jpeg = buf.tobytes()

                fps_cnt += 1
                if now - fps_t0 >= 0.5:
                    self.fps = fps_cnt / (now - fps_t0)
                    fps_cnt = 0
                    fps_t0 = now
        finally:
            try:
                landmarker.close()
            except Exception:
                pass
            cap.release()


HTML_PAGE = r"""<!DOCTYPE html>
<html lang="vi">
<head>
<meta charset="UTF-8">
<title>Zone-3 Hand Control v2.6 — Chỉ Xòe ↔ Nắm + Kéo liên tục + Đoán mép camera</title>
<style>
  * { box-sizing: border-box; margin: 0; padding: 0; font-family: 'Segoe UI', system-ui, sans-serif; }
  body { background: #040612; color: #e2e8f0; min-height: 100vh; padding: 14px; }
  h1 { font-size: 16.5px; color: #bae6fd; margin-bottom: 10px; display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .badge { font-size: 11.5px; padding: 3px 10px; border-radius: 99px; background: #0c2744; border: 1px solid #38bdf8; color: #7dd3fc; font-weight: 600; }
  .badge.awake { background: #064e3b; border-color: #34d399; color: #6ee7b7; }
  .badge.sleep { background: #1e1b4b; border-color: #818cf8; color: #c7d2fe; }
  .grid { display: grid; grid-template-columns: 500px 1fr; gap: 14px; align-items: start; }
  .card { background: #0b1028; border: 1px solid #1e293b; border-radius: 12px; padding: 12px; }
  .cam-wrap { position: relative; border-radius: 10px; overflow: hidden; border: 1px solid #334155; background: #000; }
  .cam-wrap img { width: 100%; display: block; }
  .stats-row { display: flex; gap: 6px; flex-wrap: wrap; margin-top: 8px; font-size: 11.5px; }
  .stat-pill { background: #111936; border: 1px solid #334155; border-radius: 8px; padding: 4px 8px; }
  .controls { margin-top: 9px; display: grid; grid-template-columns: 1fr 1fr; gap: 7px; font-size: 11.5px; }
  .ctrl-item { background: #0f172a; padding: 6px 8px; border-radius: 8px; border: 1px solid #1e293b; }
  .ctrl-item label { display: flex; justify-content: space-between; color: #94a3b8; margin-bottom: 3px; }
  .ctrl-item input[type=range] { width: 100%; accent-color: #38bdf8; }
  .rec-bar { margin-top: 8px; display: flex; gap: 5px; flex-wrap: wrap; align-items: center; background: #0f172a; padding: 7px; border-radius: 8px; border: 1px solid #1e293b; font-size: 11.5px; }
  .btn { cursor: pointer; border: 1px solid #334155; background: #1e293b; color: #e2e8f0; border-radius: 7px; padding: 4px 8px; font-size: 11.5px; font-weight: 600; }
  .btn:hover { border-color: #38bdf8; }
  .btn.on { background: #0c4a6e; border-color: #38bdf8; color: #e0f2fe; }
  .btn-rec { background: #3b0d1b; border-color: #fb7185; color: #fecdd3; }
  .btn-rec.active { background: #be123c; color: #fff; }
  .btn-gt.active { background: #0c4a6e; border-color: #38bdf8; color: #e0f2fe; }

  .z3-stage {
    position: relative; width: 100%; aspect-ratio: 16 / 10; background: #060a18;
    border-radius: 14px; border: 2px solid #334155; overflow: hidden;
    display: flex; flex-direction: column; transition: border-color 0.2s, box-shadow 0.2s;
  }
  .z3-stage.awake-glow { border-color: #34d399; box-shadow: 0 0 24px rgba(52,211,153,0.16); }
  .z3-toolbar {
    height: 14%; min-height: 44px; background: #0d142e; border-bottom: 1px solid #1e293b;
    display: grid; grid-template-columns: 18% 18% 18% 18% 14% 14%; gap: 5px; padding: 6px 8px; align-items: center;
  }
  .tb-btn {
    height: 100%; display: flex; align-items: center; justify-content: center;
    border-radius: 8px; background: #131c3a; border: 1px solid #283558;
    color: #94a3b8; font-size: 12.5px; font-weight: 700; transition: all 0.12s;
  }
  .tb-btn.active { background: #1e1b4b; border-color: #c084fc; color: #f5d0fe; box-shadow: 0 0 10px rgba(192,132,252,0.3); }
  .tb-btn.hover { border-color: #38bdf8; background: #0c2744; color: #e0f2fe; }
  .tb-btn.muted { background: #4c0519; border-color: #fb7185; color: #fecdd3; }

  .z3-content { flex: 1; position: relative; padding: 14px; overflow: hidden; display: flex; flex-direction: column; }
  .sleep-veil {
    position: absolute; inset: 0; background: rgba(4,6,18,0.78); z-index: 25;
    display: flex; flex-direction: column; align-items: center; justify-content: center; text-align: center;
    backdrop-filter: blur(2px);
  }
  .sleep-veil h2 { font-size: 20px; color: #c7d2fe; margin-bottom: 6px; }
  .sleep-veil p { font-size: 13px; color: #94a3b8; }

  .hero-box {
    flex: 1; border-radius: 12px; border: 1px solid #1e293b; background: #0b1126;
    display: flex; flex-direction: column; align-items: center; justify-content: center; text-align: center; padding: 16px;
  }
  .hero-big { font-size: 26px; font-weight: 800; color: #f8fafc; margin-bottom: 8px; }
  .hero-sub { font-size: 12.8px; color: #94a3b8; margin-bottom: 12px; line-height: 1.55; }
  .pill-row { display: flex; gap: 8px; flex-wrap: wrap; justify-content: center; }
  .pill { font-size: 12px; padding: 4px 12px; border-radius: 99px; font-weight: 700; }
  .pill.on { background: #064e3b; color: #6ee7b7; border: 1px solid #34d399; }
  .pill.off { background: #4c0519; color: #fda4af; border: 1px solid #fb7185; }
  .pill.info { background: #172554; color: #93c5fd; border: 1px solid #3b82f6; }

  .card-list { flex: 1; display: flex; flex-direction: column; gap: 10px; }
  .mock-card {
    flex: 1; border-radius: 10px; border: 1px solid #263354; background: #0f1730;
    padding: 12px 16px; display: flex; align-items: center; justify-content: space-between;
    transition: border-color 0.1s, background 0.1s;
  }
  .mock-card.shorts-card { border-color: #ec4899; background: linear-gradient(90deg, #2a0f2c, #141936); }
  .mock-card.hovered { border-color: #38bdf8; background: #12284d; box-shadow: 0 0 14px rgba(56,189,248,0.28); }
  .mock-card h3 { font-size: 15px; color: #f1f5f9; margin-bottom: 3px; }
  .mock-card span { font-size: 12px; color: #94a3b8; }

  #airCursor {
    position: absolute; width: 24px; height: 24px; margin-left: -12px; margin-top: -12px;
    border-radius: 50%; border: 2.5px solid #38bdf8; background: rgba(56,189,248,0.24);
    pointer-events: none; z-index: 35; display: none; box-shadow: 0 0 14px rgba(56,189,248,0.75);
  }
  #airCursor.grabbing { transform: scale(0.70); border-color: #f472b6; background: rgba(244,114,182,0.62); box-shadow: 0 0 18px #f472b6; }
  #cursorLabel {
    position: absolute; left: 20px; top: -6px; white-space: nowrap; font-size: 11px; font-weight: 700;
    background: rgba(7,12,28,0.92); border: 1px solid #38bdf8; color: #e0f2fe; padding: 2px 8px; border-radius: 8px;
  }
  #holdSvg { position: absolute; left: -12px; top: -12px; width: 48px; height: 48px; transform: rotate(-90deg); display: none; }
  #toastBanner {
    position: absolute; top: 56px; left: 50%; transform: translateX(-50%); z-index: 45;
    background: rgba(11,18,40,0.96); border: 1px solid #38bdf8; color: #e0f2fe;
    padding: 6px 15px; border-radius: 99px; font-size: 13px; font-weight: 700; display: none;
  }

  .bottom-panels { display: grid; grid-template-columns: 1.22fr 0.78fr; gap: 12px; margin-top: 12px; }
  .z-title { font-size: 11px; font-weight: 700; color: #7dd3fc; letter-spacing: 0.5px; margin-bottom: 7px; }
  .guide { font-size: 11.7px; line-height: 1.62; color: #cbd5e1; }
  .guide b { color: #7dd3fc; }
  .log-box { max-height: 175px; overflow-y: auto; font-family: Consolas, monospace; font-size: 11.5px; }
  .log-line { padding: 3px 0; border-bottom: 1px solid #131c35; color: #cbd5e1; }
  .log-line .t { color: #64748b; margin-right: 6px; }
</style>
</head>
<body>
  <h1>
    <span>✊ Zone-3 Hand Control v2.6 — Chỉ Xòe ↔ Nắm · Kéo liên tục · Đoán hướng mép camera</span>
    <span class="badge sleep" id="hdrAwake">💤 ĐANG NGỦ</span>
    <span class="badge" id="hdrAxis">Owner: IDLE</span>
    <button class="btn" id="btnToggleAwake">⚡ Đánh thức / Ngủ thử</button>
    <button class="btn" id="btnInvert">↕ Kéo Lên = Next</button>
  </h1>

  <div class="grid">
    <!-- LEFT: WEBCAM + 3D METRICS + TUNING + JSONL -->
    <div class="card">
      <div class="cam-wrap"><img src="/video" alt="Webcam Zone 3 v2.6"></div>
      <div class="stats-row">
        <div class="stat-pill">Tư thế: <b id="stPose">NONE</b></div>
        <div class="stat-pill">Mở 60ms: <b id="stOpen">-</b></div>
        <div class="stat-pill">Góc TB: <b id="stAvg">0°</b></div>
        <div class="stat-pill">Mép box: <b id="stEdge">Trong</b></div>
        <div class="stat-pill">AI: <b id="stMs">0 ms</b></div>
      </div>

      <div class="controls">
        <div class="ctrl-item">
          <label><span>Bước kéo dọc TikTok (×S)</span><b id="vVertS">0.55</b></label>
          <input type="range" id="sVertS" min="0.35" max="0.95" step="0.05" value="0.55">
        </div>
        <div class="ctrl-item">
          <label><span>Kéo ngang đổi Tab (×S)</span><b id="vHorizS">0.62</b></label>
          <input type="range" id="sHorizS" min="0.40" max="1.05" step="0.05" value="0.62">
        </div>
        <div class="ctrl-item">
          <label><span>Nhịp giữ mép tự lướt (s)</span><b id="vEdgeS">0.70</b></label>
          <input type="range" id="sEdgeS" min="0.40" max="1.20" step="0.05" value="0.70">
        </div>
        <div class="ctrl-item">
          <label><span>Góc Nắm tay max (°)</span><b id="vFist">108</b></label>
          <input type="range" id="sFist" min="88" max="124" step="1" value="108">
        </div>
        <div class="ctrl-item" style="grid-column: span 2; display:flex; align-items:center; gap:8px;">
          <span style="color:#94a3b8;white-space:nowrap">Phơi sáng Webcam:</span>
          <button class="btn" id="btnExpAuto">Auto</button>
          <input type="range" id="sExp" min="-9" max="-2" step="1" value="-5" style="flex:1">
          <b id="vExp" style="width:40px;text-align:right">Auto</b>
        </div>
      </div>

      <div class="rec-bar">
        <button class="btn btn-rec" id="btnRec">● Ghi JSONL</button>
        <span style="color:#94a3b8">Phím 0-3:</span>
        <button class="btn btn-gt active" data-gt="FREE">0:Tự do</button>
        <button class="btn btn-gt" data-gt="FIVE">1:🖐 Xòe</button>
        <button class="btn btn-gt" data-gt="FIST">2:✊ Nắm</button>
        <button class="btn btn-gt" data-gt="ONE">3:☝️ 1 ngón</button>
      </div>
    </div>

    <!-- RIGHT: DEDICATED FULL-WIDTH ZONE 3 SIMULATOR -->
    <div class="card">
      <div class="z3-stage" id="z3Stage">
        <div class="z3-toolbar">
          <div class="tb-btn" id="tb_youtube">YouTube</div>
          <div class="tb-btn" id="tb_tiktok">TikTok</div>
          <div class="tb-btn" id="tb_google">Google</div>
          <div class="tb-btn" id="tb_media">Media</div>
          <div class="tb-btn" id="tb_back">◁ Back</div>
          <div class="tb-btn" id="tb_mute">♪ Loa</div>
        </div>

        <div class="z3-content" id="z3Content"></div>

        <div class="sleep-veil" id="sleepVeil">
          <h2>💤 Điều khiển Ô 3 đang NGỦ</h2>
          <p>Giơ bàn tay <b>🖐 5 ngón DỰNG THẲNG</b> giữ yên <b>0.4 giây</b> để đánh thức!</p>
          <p style="margin-top:6px;font-size:12px;color:#64748b">(Tự ngủ sau 15 giây không có cử chỉ hay chuyển động con trỏ)</p>
        </div>

        <div id="airCursor">
          <svg id="holdSvg" viewBox="0 0 48 48">
            <circle cx="24" cy="24" r="20" fill="none" stroke="rgba(255,255,255,0.16)" stroke-width="3.5"/>
            <circle id="holdArc" cx="24" cy="24" r="20" fill="none" stroke="#34d399" stroke-width="3.5"
                    stroke-dasharray="125.6" stroke-dashoffset="125.6" stroke-linecap="round"/>
          </svg>
          <span id="cursorLabel">🖐</span>
        </div>
        <div id="toastBanner"></div>
      </div>

      <div class="bottom-panels">
        <div class="card" style="padding:10px">
          <div class="z-title">✦ NÂNG CẤP v2.6 — SIÊU NHẠY &amp; CHỐNG HỤT KHUNG CAMERA NHỎ</div>
          <div class="guide">
            • <b>Bỏ hẳn 👍 ngón cái:</b> Chỉ còn <b>🖐 Xòe ↔ ✊ Nắm</b> (không bao giờ nhầm nắm tay thành ngón cái!)<br>
            • <b>Đợi mở tay giảm xuống 60 ms (~2 khung):</b> Nắm nhanh ăn ngay tức thì, vẫn chặn nắm từ ngoài khung vào<br>
            • <b>Giữ nguyên ✊ kéo liên tục:</b> Kéo dọc mỗi <b>0.55 S</b> nhảy thêm 1 video TikTok/Shorts/Media (hoặc kéo ngược lại không cần bung tay!)<br>
            • <b>Đoán hướng khi chạm/văng khỏi mép box camera:</b><br>
            &nbsp;&nbsp;– <b>Giữ ✊ chạm mép trên/dưới:</b> Tự lướt tiếp mỗi <b>0.70 s</b> (TikTok/Shorts) hoặc tự cuộn mượt (YT/Google) cho tới khi bung tay<br>
            &nbsp;&nbsp;– <b>Kéo mạnh văng hẳn khỏi khung camera:</b> Tự đoán đúng hướng vừa văng ra (trên/dưới/trái/phải) làm nốt 1 bước rồi dừng sạch!
          </div>
        </div>
        <div class="card" style="padding:10px">
          <div class="z-title">✦ NHẬT KÝ SỰ KIỆN REALTIME</div>
          <div class="log-box" id="logBox"></div>
        </div>
      </div>
    </div>
  </div>

<script>
  let lastSeq = 0, toastTimer = null, isRecording = false, curAwake = false, curInvert = false;

  function showToast(txt) {
    const el = document.getElementById('toastBanner');
    el.textContent = txt; el.style.display = 'block';
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { el.style.display = 'none'; }, 1200);
  }

  function sendTune() {
    const p = new URLSearchParams({
      vert_s: document.getElementById('sVertS').value,
      horiz_s: document.getElementById('sHorizS').value,
      edge_s: document.getElementById('sEdgeS').value,
      fist: document.getElementById('sFist').value,
    });
    document.getElementById('vVertS').textContent = p.get('vert_s');
    document.getElementById('vHorizS').textContent = p.get('horiz_s');
    document.getElementById('vEdgeS').textContent = p.get('edge_s');
    document.getElementById('vFist').textContent = p.get('fist');
    fetch('/tune?' + p.toString());
  }
  ['sVertS','sHorizS','sEdgeS','sFist'].forEach(id => document.getElementById(id).addEventListener('input', sendTune));

  document.getElementById('btnExpAuto').onclick = () => {
    document.getElementById('vExp').textContent = 'Auto';
    fetch('/exposure?mode=auto');
  };
  document.getElementById('sExp').addEventListener('input', (e) => {
    document.getElementById('vExp').textContent = e.target.value;
    fetch('/exposure?mode=manual&val=' + e.target.value);
  });
  document.getElementById('btnToggleAwake').onclick = () => {
    fetch('/wake?state=' + (curAwake ? '0' : '1'));
  };
  document.getElementById('btnInvert').onclick = () => {
    fetch('/tune?invert=' + (curInvert ? '0' : '1'));
  };

  function setGt(lbl) {
    document.querySelectorAll('.btn-gt').forEach(b => b.classList.toggle('active', b.dataset.gt === lbl));
    fetch('/gt?label=' + encodeURIComponent(lbl));
  }
  document.querySelectorAll('.btn-gt').forEach(b => b.onclick = () => setGt(b.dataset.gt));
  window.addEventListener('keydown', (e) => {
    const map = {'0':'FREE','1':'FIVE','2':'FIST','3':'ONE'};
    if (map[e.key]) setGt(map[e.key]);
  });
  document.getElementById('btnRec').onclick = async () => {
    const r = await (await fetch(isRecording ? '/rec/stop' : '/rec/start')).json();
    isRecording = !isRecording;
    const b = document.getElementById('btnRec');
    b.classList.toggle('active', isRecording);
    b.textContent = isRecording ? '■ Dừng ghi' : '● Ghi JSONL';
    if (!isRecording && r.frames) showToast(`Đã lưu ${r.frames} khung JSONL`);
  };

  function renderZone3Body(z3, cx, cy, showHover, inv) {
    const box = document.getElementById('z3Content');
    const playPill = `<span class="pill ${z3.playing ? 'on' : 'off'}">${z3.playing ? '▶ ĐANG PHÁT' : '❚❚ ĐÃ DỪNG'}</span>`;
    const mutePill = `<span class="pill ${z3.muted ? 'off' : 'info'}">${z3.muted ? '🔇 ĐANG TẮT TIẾNG' : '🔊 ĐANG BẬT TIẾNG'}</span>`;
    const dirTxt = inv ? 'Kéo Xuống = Tiếp' : 'Kéo Lên = Tiếp';

    if (z3.tab === 'tiktok') {
      box.innerHTML = `<div class="hero-box">
        <div class="hero-big">TikTok Video #${z3.tiktok_idx}</div>
        <div class="hero-sub">✊ Nắm–bung nhanh = Dừng/Phát &nbsp;•&nbsp; ✊ Giữ kéo dọc liên tục (${dirTxt}) = Lướt video<br>✊ Chạm mép trên/dưới hoặc văng khỏi khung = Tự đoán tiếp &nbsp;•&nbsp; ✊ Kéo ngang = Đổi tab</div>
        <div class="pill-row">${playPill}${mutePill}</div>
      </div>`;
    } else if (z3.tab === 'youtube') {
      if (z3.yt_mode === 'shorts') {
        box.innerHTML = `<div class="hero-box" style="border-color:#ec4899">
          <div class="hero-big" style="color:#f9a8d4">YouTube Shorts #${z3.yt_shorts_idx}</div>
          <div class="hero-sub">URL: /shorts/${z3.yt_shorts_idx} — ✊ Nắm–bung = Dừng/Phát • ✊ Giữ kéo dọc liên tục (${dirTxt})<br>Đưa tay lên thanh trên cùng để bấm ◁ Back thoát Shorts</div>
          <div class="pill-row">${playPill}${mutePill}</div>
        </div>`;
      } else if (z3.yt_mode === 'video') {
        box.innerHTML = `<div class="hero-box">
          <div class="hero-big">▶ ${z3.yt_video_title}</div>
          <div class="hero-sub">Scroll: ${z3.yt_scroll_y}px • ✊ Nắm–bung = Dừng/Phát • ✊ Kéo dọc (+ giữ mép tự cuộn) • Trỏ ◁ = Quay lại</div>
          <div class="pill-row">${playPill}${mutePill}</div>
        </div>`;
      } else {
        const h0 = showHover && cy >= 0.14 && cy < 0.44;
        const h1 = showHover && cy >= 0.44 && cy < 0.72;
        const h2 = showHover && cy >= 0.72;
        box.innerHTML = `<div class="card-list">
          <div class="mock-card shorts-card ${h0?'hovered':''}">
            <div><h3>▶ YouTube Shorts (Trỏ &amp; ✊ Nắm–bung nhanh để mở)</h3><span>Vào /shorts/ sẽ kéo dọc liên tục &amp; đoán mép giống TikTok!</span></div>
            <span class="pill info">SHORTS</span>
          </div>
          <div class="mock-card ${h1?'hovered':''}">
            <div><h3>🎬 Video YouTube #1 — Review &amp; Gameplay</h3><span>✊ Nắm–bung = Mở • ✊ Kéo dọc (+ giữ mép tự cuộn: ${z3.yt_scroll_y}px)</span></div>
            <span class="pill info">VIDEO</span>
          </div>
          <div class="mock-card ${h2?'hovered':''}">
            <div><h3>🎵 Video YouTube #2 — Nhạc Chill Lofi</h3><span>✊ Kéo ngang Trái/Phải = Đổi tab 4 trang</span></div>
            <span class="pill info">VIDEO</span>
          </div>
        </div>`;
      }
    } else if (z3.tab === 'google') {
      if (z3.google_page === 'article') {
        box.innerHTML = `<div class="hero-box">
          <div class="hero-big">🌐 ${z3.google_title}</div>
          <div class="hero-sub">Scroll: ${z3.google_scroll_y}px • ✊ Kéo dọc (+ giữ mép tự cuộn) • ✊ Kéo ngang = Đổi tab • Trỏ ◁ + ✊ = Quay lại</div>
          <div class="pill-row"><span class="pill info">✊ Kéo dọc + Mép tự cuộn</span></div>
        </div>`;
      } else {
        const g0 = showHover && cy >= 0.14 && cy < 0.46;
        const g1 = showHover && cy >= 0.46 && cy < 0.72;
        const g2 = showHover && cy >= 0.72;
        box.innerHTML = `<div class="card-list">
          <div class="mock-card ${g0?'hovered':''}">
            <div><h3>🔍 Kết quả Google #1 — Tin công nghệ</h3><span>✊ Nắm–bung = Mở bài • ✊ Kéo dọc = Cuộn (${z3.google_scroll_y}px)</span></div>
            <span class="pill info">WEB</span>
          </div>
          <div class="mock-card ${g1?'hovered':''}">
            <div><h3>🔍 Kết quả Google #2 — Tài liệu lập trình</h3><span>Trỏ vào &amp; ✊ Nắm–bung để mở link</span></div>
            <span class="pill info">WEB</span>
          </div>
          <div class="mock-card ${g2?'hovered':''}">
            <div><h3>🔍 Kết quả Google #3 — Thời tiết hôm nay</h3><span>✊ Kéo ngang Trái/Phải để đổi tab</span></div>
            <span class="pill info">WEB</span>
          </div>
        </div>`;
      }
    } else {
      box.innerHTML = `<div class="hero-box">
        <div class="hero-big">🎧 Media Deck — Bài #${z3.media_idx}</div>
        <div class="hero-sub">✊ Nắm–bung nhanh = Dừng/Phát • ✊ Giữ kéo dọc liên tục (${dirTxt}) = Đổi bài • ✊ Kéo ngang = Đổi tab</div>
        <div class="pill-row">${playPill}${mutePill}</div>
      </div>`;
    }
  }

  const es = new EventSource('/events');
  es.onmessage = (e) => {
    const d = JSON.parse(e.data);
    curAwake = !!d.awake;
    curInvert = !!d.invert_vertical;
    const hdrAwake = document.getElementById('hdrAwake');
    hdrAwake.className = 'badge ' + (curAwake ? 'awake' : 'sleep');
    hdrAwake.textContent = curAwake ? `⚡ ĐANG THỨC (ngủ sau ${d.sleep_in_s.toFixed(0)}s)` : '💤 ĐANG NGỦ (giơ 🖐 đứng 0.4s)';
    document.getElementById('hdrAxis').textContent = 'Owner: ' + d.owner + (d.locked_axis ? (' [' + d.locked_axis + ']') : '');
    const bInv = document.getElementById('btnInvert');
    bInv.classList.toggle('on', curInvert);
    bInv.textContent = curInvert ? '↕ Kéo Xuống = Next (Đảo)' : '↕ Kéo Lên = Next';

    document.getElementById('stPose').textContent = d.pose;
    document.getElementById('stOpen').textContent = d.open_ready ? 'Sẵn sàng' : 'Chưa';
    document.getElementById('stAvg').textContent = (d.avg_ang || 0).toFixed(0) + '°';
    document.getElementById('stEdge').textContent = d.edge_dir < 0 ? '▲ Mép trên' : (d.edge_dir > 0 ? '▼ Mép dưới' : 'Trong');
    document.getElementById('stMs').textContent = (d.infer_ms || 0).toFixed(1) + ' ms (' + (d.fps || 0).toFixed(0) + ' FPS)';

    const stage = document.getElementById('z3Stage');
    stage.classList.toggle('awake-glow', curAwake);
    document.getElementById('sleepVeil').style.display = curAwake ? 'none' : 'flex';

    const z3 = d.zone3;
    const cx = d.cursor[0], cy = d.cursor[1];
    const showHover = !!d.show_cursor && curAwake;
    ['youtube','tiktok','google','media'].forEach((tb, idx) => {
      const el = document.getElementById('tb_' + tb);
      el.classList.toggle('active', z3.tab === tb);
      el.classList.toggle('hover', showHover && cy < 0.14 && cx < 0.72 && Math.min(3, Math.floor((cx / 0.72) * 4)) === idx);
    });
    const bBack = document.getElementById('tb_back');
    bBack.classList.toggle('hover', showHover && cy < 0.14 && cx >= 0.72 && cx < 0.86);
    const bMute = document.getElementById('tb_mute');
    bMute.classList.toggle('hover', showHover && cy < 0.14 && cx >= 0.86);
    bMute.classList.toggle('muted', z3.muted);
    bMute.textContent = z3.muted ? '🔇 Tắt' : '♪ Loa';

    renderZone3Body(z3, cx, cy, showHover, curInvert);

    const cur = document.getElementById('airCursor');
    if (d.show_cursor) {
      cur.style.display = 'block';
      cur.style.left = (cx * 100) + '%';
      cur.style.top = (cy * 100) + '%';
      cur.classList.toggle('grabbing', d.fist_active);
      const lbl = document.getElementById('cursorLabel');
      const hk = d.hold_kind || '';
      if (!curAwake) lbl.textContent = `⚡ Wake ${d.hold_pct}%`;
      else if (hk === 'EDGE_UP') lbl.textContent = '✊ Mép trên ▲';
      else if (hk === 'EDGE_DOWN') lbl.textContent = '✊ Mép dưới ▼';
      else if (hk === 'SCROLL') lbl.textContent = '✊ Cuộn web';
      else if (hk === 'DRAG_H' || hk === 'TAB_DONE') lbl.textContent = '✊ Kéo ngang đổi tab';
      else if (hk === 'DRAG_V') lbl.textContent = '✊ Kéo dọc liên tục';
      else if (d.fist_active) lbl.textContent = '✊ Chạm';
      else lbl.textContent = d.pose === 'ONE' ? '☝️' : '🖐';

      const svg = document.getElementById('holdSvg'), arc = document.getElementById('holdArc');
      if (d.hold_pct > 5) {
        svg.style.display = 'block';
        arc.style.strokeDashoffset = (125.6 * (1 - d.hold_pct / 100)).toFixed(1);
      } else {
        svg.style.display = 'none';
      }
    } else {
      cur.style.display = 'none';
    }

    if (d.recent_events && d.recent_events.length) {
      const latest = d.recent_events[d.recent_events.length - 1];
      if (latest.seq > lastSeq) {
        for (const ev of d.recent_events) {
          if (ev.seq > lastSeq && ev.label) showToast(ev.label);
        }
        lastSeq = latest.seq;
      }
      document.getElementById('logBox').innerHTML = d.recent_events.slice().reverse().map(ev =>
        `<div class="log-line"><span class="t">${ev.ts}</span>${ev.label || ev.type}</div>`
      ).join('');
    }
  };
</script>
</body>
</html>
"""


def make_handler(pipeline: WebcamPipeline):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format, *args):
            return

        def do_GET(self):
            parsed = urlparse(self.path)
            if parsed.path == "/":
                body = HTML_PAGE.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return

            if parsed.path == "/tune":
                q = parse_qs(parsed.query)
                with pipeline.lock:
                    if "vert_s" in q:
                        pipeline.cfg.drag_vert_step_s = float(q["vert_s"][0])
                    if "horiz_s" in q:
                        pipeline.cfg.drag_horiz_tab_s = float(q["horiz_s"][0])
                    if "edge_s" in q:
                        pipeline.cfg.edge_repeat_sec = float(q["edge_s"][0])
                    if "fist" in q:
                        pipeline.thresh.fist_engage_max = float(q["fist"][0])
                        pipeline.thresh.fist_release_min = min(138.0, pipeline.thresh.fist_engage_max + 18.0)
                    if "invert" in q:
                        pipeline.cfg.invert_vertical = (q["invert"][0] == "1")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"ok":true}')
                return

            if parsed.path == "/wake":
                q = parse_qs(parsed.query)
                want = q.get("state", ["1"])[0] == "1"
                with pipeline.lock:
                    pipeline.sm.set_awake(want, time.monotonic())
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"ok":true}')
                return

            if parsed.path == "/exposure":
                q = parse_qs(parsed.query)
                mode = q.get("mode", ["auto"])[0]
                val = float(q.get("val", ["-5"])[0])
                pipeline.pending_exposure_cmd = (mode, val)
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"ok":true}')
                return

            if parsed.path == "/gt":
                q = parse_qs(parsed.query)
                with pipeline.lock:
                    pipeline.gt_label = q.get("label", ["FREE"])[0]
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"ok":true}')
                return

            if parsed.path == "/rec/start":
                path = pipeline.start_recording()
                body = json.dumps({"ok": True, "path": path}).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(body)
                return

            if parsed.path == "/rec/stop":
                res = pipeline.stop_recording()
                body = json.dumps({"ok": True, **res}).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(body)
                return

            if parsed.path == "/video":
                self.send_response(200)
                self.send_header("Content-Type", "multipart/x-mixed-replace; boundary=frame")
                self.send_header("Cache-Control", "no-cache")
                self.end_headers()
                try:
                    while pipeline.running:
                        with pipeline.lock:
                            jpg = pipeline.latest_jpeg
                        if jpg:
                            self.wfile.write(
                                b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: "
                                + str(len(jpg)).encode("ascii")
                                + b"\r\n\r\n"
                                + jpg
                                + b"\r\n"
                            )
                        time.sleep(0.033)
                except Exception:
                    pass
                return

            if parsed.path == "/events":
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream; charset=utf-8")
                self.send_header("Cache-Control", "no-cache")
                self.end_headers()
                try:
                    while pipeline.running:
                        with pipeline.lock:
                            payload = json.dumps(pipeline.latest_state, ensure_ascii=False)
                        self.wfile.write(f"data: {payload}\n\n".encode("utf-8"))
                        self.wfile.flush()
                        time.sleep(0.033)
                except Exception:
                    pass
                return

            self.send_response(404)
            self.end_headers()

    return Handler


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=8769)
    parser.add_argument("--cam", type=int, default=0)
    parser.add_argument(
        "--model",
        default=str(Path(__file__).resolve().parent.parent / "data" / "hand_landmarker.task"),
    )
    args = parser.parse_args()

    model_path = Path(args.model)
    if not model_path.is_file():
        print(f"ERROR: Missing model at {model_path}", flush=True)
        sys.exit(1)

    pipeline = WebcamPipeline(model_path, cam_index=args.cam)
    pipeline.start()

    server = ThreadingHTTPServer(("127.0.0.1", args.port), make_handler(pipeline))
    print(f"Zone-3 Hand Control v2.6 Tester listening on http://127.0.0.1:{args.port}/", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        pipeline.stop()
        server.server_close()


if __name__ == "__main__":
    main()
