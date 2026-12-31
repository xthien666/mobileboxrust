package com.pchub.kiosk;

import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Process;

import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;

/**
 * Dual-thread 64KB Jitter Ring-Buffer PCM Audio Engine for TikTok PC -> Phone isolated audio.
 * - PcHubAudioNet (THREAD_PRIORITY_AUDIO): reads 48kHz Stereo 16-bit LE PCM over HTTP stream.
 * - PcHubAudioOut (THREAD_PRIORITY_URGENT_AUDIO): feeds AudioTrack continuously with 2.7ms soft fade-in/out.
 */
final class TikTokAudioEngine {
    private static final int SAMPLE_RATE = 48000;
    private static final int RING_CAP = 65536; // power of 2 & multiple of 4 (~341ms @ 48kHz stereo 16-bit)
    private static final int RING_MASK = RING_CAP - 1;
    private static final int FRAME_BYTES = 3840; // exact 20ms @ 48kHz Stereo 16-bit
    private static final int PREFILL_BYTES = 19200; // 100ms jitter absorption before start/resume

    private volatile int sessionId = 0;
    private volatile boolean running = false;
    private volatile boolean flushRequested = false;
    private volatile HttpURLConnection activeConn = null;
    private volatile AudioTrack activeTrack = null;

    boolean isRunning() {
        return running || activeTrack != null;
    }

    void requestFlush() {
        flushRequested = true;
    }

    // Apply linear soft fade-in or fade-out over Stereo 16-bit LE PCM samples -> ZERO hard clicks/crackles!
    private static void applySoftFadeStereo16(byte[] buf, int offset, int bytes, boolean fadeIn) {
        int frames = Math.min(bytes / 4, 128); // up to 2.67ms ramp @ 48kHz
        if (frames <= 1) return;
        int startFrame = fadeIn ? 0 : ((bytes / 4) - frames);
        for (int f = 0; f < frames; f++) {
            float g = fadeIn ? ((float) f / (float) frames) : ((float) (frames - 1 - f) / (float) frames);
            int idx = offset + (startFrame + f) * 4;
            short l = (short) ((buf[idx] & 0xFF) | (buf[idx + 1] << 8));
            short r = (short) ((buf[idx + 2] & 0xFF) | (buf[idx + 3] << 8));
            short nl = (short) Math.round(l * g);
            short nr = (short) Math.round(r * g);
            buf[idx] = (byte) (nl & 0xFF);
            buf[idx + 1] = (byte) ((nl >> 8) & 0xFF);
            buf[idx + 2] = (byte) (nr & 0xFF);
            buf[idx + 3] = (byte) ((nr >> 8) & 0xFF);
        }
    }

    @SuppressWarnings("deprecation")
    void start(final String primaryUrl, final String fallbackUrl) {
        stop();
        running = true;
        final int mySession = ++sessionId;

        final byte[] ring = new byte[RING_CAP];
        final int[] ringState = new int[] { 0, 0, 0 }; // [0]=head, [1]=tail, [2]=size (always % 4 == 0!)
        final boolean[] runFlag = new boolean[] { true };
        final Object ringLock = new Object();

        Thread netThread = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO);
                } catch (Exception ignored) {}
                byte[] pcm = new byte[4096 + 4];
                boolean useFallback = false;
                boolean hasFallback = fallbackUrl != null && !fallbackUrl.isEmpty();

                while (running && runFlag[0] && sessionId == mySession) {
                    String urlStr = (useFallback && hasFallback) ? fallbackUrl : primaryUrl;
                    HttpURLConnection conn = null;
                    try {
                        conn = (HttpURLConnection) new URL(urlStr).openConnection();
                        activeConn = conn;
                        conn.setConnectTimeout(2500);
                        conn.setReadTimeout(8000);
                        conn.connect();
                        InputStream is = conn.getInputStream();

                        int carry = 0;
                        int n;
                        while (running && runFlag[0] && sessionId == mySession
                               && (n = is.read(pcm, carry, 4096)) > 0) {
                            int total = carry + n;
                            int usable = total & ~3;
                            if (usable > 0) {
                                synchronized (ringLock) {
                                    if (flushRequested) {
                                        flushRequested = false;
                                        ringState[0] = 0;
                                        ringState[1] = 0;
                                        ringState[2] = 0;
                                    }
                                    // Smooth anti-drift ceiling: if >250ms (48KB) queued, trim oldest down to ~115ms (22KB)
                                    int sz = ringState[2];
                                    if (sz + usable > 49152) {
                                        int target = 22528;
                                        int drop = Math.min(sz, Math.max(0, (sz + usable) - target));
                                        drop = drop & ~3;
                                        ringState[0] = (ringState[0] + drop) & RING_MASK;
                                        ringState[2] -= drop;
                                    }
                                    int tail = ringState[1];
                                    int first = Math.min(usable, RING_CAP - tail);
                                    System.arraycopy(pcm, 0, ring, tail, first);
                                    if (usable > first) {
                                        System.arraycopy(pcm, first, ring, 0, usable - first);
                                    }
                                    ringState[1] = (tail + usable) & RING_MASK;
                                    ringState[2] = Math.min(RING_CAP, ringState[2] + usable);
                                    ringLock.notifyAll();
                                }
                            }
                            int rem = total - usable;
                            for (int i = 0; i < rem; i++) pcm[i] = pcm[usable + i];
                            carry = rem;
                        }
                    } catch (Exception ignored) {
                        if (hasFallback) useFallback = !useFallback;
                    } finally {
                        if (conn != null) {
                            try { conn.disconnect(); } catch (Exception ignored) {}
                            if (activeConn == conn) activeConn = null;
                        }
                    }
                    if (running && runFlag[0] && sessionId == mySession) {
                        try { Thread.sleep(350); } catch (InterruptedException ignored) {}
                    }
                }
                synchronized (ringLock) {
                    runFlag[0] = false;
                    ringLock.notifyAll();
                }
            }
        }, "PcHubAudioNet");
        netThread.setDaemon(true);
        netThread.start();

        Thread outThread = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO);
                } catch (Exception ignored) {}
                int minBuf = AudioTrack.getMinBufferSize(
                    SAMPLE_RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT
                );
                int bufSize = Math.max(minBuf * 2, 24576); // ~128ms hardware ring buffer
                bufSize = (bufSize + 3) & ~3;
                byte[] outChunk = new byte[FRAME_BYTES];
                byte[] zeroChunk = new byte[FRAME_BYTES];

                AudioTrack track = null;
                try {
                    track = new AudioTrack(
                        AudioManager.STREAM_MUSIC,
                        SAMPLE_RATE,
                        AudioFormat.CHANNEL_OUT_STEREO,
                        AudioFormat.ENCODING_PCM_16BIT,
                        bufSize,
                        AudioTrack.MODE_STREAM
                    );
                    activeTrack = track;
                    track.play();

                    boolean playing = false;
                    boolean needFadeIn = true;

                    while (running && runFlag[0] && sessionId == mySession) {
                        int got = 0;
                        synchronized (ringLock) {
                            if (flushRequested) {
                                flushRequested = false;
                                ringState[0] = 0;
                                ringState[1] = 0;
                                ringState[2] = 0;
                                playing = false;
                                needFadeIn = true;
                            }
                            if (!playing) {
                                if (ringState[2] < PREFILL_BYTES) {
                                    try { ringLock.wait(20); } catch (InterruptedException ignored) {}
                                }
                                if (ringState[2] >= PREFILL_BYTES) {
                                    playing = true;
                                    needFadeIn = true;
                                }
                            }
                            if (playing && ringState[2] >= FRAME_BYTES) {
                                int head = ringState[0];
                                int first = Math.min(FRAME_BYTES, RING_CAP - head);
                                System.arraycopy(ring, head, outChunk, 0, first);
                                if (FRAME_BYTES > first) {
                                    System.arraycopy(ring, 0, outChunk, first, FRAME_BYTES - first);
                                }
                                ringState[0] = (head + FRAME_BYTES) & RING_MASK;
                                ringState[2] -= FRAME_BYTES;
                                got = FRAME_BYTES;
                            } else if (playing) {
                                try { ringLock.wait(15); } catch (InterruptedException ignored) {}
                                if (ringState[2] >= FRAME_BYTES) {
                                    int head = ringState[0];
                                    int first = Math.min(FRAME_BYTES, RING_CAP - head);
                                    System.arraycopy(ring, head, outChunk, 0, first);
                                    if (FRAME_BYTES > first) {
                                        System.arraycopy(ring, 0, outChunk, first, FRAME_BYTES - first);
                                    }
                                    ringState[0] = (head + FRAME_BYTES) & RING_MASK;
                                    ringState[2] -= FRAME_BYTES;
                                    got = FRAME_BYTES;
                                } else {
                                    int rem = ringState[2] & ~3;
                                    if (rem >= 16) {
                                        int take = Math.min(rem, FRAME_BYTES);
                                        int head = ringState[0];
                                        int first = Math.min(take, RING_CAP - head);
                                        System.arraycopy(ring, head, outChunk, 0, first);
                                        if (take > first) {
                                            System.arraycopy(ring, 0, outChunk, first, take - first);
                                        }
                                        ringState[0] = (head + take) & RING_MASK;
                                        ringState[2] -= take;
                                        applySoftFadeStereo16(outChunk, 0, take, false);
                                        for (int z = take; z < FRAME_BYTES; z++) outChunk[z] = 0;
                                        got = FRAME_BYTES;
                                    }
                                    playing = false;
                                    needFadeIn = true;
                                }
                            }
                        }

                        if (got > 0) {
                            if (needFadeIn) {
                                applySoftFadeStereo16(outChunk, 0, got, true);
                                needFadeIn = false;
                            }
                            track.write(outChunk, 0, got);
                        } else {
                            track.write(zeroChunk, 0, FRAME_BYTES);
                        }
                    }
                } catch (Exception ignored) {
                } finally {
                    if (track != null) {
                        try { track.stop(); } catch (Exception ignored) {}
                        try { track.release(); } catch (Exception ignored) {}
                        if (activeTrack == track) activeTrack = null;
                    }
                }
            }
        }, "PcHubAudioOut");
        outThread.setDaemon(true);
        outThread.start();
    }

    void stop() {
        running = false;
        sessionId++;
        HttpURLConnection ac = activeConn;
        if (ac != null) {
            try { ac.disconnect(); } catch (Exception ignored) {}
            activeConn = null;
        }
        AudioTrack tr = activeTrack;
        if (tr != null) {
            try { tr.pause(); } catch (Exception ignored) {}
            try { tr.flush(); } catch (Exception ignored) {}
            try { tr.stop(); } catch (Exception ignored) {}
            try { tr.release(); } catch (Exception ignored) {}
            activeTrack = null;
        }
    }
}
