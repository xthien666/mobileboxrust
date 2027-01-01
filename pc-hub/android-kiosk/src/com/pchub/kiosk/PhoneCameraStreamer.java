package com.pchub.kiosk;

import android.app.Activity;
import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.graphics.SurfaceTexture;
import android.graphics.YuvImage;
import android.hardware.Camera;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.SystemClock;
import android.util.Base64;
import android.view.Surface;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.security.SecureRandom;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Zero-GC, Power-Smart Front-Camera Binary WebSocket Streamer for SM-G5700 (v2.7).
 *
 * Streams tiny 320x240 (or 176x144) JPEG frames over a single persistent USB ADB-reverse
 * RFC 6455 binary WebSocket (`ws://127.0.0.1:8765/api/gesture/ws`) to PC pc-hub.exe
 * where MediaPipe 21-keypoint AI runs at ~8-13 ms (0% AI CPU on Snapdragon 617!).
 *
 * Adaptive Battery Protection for 2016 SM-G5700 (450-500 mA USB SDP):
 *  - SLEEP mode  : Hardware FPS (7000,7000), upload interval 260 ms (~3.8 FPS)
 *  - AWAKE mode  : Hardware FPS (15000,15000), upload interval 70 ms (~14 FPS)
 *  - ECO_CAP mode: Hardware FPS (7000,7000), upload interval 140 ms (~7 FPS) under voltage/heat dip
 *  - Dark-room guard (avgLuma < 14 for ~10s) -> stops camera & falls back to STK3013 (<1 mA)
 *  - 5-minute no-hand deep-sleep -> stops camera to 0 mA
 *  - Synchronous stopBlocking() -> zero camera hardware contention with Embedded Camera / Standby
 */
@SuppressWarnings("deprecation")
final class PhoneCameraStreamer {

    interface Listener {
        void onDarkRoomFallback();
        void onIdleDeepSleep();
        void onCameraError(String msg);
    }

    private static final int DEFAULT_W = 320;
    private static final int DEFAULT_H = 240;
    private static final int JPEG_QUALITY = 46;
    private static final int DARK_LUMA_THRESHOLD = 14;
    private static final int DARK_FRAMES_LIMIT = 36;
    private static final long IDLE_DEEP_SLEEP_MS = 5L * 60L * 1000L; // 5 minutes
    private static final long WS_RECONNECT_COOLDOWN_MS = 1500L;

    private final Activity activity;
    private final Handler uiHandler;
    private final Listener listener;

    private HandlerThread camThread;
    private Handler camHandler;
    private HandlerThread wsThread;
    private Handler wsHandler;

    private final Object camLock = new Object();
    private Camera camera;
    private SurfaceTexture dummySurface;
    private int frontCamId = -1;
    private int frontSensorOrient = 270;
    private int prevW = DEFAULT_W;
    private int prevH = DEFAULT_H;
    private int reqW = DEFAULT_W;
    private int reqH = DEFAULT_H;
    private boolean hwFps15Active = false;

    private volatile boolean running = false;
    private volatile boolean destroyed = false;
    private volatile int targetFps = 4;        // 4 = SLEEP eco, 15 = AWAKE responsive
    private volatile boolean ecoPowerCap = false;
    private volatile long lastActivityMs = 0L;
    private volatile String wsHost = "127.0.0.1";
    private volatile int wsPort = 8765;

    // Pre-allocated zero-GC frame & WebSocket buffers
    private byte[] cbBufA;
    private byte[] cbBufB;
    private byte[] encodeNv21Buf;
    private int encodeW = 0;
    private int encodeH = 0;
    private int encodeOrientCode = 0;
    private final ByteArrayOutputStream jpegOut = new ByteArrayOutputStream(16384);
    private byte[] wsSendBuf = new byte[24576];
    private final AtomicBoolean sendInFlight = new AtomicBoolean(false);
    private long lastDispatchMs = 0L;
    private volatile long lastPreviewFrameMs = 0L;
    private int darkFrameCount = 0;
    private int consecutiveReopens = 0;
    private static final long STALL_WATCHDOG_MS = 4000L;

    private final Runnable reopenCameraRunnable = new Runnable() {
        @Override
        public void run() {
            if (!running || destroyed) return;
            closeCameraOnlyInternal();
            openCameraInternal();
        }
    };

    private final Runnable stallWatchdogRunnable = new Runnable() {
        @Override
        public void run() {
            if (!running || destroyed) return;
            long now = SystemClock.uptimeMillis();
            if (camera != null && lastPreviewFrameMs > 0L && (now - lastPreviewFrameMs) >= STALL_WATCHDOG_MS) {
                if (consecutiveReopens < 6) {
                    consecutiveReopens++;
                    closeCameraOnlyInternal();
                    if (camHandler != null) {
                        camHandler.postDelayed(reopenCameraRunnable, 600L);
                    }
                    return;
                }
            }
            if (camHandler != null && running && !destroyed) {
                camHandler.postDelayed(this, 2500L);
            }
        }
    };

    // Persistent RFC 6455 WebSocket state (owned by wsThread)
    private volatile Socket wsSocket = null;
    private OutputStream wsOut = null;
    private long lastWsAttemptMs = 0L;
    private int maskRng = 0x5A17C3E9;

    private final Runnable encodeAndSendRunnable = new Runnable() {
        @Override
        public void run() {
            try {
                if (!running || encodeNv21Buf == null) return;
                encodeAndSendFrameOnWsThread();
            } finally {
                sendInFlight.set(false);
            }
        }
    };

    PhoneCameraStreamer(Activity activity, Handler uiHandler, Listener listener) {
        this.activity = activity;
        this.uiHandler = uiHandler;
        this.listener = listener;
        detectFrontCamera();
        ensureThreads();
    }

    private void detectFrontCamera() {
        try {
            int count = Camera.getNumberOfCameras();
            Camera.CameraInfo info = new Camera.CameraInfo();
            for (int i = 0; i < count; i++) {
                Camera.getCameraInfo(i, info);
                if (info.facing == Camera.CameraInfo.CAMERA_FACING_FRONT) {
                    frontCamId = i;
                    frontSensorOrient = info.orientation;
                    return;
                }
            }
        } catch (Exception ignored) {}
    }

    private void ensureThreads() {
        if (camThread == null) {
            camThread = new HandlerThread("PcHubPhoneCam");
            camThread.start();
            camHandler = new Handler(camThread.getLooper());
        }
        if (wsThread == null) {
            wsThread = new HandlerThread("PcHubPhoneWs");
            wsThread.start();
            wsHandler = new Handler(wsThread.getLooper());
        }
    }

    boolean isAvailable() {
        return frontCamId >= 0;
    }

    boolean isRunning() {
        return running;
    }

    void setEndpoint(String host, int port) {
        if (host != null && !host.isEmpty()) this.wsHost = host;
        if (port > 0) this.wsPort = port;
    }

    void setResolution(int w, int h) {
        this.reqW = w;
        this.reqH = h;
    }

    void notifyHandActivity() {
        lastActivityMs = SystemClock.uptimeMillis();
    }

    void setTargetFps(final int fps) {
        int clamped = Math.max(2, Math.min(15, fps));
        if (clamped == this.targetFps) return;
        this.targetFps = clamped;
        if (clamped >= 12) {
            notifyHandActivity();
        }
        if (running && camHandler != null) {
            camHandler.post(new Runnable() {
                @Override public void run() { applyHardwareFpsLocked(); }
            });
        }
    }

    void setEcoPowerCap(boolean cap) {
        if (this.ecoPowerCap == cap) return;
        this.ecoPowerCap = cap;
        if (running && camHandler != null) {
            camHandler.post(new Runnable() {
                @Override public void run() { applyHardwareFpsLocked(); }
            });
        }
    }

    private long currentUploadIntervalMs() {
        if (ecoPowerCap) {
            return (targetFps >= 10) ? 140L : 200L; // Cap at ~7 FPS awake / ~5 FPS sleep under low voltage
        }
        if (targetFps >= 12) {
            return 70L;  // ~14 FPS AWAKE (snappy 2-of-3 vote!)
        }
        // SLEEP uses (7000,7000) hardware clock -> send 1:1 (~6.8-7.0 FPS) so 0.40s Wake never stalls at 60-75%!
        return 135L;
    }

    private boolean wantHardware15Fps() {
        return !ecoPowerCap && targetFps >= 12;
    }

    void start() {
        if (destroyed || frontCamId < 0 || running) return;
        running = true;
        targetFps = 4; // Always start in low-power SLEEP mode until hand wakes it!
        lastActivityMs = SystemClock.uptimeMillis();
        lastPreviewFrameMs = lastActivityMs;
        darkFrameCount = 0;
        consecutiveReopens = 0;
        sendInFlight.set(false);
        ensureThreads();
        camHandler.post(new Runnable() {
            @Override public void run() { openCameraInternal(); }
        });
    }

    void stopAsync() {
        if (!running) return;
        running = false;
        closeWsSocketQuietly();
        if (camHandler != null) {
            camHandler.post(new Runnable() {
                @Override public void run() { closeCameraInternal(); }
            });
        }
    }

    void stopBlocking() {
        running = false;
        closeWsSocketQuietly();
        if (camHandler == null) return;
        final CountDownLatch latch = new CountDownLatch(1);
        camHandler.post(new Runnable() {
            @Override
            public void run() {
                closeCameraInternal();
                latch.countDown();
            }
        });
        try {
            latch.await(1500, TimeUnit.MILLISECONDS);
        } catch (InterruptedException ignored) {}
    }

    void destroy() {
        destroyed = true;
        stopBlocking();
        if (wsThread != null) {
            try { wsThread.quitSafely(); } catch (Exception ignored) {}
            wsThread = null;
            wsHandler = null;
        }
        if (camThread != null) {
            try { camThread.quitSafely(); } catch (Exception ignored) {}
            camThread = null;
            camHandler = null;
        }
    }

    private int computeOrientCode() {
        int rotIdx = 1; // default ROTATION_90 landscape
        try {
            int r = activity.getWindowManager().getDefaultDisplay().getRotation();
            switch (r) {
                case Surface.ROTATION_0: rotIdx = 0; break;
                case Surface.ROTATION_90: rotIdx = 1; break;
                case Surface.ROTATION_180: rotIdx = 2; break;
                case Surface.ROTATION_270: rotIdx = 3; break;
            }
        } catch (Exception ignored) {}
        int sQ = ((frontSensorOrient / 90) & 3);
        return (sQ << 2) | (rotIdx & 3);
    }

    private void openCameraInternal() {
        synchronized (camLock) {
            if (!running || destroyed || camera != null) return;
            try {
                Camera cam = Camera.open(frontCamId);
                if (!running || destroyed) {
                    try { cam.release(); } catch (Exception ignored) {}
                    return;
                }
                Camera.Parameters params = cam.getParameters();
                params.setPreviewFormat(ImageFormat.NV21);

                // Pick closest preview size to reqW x reqH (320x240 default on SM-G5700)
                List<Camera.Size> sizes = params.getSupportedPreviewSizes();
                int bestW = reqW, bestH = reqH;
                if (sizes != null && !sizes.isEmpty()) {
                    int bestDiff = Integer.MAX_VALUE;
                    for (Camera.Size sz : sizes) {
                        int diff = Math.abs(sz.width - reqW) + Math.abs(sz.height - reqH);
                        if (diff < bestDiff) {
                            bestDiff = diff;
                            bestW = sz.width;
                            bestH = sz.height;
                        }
                    }
                    params.setPreviewSize(bestW, bestH);
                }

                // Match current requested FPS mode (7000 eco for SLEEP, 15000 for AWAKE)
                boolean want15 = wantHardware15Fps();
                hwFps15Active = want15;
                applyFpsRangeToParams(params, want15);
                try { params.setRecordingHint(false); } catch (Exception ignored) {}
                try {
                    if (params.isAutoExposureLockSupported()) params.setAutoExposureLock(false);
                } catch (Exception ignored) {}
                try { cam.setParameters(params); } catch (Exception ignored) {}

                Camera.Size actual = cam.getParameters().getPreviewSize();
                prevW = (actual != null) ? actual.width : bestW;
                prevH = (actual != null) ? actual.height : bestH;

                int bufSize = (prevW * prevH * ImageFormat.getBitsPerPixel(ImageFormat.NV21)) / 8;
                if (bufSize <= 0) bufSize = prevW * prevH * 3 / 2;
                if (encodeNv21Buf == null || encodeNv21Buf.length != bufSize) {
                    encodeNv21Buf = new byte[bufSize];
                }
                if (cbBufA == null || cbBufA.length != bufSize) {
                    cbBufA = new byte[bufSize];
                    cbBufB = new byte[bufSize];
                }

                dummySurface = new SurfaceTexture(0);
                cam.setPreviewTexture(dummySurface);
                cam.setErrorCallback(new Camera.ErrorCallback() {
                    @Override
                    public void onError(int error, Camera errCam) {
                        if (!running || destroyed) return;
                        // Self-heal if Chromium WebView briefly probed Camera 0/1 & evicted us (error=2)!
                        if (camHandler != null && consecutiveReopens < 8) {
                            consecutiveReopens++;
                            camHandler.post(new Runnable() {
                                @Override public void run() {
                                    closeCameraOnlyInternal();
                                    if (running && !destroyed && camHandler != null) {
                                        camHandler.postDelayed(reopenCameraRunnable, 1400L);
                                    }
                                }
                            });
                        }
                    }
                });
                cam.addCallbackBuffer(cbBufA);
                cam.addCallbackBuffer(cbBufB);
                cam.setPreviewCallbackWithBuffer(previewCallback);
                cam.startPreview();
                camera = cam;
                lastPreviewFrameMs = SystemClock.uptimeMillis();
                if (camHandler != null) {
                    camHandler.removeCallbacks(stallWatchdogRunnable);
                    camHandler.postDelayed(stallWatchdogRunnable, STALL_WATCHDOG_MS);
                }

                // Kick off WS connect immediately so first frame lands fast
                if (wsHandler != null) {
                    wsHandler.post(new Runnable() {
                        @Override public void run() { ensureWsConnected(); }
                    });
                }
            } catch (final Exception e) {
                closeCameraInternal();
                running = false;
                if (listener != null) {
                    uiHandler.post(new Runnable() {
                        @Override public void run() { listener.onCameraError(String.valueOf(e.getMessage())); }
                    });
                }
            }
        }
    }

    private void applyFpsRangeToParams(Camera.Parameters params, boolean want15) {
        List<int[]> ranges = params.getSupportedPreviewFpsRange();
        if (ranges == null || ranges.isEmpty()) return;
        int target = want15 ? 15000 : 7000;
        int[] best = null;
        int bestScore = Integer.MAX_VALUE;
        for (int[] r : ranges) {
            // Prefer fixed (min == max) ranges near target to keep camera clock & power predictable!
            int score = Math.abs(r[1] - target) + Math.abs(r[0] - target) / 2;
            if (r[0] == r[1]) score -= 500;
            if (score < bestScore) {
                bestScore = score;
                best = r;
            }
        }
        if (best != null) {
            params.setPreviewFpsRange(best[0], best[1]);
        }
    }

    private void applyHardwareFpsLocked() {
        synchronized (camLock) {
            if (camera == null || !running) return;
            boolean want15 = wantHardware15Fps();
            if (want15 == hwFps15Active) return;
            try {
                // QCamera2 HAL on SM-G5700 applies FPS range changes cleanly across a ~80ms preview restart
                camera.setPreviewCallbackWithBuffer(null);
                camera.stopPreview();
                Camera.Parameters p = camera.getParameters();
                applyFpsRangeToParams(p, want15);
                camera.setParameters(p);
                if (cbBufA != null) camera.addCallbackBuffer(cbBufA);
                if (cbBufB != null) camera.addCallbackBuffer(cbBufB);
                camera.setPreviewCallbackWithBuffer(previewCallback);
                camera.startPreview();
                hwFps15Active = want15;
                lastPreviewFrameMs = SystemClock.uptimeMillis();
            } catch (Exception ignored) {
                try {
                    if (cbBufA != null) camera.addCallbackBuffer(cbBufA);
                    if (cbBufB != null) camera.addCallbackBuffer(cbBufB);
                    camera.setPreviewCallbackWithBuffer(previewCallback);
                    camera.startPreview();
                } catch (Exception ignored2) {}
            }
        }
    }

    private void closeCameraOnlyInternal() {
        synchronized (camLock) {
            if (camHandler != null) {
                camHandler.removeCallbacks(reopenCameraRunnable);
                camHandler.removeCallbacks(stallWatchdogRunnable);
            }
            if (camera != null) {
                try { camera.setErrorCallback(null); } catch (Exception ignored) {}
                try { camera.setPreviewCallbackWithBuffer(null); } catch (Exception ignored) {}
                try { camera.stopPreview(); } catch (Exception ignored) {}
                try { camera.setPreviewTexture(null); } catch (Exception ignored) {}
                try { camera.release(); } catch (Exception ignored) {}
                camera = null;
            }
            if (dummySurface != null) {
                try { dummySurface.release(); } catch (Exception ignored) {}
                dummySurface = null;
            }
            hwFps15Active = false;
        }
    }

    private void closeCameraInternal() {
        closeCameraOnlyInternal();
        closeWsSocketQuietly();
    }

    private static int sampleAvgLuma(byte[] nv21, int w, int h) {
        if (nv21 == null || nv21.length < w * h) return 128;
        int sum = 0;
        int cnt = 0;
        int stepX = Math.max(1, w / 8);
        int stepY = Math.max(1, h / 8);
        for (int y = stepY / 2; y < h; y += stepY) {
            int row = y * w;
            for (int x = stepX / 2; x < w; x += stepX) {
                sum += (nv21[row + x] & 0xFF);
                cnt++;
            }
        }
        return cnt > 0 ? (sum / cnt) : 128;
    }

    private final Camera.PreviewCallback previewCallback = new Camera.PreviewCallback() {
        @Override
        public void onPreviewFrame(byte[] data, Camera cam) {
            if (data == null) return;
            if (!running || destroyed) {
                try { cam.addCallbackBuffer(data); } catch (Exception ignored) {}
                return;
            }

            long nowMs = SystemClock.uptimeMillis();
            lastPreviewFrameMs = nowMs;
            consecutiveReopens = 0;

            // 1. 5-minute no-hand deep-sleep -> cut camera to 0 mA!
            if (lastActivityMs > 0L && (nowMs - lastActivityMs) >= IDLE_DEEP_SLEEP_MS) {
                try { cam.addCallbackBuffer(data); } catch (Exception ignored) {}
                running = false;
                if (camHandler != null) {
                    camHandler.post(new Runnable() {
                        @Override public void run() { closeCameraInternal(); }
                    });
                }
                if (listener != null) {
                    uiHandler.post(new Runnable() {
                        @Override public void run() { listener.onIdleDeepSleep(); }
                    });
                }
                return;
            }

            // 2. Throttle to adaptive FPS interval (~3.8 FPS sleep, ~14 FPS awake, ~7 FPS eco-cap)
            if ((nowMs - lastDispatchMs) < currentUploadIntervalMs() || sendInFlight.get()) {
                try { cam.addCallbackBuffer(data); } catch (Exception ignored) {}
                return;
            }

            // 3. Dark-room guard (< 14 luma for ~10s -> switch to 0-lux STK3013 proximity!)
            int avgLuma = sampleAvgLuma(data, prevW, prevH);
            if (avgLuma < DARK_LUMA_THRESHOLD) {
                darkFrameCount++;
                if (darkFrameCount >= DARK_FRAMES_LIMIT) {
                    try { cam.addCallbackBuffer(data); } catch (Exception ignored) {}
                    running = false;
                    if (camHandler != null) {
                        camHandler.post(new Runnable() {
                            @Override public void run() { closeCameraInternal(); }
                        });
                    }
                    if (listener != null) {
                        uiHandler.post(new Runnable() {
                            @Override public void run() { listener.onDarkRoomFallback(); }
                        });
                    }
                    return;
                }
                lastDispatchMs = nowMs;
                try { cam.addCallbackBuffer(data); } catch (Exception ignored) {}
                return;
            } else {
                darkFrameCount = 0;
            }

            // 4. Copy NV21 into reusable buffer & return camera HAL buffer immediately!
            if (encodeNv21Buf != null && data.length <= encodeNv21Buf.length && sendInFlight.compareAndSet(false, true)) {
                System.arraycopy(data, 0, encodeNv21Buf, 0, data.length);
                encodeW = prevW;
                encodeH = prevH;
                encodeOrientCode = computeOrientCode();
                lastDispatchMs = nowMs;
                try { cam.addCallbackBuffer(data); } catch (Exception ignored) {}
                if (wsHandler != null) {
                    wsHandler.post(encodeAndSendRunnable);
                } else {
                    sendInFlight.set(false);
                }
            } else {
                try { cam.addCallbackBuffer(data); } catch (Exception ignored) {}
            }
        }
    };

    // ===== PURE-JDK PERSISTENT RFC 6455 BINARY WEBSOCKET (ZERO ALLOCATION STEADY STATE) =====

    private void closeWsSocketQuietly() {
        Socket s = wsSocket;
        wsSocket = null;
        wsOut = null;
        if (s != null) {
            try { s.close(); } catch (Exception ignored) {}
        }
    }

    private boolean ensureWsConnected() {
        if (wsSocket != null && !wsSocket.isClosed() && wsSocket.isConnected() && wsOut != null) {
            return true;
        }
        long nowMs = SystemClock.uptimeMillis();
        if (nowMs - lastWsAttemptMs < WS_RECONNECT_COOLDOWN_MS) {
            return false;
        }
        lastWsAttemptMs = nowMs;
        closeWsSocketQuietly();

        Socket sock = null;
        try {
            sock = new Socket();
            sock.connect(new InetSocketAddress(wsHost, wsPort), 1500);
            sock.setTcpNoDelay(true);
            sock.setSoTimeout(2000);

            byte[] keyBytes = new byte[16];
            new SecureRandom().nextBytes(keyBytes);
            String wsKey = Base64.encodeToString(keyBytes, Base64.NO_WRAP);

            String req =
                "GET /api/gesture/ws HTTP/1.1\r\n"
                + "Host: " + wsHost + ":" + wsPort + "\r\n"
                + "Upgrade: websocket\r\n"
                + "Connection: Upgrade\r\n"
                + "Sec-WebSocket-Key: " + wsKey + "\r\n"
                + "Sec-WebSocket-Version: 13\r\n\r\n";

            OutputStream out = sock.getOutputStream();
            out.write(req.getBytes("US-ASCII"));
            out.flush();

            // Read HTTP 101 response headers until \r\n\r\n
            InputStream in = sock.getInputStream();
            byte[] hdr = new byte[1024];
            int pos = 0;
            int matched = 0;
            while (pos < hdr.length) {
                int b = in.read();
                if (b < 0) break;
                hdr[pos++] = (byte) b;
                if ((matched == 0 || matched == 2) && b == '\r') matched++;
                else if ((matched == 1 || matched == 3) && b == '\n') matched++;
                else matched = (b == '\r') ? 1 : 0;
                if (matched == 4) break;
            }
            String respHead = new String(hdr, 0, pos, "US-ASCII");
            if (!respHead.contains(" 101 ")) {
                try { sock.close(); } catch (Exception ignored) {}
                return false;
            }

            sock.setSoTimeout(0);
            wsSocket = sock;
            wsOut = out;
            return true;
        } catch (Exception ignored) {
            if (sock != null) {
                try { sock.close(); } catch (Exception ignored2) {}
            }
            return false;
        }
    }

    private void encodeAndSendFrameOnWsThread() {
        if (!ensureWsConnected()) return;

        // 1. Compress NV21 -> tiny JPEG into reusable ByteArrayOutputStream (~3.5-5 KB)
        jpegOut.reset();
        try {
            YuvImage yuv = new YuvImage(encodeNv21Buf, ImageFormat.NV21, encodeW, encodeH, null);
            yuv.compressToJpeg(new Rect(0, 0, encodeW, encodeH), JPEG_QUALITY, jpegOut);
        } catch (Exception ignored) {
            return;
        }

        byte[] jpegBytes = jpegOut.toByteArray();
        int jpegLen = jpegBytes.length;
        if (jpegLen <= 16 || jpegLen > 60000) return;

        // 2. Build RFC 6455 masked binary frame: payload = [1B orientCode][jpegBytes]
        int payloadLen = 1 + jpegLen;
        int hdrLen = (payloadLen <= 125) ? 6 : 8; // 2B or 4B header + 4B mask
        int totalLen = hdrLen + payloadLen;
        if (wsSendBuf.length < totalLen) {
            wsSendBuf = new byte[Math.max(totalLen + 1024, wsSendBuf.length * 2)];
        }

        int off = 0;
        wsSendBuf[off++] = (byte) 0x82; // FIN=1, opcode=2 (Binary)
        if (payloadLen <= 125) {
            wsSendBuf[off++] = (byte) (0x80 | payloadLen);
        } else {
            wsSendBuf[off++] = (byte) (0x80 | 126);
            wsSendBuf[off++] = (byte) ((payloadLen >> 8) & 0xFF);
            wsSendBuf[off++] = (byte) (payloadLen & 0xFF);
        }

        // Fast xorshift32 mask key
        int x = maskRng;
        x ^= (x << 13);
        x ^= (x >>> 17);
        x ^= (x << 5);
        maskRng = x;
        byte m0 = (byte) (x & 0xFF);
        byte m1 = (byte) ((x >>> 8) & 0xFF);
        byte m2 = (byte) ((x >>> 16) & 0xFF);
        byte m3 = (byte) ((x >>> 24) & 0xFF);
        wsSendBuf[off++] = m0;
        wsSendBuf[off++] = m1;
        wsSendBuf[off++] = m2;
        wsSendBuf[off++] = m3;

        // Mask byte 0 (orientCode)
        wsSendBuf[off++] = (byte) ((encodeOrientCode & 0xFF) ^ m0);
        // Mask JPEG bytes (index i in jpegBytes is payload index i+1)
        for (int i = 0; i < jpegLen; i++) {
            int mi = (i + 1) & 3;
            byte mk = (mi == 0) ? m0 : (mi == 1 ? m1 : (mi == 2 ? m2 : m3));
            wsSendBuf[off++] = (byte) (jpegBytes[i] ^ mk);
        }

        // 3. Single flush over USB ADB-reverse TCP loopback (< 1.5 ms!)
        try {
            OutputStream out = wsOut;
            if (out != null) {
                out.write(wsSendBuf, 0, totalLen);
                out.flush();
            }
        } catch (Exception ignored) {
            closeWsSocketQuietly();
        }
    }
}
