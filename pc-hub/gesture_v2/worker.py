#!/usr/bin/env python3
"""
Production Headless Hand Gesture v2.7 Worker for pc-hub.exe (Zone 3 Only).
Supports BOTH:
  - --source phone_stdin (DEFAULT): receives raw binary-framed JPEG frames from SM-G5700
    over USB WebSocket -> Rust stdin pipe (0% phone AI load, adaptive 4 FPS sleep / 15 FPS awake).
  - --source pc_webcam   (FALLBACK): reads PC webcam via OpenCV DirectShow.

Binary stdin packet protocol (from Rust pc-hub.exe, used in BOTH modes):
  [u32_le payload_len][u8 msg_type][payload_bytes...]
    msg_type == 0: Phone camera frame: [u8 orient_code][jpeg_bytes...]
    msg_type == 1: UTF-8 JSON control:
      {"cmd":"context","tab":"youtube"|"tiktok"|"google"|"media","yt_shorts":false}
      {"cmd":"config","invert_vertical":false}
      {"cmd":"wake","state":true}
      {"cmd":"dump_frame","path":".../last_phone_frame.jpg"}
      {"cmd":"quit"}
    payload_len == 0: Graceful exit

NDJSON stdout messages (to Rust pc-hub.exe -> KVM :8766 -> Android HandOverlayView & PhoneCameraStreamer):
  {"ready":true,"version":"2.7","source":"phone_cam"|"pc_webcam"}
  {"kind":"cam_fps","fps":15|4}
  {"kind":"stats","fps":14.2,"frames_rx":120,"infer_ms":8.5,"source":"phone_cam"}
  {"kind":"cursor","show":true,"nx":0.5,"ny":0.5,"fist":false,"axis":"","awake":true,"hold_pct":0,"edge":0}
  {"kind":"event","type":"...", ...}
  {"kind":"dumped","path":"...","w":320,"h":240,"orient":13}
"""

import argparse
import json
import os
import struct
import sys
import threading
import time
from pathlib import Path
from typing import Optional, Tuple

if sys.platform == "win32":
    try:
        import msvcrt
        msvcrt.setmode(sys.stdin.fileno(), os.O_BINARY)
    except Exception:
        pass
    try:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass

import cv2
import mediapipe as mp
import numpy as np
from mediapipe.tasks import python as mp_python
from mediapipe.tasks.python import vision

sys.path.insert(0, str(Path(__file__).resolve().parent))
from classifier import ClassifierThresholds, HandFeatureExtractor
from state_machine import GestureConfig, Zone3HandStateMachine

_stdout_lock = threading.Lock()


def emit(obj: dict):
    # Pure ASCII JSON (\uXXXX escapes) -> 100% immune to Windows cp1252 pipe UnicodeEncodeError!
    # Rust serde_json automatically decodes \uXXXX back to full Vietnamese UTF-8 + emoji!
    line = json.dumps(obj, ensure_ascii=True) + "\n"
    with _stdout_lock:
        sys.stdout.write(line)
        sys.stdout.flush()


def orient_front_camera_frame(img: np.ndarray, orient_code: int) -> np.ndarray:
    """
    Corrects Android front camera raw NV21->JPEG frame to match upright mirrored display!
    orient_code = ((sensorOrientation / 90) & 3) << 2 | (displayRotation_0to3)
    For front camera: CW rotation = (sensor_q + display_q) % 4, then horizontal selfie mirror.
    (Verified mathematically equivalent to: rotate CW by sensor_q -> flip(1) -> rotate CCW by display_q,
    with only 0 or 1 rotation instead of 2!)
    """
    s_q = (orient_code >> 2) & 3
    d_q = orient_code & 3
    cw = (s_q + d_q) & 3
    if cw == 1:
        img = cv2.rotate(img, cv2.ROTATE_90_CLOCKWISE)
    elif cw == 2:
        img = cv2.rotate(img, cv2.ROTATE_180)
    elif cw == 3:
        img = cv2.rotate(img, cv2.ROTATE_90_COUNTERCLOCKWISE)
    return cv2.flip(img, 1)


def read_exact(stream, n: int) -> Optional[bytes]:
    buf = bytearray()
    while len(buf) < n:
        chunk = stream.read(n - len(buf))
        if not chunk:
            return None
        buf.extend(chunk)
    return bytes(buf)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", required=True)
    parser.add_argument("--source", choices=["phone_stdin", "pc_webcam"], default="phone_stdin")
    parser.add_argument("--cam", type=int, default=0)
    parser.add_argument("--invert-vertical", action="store_true")
    args = parser.parse_args()

    model_path = Path(args.model)
    if not model_path.is_file():
        emit({"ready": False, "error": f"Missing model: {model_path}"})
        sys.exit(1)

    is_phone = (args.source == "phone_stdin")
    cap = None
    if not is_phone:
        cap = cv2.VideoCapture(args.cam, cv2.CAP_DSHOW)
        if not cap.isOpened():
            cap = cv2.VideoCapture(args.cam)
        if not cap.isOpened():
            emit({"ready": False, "error": f"Cannot open PC webcam #{args.cam}"})
            sys.exit(1)
        cap.set(cv2.CAP_PROP_FRAME_WIDTH, 640)
        cap.set(cv2.CAP_PROP_FRAME_HEIGHT, 480)
        cap.set(cv2.CAP_PROP_FPS, 30)

    opts = vision.HandLandmarkerOptions(
        base_options=mp_python.BaseOptions(model_asset_path=str(model_path)),
        running_mode=vision.RunningMode.VIDEO,
        num_hands=1,
        min_hand_detection_confidence=0.55 if is_phone else 0.60,
        min_hand_presence_confidence=0.50 if is_phone else 0.55,
        min_tracking_confidence=0.50 if is_phone else 0.55,
    )
    landmarker = vision.HandLandmarker.create_from_options(opts)

    cfg = GestureConfig(invert_vertical=bool(args.invert_vertical))
    extractor = HandFeatureExtractor(ClassifierThresholds())
    sm = Zone3HandStateMachine(cfg, start_awake=False, production_mode=True, phone_mode=is_phone)

    state_lock = threading.Lock()
    stop_evt = threading.Event()
    frame_cond = threading.Condition()
    latest_frame: Optional[Tuple[int, bytes, float]] = None
    dump_request_path: Optional[str] = None
    frames_rx_total = 0

    def stdin_binary_loop():
        nonlocal latest_frame, dump_request_path, frames_rx_total
        stream = sys.stdin.buffer
        while not stop_evt.is_set():
            hdr = read_exact(stream, 5)
            if hdr is None:
                break
            length, msg_type = struct.unpack("<IB", hdr)
            if length == 0:
                break
            if length > 2 * 1024 * 1024:
                # Corrupt stream guard
                break
            payload = read_exact(stream, length)
            if payload is None:
                break

            if msg_type == 0:
                # Phone camera JPEG frame: [1B orient_code][JPEG bytes...]
                if len(payload) > 4:
                    orient_code = payload[0]
                    jpeg_bytes = payload[1:]
                    now_rx = time.monotonic()
                    with frame_cond:
                        frames_rx_total += 1
                        latest_frame = (orient_code, jpeg_bytes, now_rx)
                        frame_cond.notify()
            elif msg_type == 1:
                try:
                    msg = json.loads(payload.decode("utf-8", errors="ignore"))
                except Exception:
                    continue
                cmd = msg.get("cmd", "")
                if cmd == "quit":
                    stop_evt.set()
                    with frame_cond:
                        frame_cond.notify_all()
                    return
                with state_lock:
                    if cmd == "context":
                        sm.sync_context(str(msg.get("tab", "youtube")), bool(msg.get("yt_shorts", False)))
                    elif cmd == "config":
                        if "invert_vertical" in msg:
                            sm.cfg.invert_vertical = bool(msg["invert_vertical"])
                    elif cmd == "wake":
                        w_state = bool(msg.get("state", True))
                        sm.set_awake(w_state, time.monotonic())
                        if is_phone:
                            emit({"kind": "cam_fps", "fps": 15 if w_state else 4})
                        emit({
                            "kind": "event",
                            "type": "wake" if w_state else "sleep",
                            "label": "⚡ Đã đánh thức Ô 3!" if w_state else "💤 Đã đưa Ô 3 về ngủ",
                        })
                    elif cmd == "dump_frame":
                        p = str(msg.get("path", "")).strip()
                        if p:
                            dump_request_path = p
        stop_evt.set()
        with frame_cond:
            frame_cond.notify_all()

    threading.Thread(target=stdin_binary_loop, daemon=True, name="GestureV2Stdin").start()

    src_name = "phone_cam" if is_phone else "pc_webcam"
    emit({"ready": True, "version": "2.7", "source": src_name})
    if is_phone:
        emit({"kind": "cam_fps", "fps": 4})

    last_ts_ms = 0
    last_cursor_sig = None
    last_cursor_sent = 0.0
    last_awake_sent = False
    last_stats_ts = time.monotonic()
    stats_frames = 0
    stats_infer_sum = 0.0

    try:
        while not stop_evt.is_set():
            frame_bgr = None
            orient_used = -1

            if is_phone:
                with frame_cond:
                    if latest_frame is None and not stop_evt.is_set():
                        frame_cond.wait(timeout=0.30)
                    item = latest_frame
                    latest_frame = None
                if stop_evt.is_set():
                    break
                if item is None:
                    # Periodic idle tick so 15s auto-sleep still triggers cleanly when stream pauses
                    now_idle = time.monotonic()
                    with state_lock:
                        if sm.awake and sm.last_activity_ts > 0.0 and (now_idle - sm.last_activity_ts) >= sm.cfg.sleep_timeout_sec:
                            snap_idle = sm.update(None, now_idle)
                            for ev in snap_idle["events"]:
                                emit({"kind": "event", **ev})
                            if not sm.awake and last_awake_sent:
                                last_awake_sent = False
                                emit({"kind": "cam_fps", "fps": 4})
                    continue

                orient_code, jpeg_bytes, _rx_ts = item
                orient_used = orient_code
                arr = np.frombuffer(jpeg_bytes, dtype=np.uint8)
                raw_bgr = cv2.imdecode(arr, cv2.IMREAD_COLOR)
                if raw_bgr is None or raw_bgr.size == 0:
                    continue
                frame_bgr = orient_front_camera_frame(raw_bgr, orient_code)
            else:
                ok, frame = cap.read()
                if not ok or frame is None:
                    time.sleep(0.015)
                    continue
                frame_bgr = cv2.flip(frame, 1)

            now = time.monotonic()
            ts_ms = int(now * 1000)
            if ts_ms <= last_ts_ms:
                ts_ms = last_ts_ms + 1
            last_ts_ms = ts_ms

            t_inf0 = time.perf_counter()
            h_in, w_in = frame_bgr.shape[:2]
            if w_in > 384 or h_in > 288:
                proc_bgr = cv2.resize(frame_bgr, (384, 288))
            else:
                proc_bgr = frame_bgr
            rgb = cv2.cvtColor(proc_bgr, cv2.COLOR_BGR2RGB)
            mp_img = mp.Image(image_format=mp.ImageFormat.SRGB, data=rgb)
            res = landmarker.detect_for_video(mp_img, ts_ms)
            infer_ms = (time.perf_counter() - t_inf0) * 1000.0

            lm_2d = res.hand_landmarks[0] if (res.hand_landmarks and len(res.hand_landmarks) > 0) else None
            wlm_3d = res.hand_world_landmarks[0] if (res.hand_world_landmarks and len(res.hand_world_landmarks) > 0) else None

            with state_lock:
                dump_path = dump_request_path
                if dump_path:
                    dump_request_path = None
                if lm_2d is not None:
                    feat = extractor.extract(
                        lm_2d,
                        wlm_3d,
                        fist_currently_held=sm.is_fist_owned(),
                        zoom_currently_held=sm.is_zoom_owned(),
                    )
                else:
                    extractor.reset()
                    feat = None
                snap = sm.update(feat, now)

            if dump_path:
                try:
                    vis = frame_bgr.copy()
                    h_v, w_v = vis.shape[:2]
                    if lm_2d is not None:
                        for pt in lm_2d:
                            cv2.circle(vis, (int(pt.x * w_v), int(pt.y * h_v)), 3, (56, 189, 248), -1)
                    tag = f"orient={orient_used} {w_v}x{h_v} hand={'Y' if lm_2d else 'N'}"
                    cv2.putText(vis, tag, (6, 18), cv2.FONT_HERSHEY_SIMPLEX, 0.45, (0, 255, 180), 1, cv2.LINE_AA)
                    Path(dump_path).parent.mkdir(parents=True, exist_ok=True)
                    cv2.imwrite(dump_path, vis)
                    emit({"kind": "dumped", "path": dump_path, "w": w_v, "h": h_v, "orient": orient_used})
                except Exception as e:
                    emit({"kind": "dumped", "error": str(e)})

            # 1. Dynamic Phone Camera FPS boost/drop on Wake/Sleep transitions!
            cur_awake = bool(snap["awake"])
            if is_phone and cur_awake != last_awake_sent:
                last_awake_sent = cur_awake
                emit({"kind": "cam_fps", "fps": 15 if cur_awake else 4})

            # 2. Emit discrete action events immediately (0 ms delay!)
            for ev in snap["events"]:
                emit({"kind": "event", **ev})

            # 3. Emit throttled cursor/status updates
            show = bool(snap["show_cursor"])
            cx = round(float(snap["cursor"][0]), 3)
            cy = round(float(snap["cursor"][1]), 3)
            sig = (show, cur_awake, bool(snap["fist_active"]), snap["locked_axis"], int(snap["hold_pct"]), int(snap["edge_dir"]))
            min_cursor_dt = 0.045 if is_phone else 0.032
            if (show and (now - last_cursor_sent) >= min_cursor_dt) or (sig != last_cursor_sig):
                last_cursor_sig = sig
                last_cursor_sent = now
                emit({
                    "kind": "cursor",
                    "show": show,
                    "nx": cx,
                    "ny": cy,
                    "fist": bool(snap["fist_active"]),
                    "axis": snap["locked_axis"],
                    "awake": cur_awake,
                    "hold_pct": int(snap["hold_pct"]),
                    "edge": int(snap["edge_dir"]),
                })

            # 4. Periodic live FPS / inference latency stats
            stats_frames += 1
            stats_infer_sum += infer_ms
            dt_stats = now - last_stats_ts
            if dt_stats >= 1.5 or (frames_rx_total == 1 and stats_frames == 1):
                fps_now = stats_frames / max(0.05, dt_stats)
                avg_inf = stats_infer_sum / max(1, stats_frames)
                emit({
                    "kind": "stats",
                    "fps": round(fps_now, 1),
                    "frames_rx": frames_rx_total if is_phone else stats_frames,
                    "infer_ms": round(avg_inf, 1),
                    "source": src_name,
                })
                last_stats_ts = now
                stats_frames = 0
                stats_infer_sum = 0.0
    finally:
        try:
            landmarker.close()
        except Exception:
            pass
        if cap is not None:
            cap.release()


if __name__ == "__main__":
    main()
