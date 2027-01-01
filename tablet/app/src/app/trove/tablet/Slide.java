package app.trove.tablet;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.drawable.Drawable;
import android.view.MotionEvent;
import android.view.View;

/** A wide bar to slide over: how bright, how loud. */
@SuppressLint("ViewConstructor")
final class Slide extends View {
    interface Moved {
        /** From 0 to 1; `done` when the finger leaves. */
        void moved(float to, boolean done);
    }

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path shape = new Path();
    private final Look look;
    private final Drawable[] icons;
    private final Moved moved;
    private float value;
    private float from = -1, began;

    /** With several icons the first is for nothing at all, the others share the rest. */
    Slide(Context c, Look look, String name, float value, Moved moved, int... icons) {
        super(c);
        this.look = look;
        this.moved = moved;
        this.value = value;
        this.icons = new Drawable[icons.length];
        for (int i = 0; i < icons.length; i++) this.icons[i] = c.getDrawable(icons[i]).mutate();
        setContentDescription(name);
    }

    void value(float value) {
        if (from >= 0) return;
        this.value = value;
        invalidate();
    }

    @Override
    protected void onMeasure(int width, int height) {
        setMeasuredDimension(MeasureSpec.getSize(width), Look.dp(50));
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        shape.reset();
        shape.addRoundRect(0, 0, w, h, Look.dp(14), Look.dp(14), Path.Direction.CW);
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                from = event.getX();
                began = value;
                getParent().requestDisallowInterceptTouchEvent(true);
                return true;
            case MotionEvent.ACTION_MOVE:
                value = Math.max(0, Math.min(1, began + (event.getX() - from) / getWidth()));
                moved.moved(value, false);
                invalidate();
                return true;
            case MotionEvent.ACTION_UP:
                // A tap goes straight there.
                if (Math.abs(event.getX() - from) < Look.dp(5)) value = Math.max(0, Math.min(1, event.getX() / getWidth()));
                from = -1;
                moved.moved(value, true);
                invalidate();
                performClick();
                return true;
            case MotionEvent.ACTION_CANCEL:
                from = -1;
                moved.moved(value, true);
                return true;
            default:
                return true;
        }
    }

    @Override
    public boolean performClick() {
        return super.performClick();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        canvas.clipPath(shape);
        canvas.drawColor(look.raised);
        float edge = getWidth() * value;
        paint.setColor(look.dark ? 0xFFEDEDED : look.accent);
        canvas.drawRect(0, 0, edge, getHeight(), paint);
        int size = Look.dp(20), left = Look.dp(16), top = (getHeight() - size) / 2;
        // Sound has fifteen steps: less than half of one is silence.
        Drawable icon = icons[value < 1 / 30f ? 0 : (int) Math.ceil(value * (icons.length - 1))];
        boolean over = edge > left + size / 2f;
        icon.setTint(over ? look.dark ? 0xFF19191B : 0xFFFFFFFF : look.fg);
        icon.setBounds(left, top, left + size, top + size);
        icon.draw(canvas);
    }
}
