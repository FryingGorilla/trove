package app.trove.tablet;

import android.annotation.SuppressLint;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.os.BatteryManager;
import android.view.MotionEvent;
import android.view.View;

import java.time.LocalDateTime;
import java.time.format.DateTimeFormatter;
import java.util.Locale;

/** The thin line on top: the time, Wi-Fi and the battery. Pull or tap it for more. */
@SuppressLint("ViewConstructor")
final class Strip extends View {
    static final int HEIGHT = 30;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF box = new RectF();
    private final Runnable open;
    private Look look = Look.DARK;
    private String time = "", day = "";
    private int battery = -1;
    private boolean charging;
    private int wifi = -1; // bars, 0 to 3; -1 without a network
    private float from;

    private final BroadcastReceiver watcher = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent news) {
            if (Intent.ACTION_BATTERY_CHANGED.equals(news.getAction())) charge(news);
            else tick();
        }
    };

    Strip(Context c, Runnable open) {
        super(c);
        this.open = open;
        setContentDescription("Tablet settings");
        setClickable(true);
        setOnClickListener(v -> open.run());
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        IntentFilter what = new IntentFilter(Intent.ACTION_TIME_TICK);
        what.addAction(Intent.ACTION_TIME_CHANGED);
        what.addAction(Intent.ACTION_TIMEZONE_CHANGED);
        what.addAction(Intent.ACTION_BATTERY_CHANGED);
        Intent now = getContext().registerReceiver(watcher, what);
        if (now != null) charge(now);
        tick();
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        getContext().unregisterReceiver(watcher);
    }

    void look(Look look) {
        this.look = look;
        invalidate();
    }

    void wifi(int bars) {
        if (bars == wifi) return;
        wifi = bars;
        invalidate();
    }

    void tick() {
        LocalDateTime now = LocalDateTime.now();
        time = now.format(DateTimeFormatter.ofPattern("HH:mm", Locale.ENGLISH));
        day = now.format(DateTimeFormatter.ofPattern("EEE d MMM", Locale.ENGLISH));
        invalidate();
    }

    private void charge(Intent news) {
        int level = news.getIntExtra(BatteryManager.EXTRA_LEVEL, 0) * 100 / news.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
        boolean plugged = news.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0;
        if (level == battery && plugged == charging) return;
        battery = level;
        charging = plugged;
        invalidate();
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) from = event.getY();
        // Pulled down, as on any tablet.
        if (event.getActionMasked() == MotionEvent.ACTION_MOVE && event.getY() - from > Look.dp(18)) {
            from = Float.MAX_VALUE;
            setPressed(false);
            open.run();
        }
        if (from == Float.MAX_VALUE) return true;
        return super.onTouchEvent(event);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        float middle = getHeight() / 2f, edge = Look.dp(16);
        paint.setStyle(Paint.Style.FILL);
        paint.setTextSize(Look.dp(13));
        paint.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        paint.setFontFeatureSettings("tnum");
        float base = middle - (paint.ascent() + paint.descent()) / 2;
        paint.setTextAlign(Paint.Align.LEFT);
        paint.setColor(look.fg);
        canvas.drawText(time, edge, base, paint);
        float next = edge + paint.measureText(time) + Look.dp(9);
        paint.setColor(look.muted);
        canvas.drawText(day, next, base, paint);

        float x = getWidth() - edge;
        if (battery >= 0) {
            paint.setTextAlign(Paint.Align.RIGHT);
            paint.setColor(battery <= 15 && !charging ? look.warn : look.fg);
            canvas.drawText(battery + "%", x, base, paint);
            x -= paint.measureText(battery + "%") + Look.dp(7);
            x = cell(canvas, x, middle) - Look.dp(11);
        }
        waves(canvas, x, middle);
    }

    /** The battery, filled as far as it is. */
    private float cell(Canvas canvas, float right, float middle) {
        float width = Look.dp(21), height = Look.dp(11), knob = Look.dp(2);
        float left = right - width - knob;
        int color = battery <= 15 && !charging ? look.warn : charging ? 0xFF22C55E : look.fg;
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(Look.dp(1.2f));
        paint.setColor(Look.fade(look.fg, 0.45f));
        box.set(left, middle - height / 2, left + width, middle + height / 2);
        canvas.drawRoundRect(box, Look.dp(3), Look.dp(3), paint);
        paint.setStyle(Paint.Style.FILL);
        box.set(right - knob + Look.dp(0.8f), middle - Look.dp(2), right + Look.dp(0.8f), middle + Look.dp(2));
        canvas.drawRoundRect(box, Look.dp(1), Look.dp(1), paint);
        float inset = Look.dp(2);
        paint.setColor(color);
        box.set(left + inset, middle - height / 2 + inset, left + inset + Math.max(Look.dp(2), (width - 2 * inset) * battery / 100f),
                middle + height / 2 - inset);
        canvas.drawRoundRect(box, Look.dp(1.5f), Look.dp(1.5f), paint);
        return left;
    }

    /** Wi-Fi as a dot and up to three waves; faint ones are missing. */
    private void waves(Canvas canvas, float right, float middle) {
        float size = Look.dp(16), x = right - size / 2, bottom = middle + Look.dp(5);
        paint.setColor(wifi < 0 ? Look.fade(look.fg, 0.3f) : look.fg);
        canvas.drawCircle(x, bottom, Look.dp(1.6f), paint);
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(Look.dp(1.7f));
        paint.setStrokeCap(Paint.Cap.ROUND);
        for (int wave = 1; wave <= 3; wave++) {
            float r = Look.dp(1.2f + 3.3f * wave);
            paint.setColor(Look.fade(look.fg, wifi >= wave ? 1 : 0.25f));
            box.set(x - r, bottom - r, x + r, bottom + r);
            canvas.drawArc(box, 228, 84, false, paint);
        }
        if (wifi < 0) {
            paint.setColor(look.warn);
            canvas.drawLine(x - Look.dp(7), bottom - Look.dp(10), x + Look.dp(6), bottom + Look.dp(1), paint);
        }
    }
}
