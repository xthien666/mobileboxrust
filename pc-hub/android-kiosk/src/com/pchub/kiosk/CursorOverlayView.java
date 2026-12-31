package com.pchub.kiosk;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.view.MotionEvent;
import android.view.View;

/**
 * 60fps Cosmic Pointer Cursor overlay for PC -> Phone KVM virtual mouse.
 */
final class CursorOverlayView extends View {
    float cx = 640f;
    float cy = 360f;
    boolean visible = false;

    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint glowPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path arrowPath = new Path();

    CursorOverlayView(Context ctx) {
        super(ctx);
        fillPaint.setColor(Color.WHITE);
        fillPaint.setStyle(Paint.Style.FILL);

        strokePaint.setColor(Color.parseColor("#040612"));
        strokePaint.setStyle(Paint.Style.STROKE);
        strokePaint.setStrokeWidth(2.6f);
        strokePaint.setStrokeJoin(Paint.Join.ROUND);

        glowPaint.setColor(Color.parseColor("#6638BDF8"));
        glowPaint.setStyle(Paint.Style.STROKE);
        glowPaint.setStrokeWidth(6.5f);
        glowPaint.setStrokeJoin(Paint.Join.ROUND);

        // Crisp pointer arrow (24px tall)
        arrowPath.moveTo(0f, 0f);
        arrowPath.lineTo(0f, 26f);
        arrowPath.lineTo(7f, 20f);
        arrowPath.lineTo(12f, 30f);
        arrowPath.lineTo(16f, 28f);
        arrowPath.lineTo(11f, 18f);
        arrowPath.lineTo(19f, 18f);
        arrowPath.close();
    }

    void setCursor(float x, float y, boolean show) {
        cx = Math.max(0f, Math.min(getWidth() > 0 ? getWidth() - 1 : 1279f, x));
        cy = Math.max(0f, Math.min(getHeight() > 0 ? getHeight() - 1 : 719f, y));
        visible = show;
        invalidate();
    }

    void hideCursor() {
        if (visible) {
            visible = false;
            invalidate();
        }
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (!visible) return;
        canvas.save();
        canvas.translate(cx, cy);
        canvas.drawPath(arrowPath, glowPaint);
        canvas.drawPath(arrowPath, strokePaint);
        canvas.drawPath(arrowPath, fillPaint);
        canvas.restore();
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        return false; // Always pass real touches through!
    }
}
