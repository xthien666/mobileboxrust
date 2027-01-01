package com.pchub.kiosk;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.view.MotionEvent;
import android.view.View;

/**
 * Isolated 60fps Air-Cursor & Wake/Edge Feedback Overlay for Zone-3 Hand Control v2.6.
 * Drawn strictly inside Zone 3 bounds; never intercepts real finger touches.
 */
final class HandOverlayView extends View {
    private boolean showCursor = false;
    private boolean awake = false;
    private boolean fistActive = false;
    private String lockedAxis = "";
    private int holdPct = 0;
    private int edgeDir = 0;
    private float screenX = 960f;
    private float screenY = 360f;
    private float z3Left = 716f;
    private float z3Top = 0f;
    private float z3Width = 564f;
    private float z3Height = 720f;
    private boolean pcEnabled = true;

    private final Paint ringFill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint ringStroke = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint arcPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint edgePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint pillBg = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint pillText = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint dotPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF arcRect = new RectF();
    private final RectF pillRect = new RectF();
    private final float density;

    HandOverlayView(Context ctx) {
        super(ctx);
        density = ctx.getResources().getDisplayMetrics().density;

        ringFill.setStyle(Paint.Style.FILL);
        ringStroke.setStyle(Paint.Style.STROKE);
        ringStroke.setStrokeWidth(2.6f * density);

        arcPaint.setStyle(Paint.Style.STROKE);
        arcPaint.setStrokeWidth(3.2f * density);
        arcPaint.setStrokeCap(Paint.Cap.ROUND);
        arcPaint.setColor(Color.parseColor("#34D399"));

        edgePaint.setStyle(Paint.Style.FILL);
        edgePaint.setColor(Color.parseColor("#AAEC4899"));

        pillBg.setStyle(Paint.Style.FILL);
        pillBg.setColor(Color.parseColor("#E6070C1C"));

        pillText.setColor(Color.parseColor("#E0F2FE"));
        pillText.setTextSize(10.5f * density);
        pillText.setFakeBoldText(true);

        dotPaint.setStyle(Paint.Style.FILL);
    }

    void setPcEnabled(boolean enabled) {
        pcEnabled = enabled;
        if (!enabled) {
            showCursor = false;
            awake = false;
            fistActive = false;
            holdPct = 0;
            edgeDir = 0;
        }
        invalidate();
    }

    void updateZone3Bounds(float left, float top, float width, float height) {
        if (width > 20f && height > 20f) {
            z3Left = left;
            z3Top = top;
            z3Width = width;
            z3Height = height;
        }
    }

    void updateState(boolean show, float nx, float ny, boolean fist, String axis, boolean isAwake, int pct, int edge) {
        showCursor = show;
        awake = isAwake;
        fistActive = fist;
        lockedAxis = (axis == null || "-".equals(axis)) ? "" : axis;
        holdPct = Math.max(0, Math.min(100, pct));
        edgeDir = edge;
        float clampedX = Math.max(0f, Math.min(1f, nx));
        float clampedY = Math.max(0f, Math.min(1f, ny));
        screenX = z3Left + clampedX * z3Width;
        screenY = z3Top + clampedY * z3Height;
        invalidate();
    }

    void hideAll() {
        showCursor = false;
        fistActive = false;
        holdPct = 0;
        edgeDir = 0;
        lockedAxis = "";
        invalidate();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (!pcEnabled) return;

        // 1. Subtle status dot at bottom-right of Zone 3 (green = AWAKE, indigo = SLEEP)
        dotPaint.setColor(awake ? Color.parseColor("#CC34D399") : Color.parseColor("#66818CF8"));
        canvas.drawCircle(z3Left + z3Width - 10f * density, z3Top + z3Height - 10f * density, 4.2f * density, dotPaint);

        // 2. Top/Bottom edge auto-continue glow strip inside Zone 3
        if (fistActive && edgeDir < 0) {
            canvas.drawRect(z3Left, z3Top + 32f * density, z3Left + z3Width, z3Top + 37f * density, edgePaint);
        } else if (fistActive && edgeDir > 0) {
            canvas.drawRect(z3Left, z3Top + z3Height - 5f * density, z3Left + z3Width, z3Top + z3Height, edgePaint);
        }

        // 3. Wake progress ring centered in Zone 3 if sleeping & waking up
        if (!awake && holdPct > 5) {
            float cx = z3Left + z3Width * 0.5f;
            float cy = z3Top + z3Height * 0.5f;
            float r = 24f * density;
            arcRect.set(cx - r, cy - r, cx + r, cy + r);
            arcPaint.setColor(Color.parseColor("#38BDF8"));
            canvas.drawArc(arcRect, -90f, 360f * (holdPct / 100f), false, arcPaint);
            String txt = "⚡ Đánh thức " + holdPct + "%";
            float tw = pillText.measureText(txt);
            pillRect.set(cx - tw * 0.5f - 10f * density, cy + r + 8f * density, cx + tw * 0.5f + 10f * density, cy + r + 30f * density);
            canvas.drawRoundRect(pillRect, 10f * density, 10f * density, pillBg);
            canvas.drawText(txt, cx - tw * 0.5f, cy + r + 23f * density, pillText);
            return;
        }

        if (!showCursor) return;

        // 4. Air-Cursor circle (blue open / pink shrink on Fist grab / emerald on Caliper Zoom)
        boolean zoomActive = !fistActive && lockedAxis.startsWith("Z");
        float rad = (fistActive ? 8.5f : (zoomActive ? 13.0f : 11.5f)) * density;
        ringFill.setColor(fistActive ? Color.parseColor("#88F472B6") : (zoomActive ? Color.parseColor("#5534D399") : Color.parseColor("#4438BDF8")));
        ringStroke.setColor(fistActive ? Color.parseColor("#F472B6") : (zoomActive ? Color.parseColor("#34D399") : Color.parseColor("#38BDF8")));
        canvas.drawCircle(screenX, screenY, rad, ringFill);
        canvas.drawCircle(screenX, screenY, rad, ringStroke);

        // 5. Compact label pill next to cursor when dragging or zooming
        if ((fistActive && !lockedAxis.isEmpty()) || zoomActive) {
            String lbl;
            if (zoomActive) {
                String zVal = lockedAxis.substring(1);
                boolean canPan = false;
                try { canPan = Float.parseFloat(zVal) > 1.05f; } catch (Exception ignored) {}
                lbl = canPan ? ("🔍 " + zVal + "× ✥") : ("🔍 " + zVal + "×");
            } else {
                lbl = "H".equals(lockedAxis) ? "✊ Đổi tab" : (edgeDir != 0 ? "✊ Tự tiếp" : "✊ Kéo");
            }
            float tw = pillText.measureText(lbl);
            float px = Math.min(z3Left + z3Width - tw - 16f * density, screenX + 14f * density);
            float py = Math.max(z3Top + 36f * density, screenY - 10f * density);
            pillRect.set(px - 6f * density, py - 12f * density, px + tw + 6f * density, py + 5f * density);
            canvas.drawRoundRect(pillRect, 7f * density, 7f * density, pillBg);
            canvas.drawText(lbl, px, py, pillText);
        }
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        return false; // Always pass real touches through!
    }
}
