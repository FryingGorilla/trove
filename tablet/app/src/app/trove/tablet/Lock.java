package app.trove.tablet;

import android.content.Context;
import android.content.res.Configuration;
import android.graphics.Typeface;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.time.LocalDateTime;
import java.time.format.DateTimeFormatter;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** The time, and the pattern that opens Trove. Dark, whatever the page looks like. */
final class Lock extends LinearLayout {
    private static final Look LOOK = Look.DARK;
    private final ExecutorService checking = Executors.newSingleThreadExecutor();
    private final Handler main = new Handler(Looper.getMainLooper());
    private final TextView time, day, hint;
    private final Pattern pattern;
    private final Runnable opened, sleep;
    private final Runnable idle = this::idle;
    private long until;

    /** `opened` after the right pattern; `sleep` when nobody draws one. */
    Lock(Context c, Runnable opened, Runnable sleep) {
        super(c);
        this.opened = opened;
        this.sleep = sleep;
        setBackgroundColor(LOOK.bg);
        setGravity(Gravity.CENTER);
        setClickable(true);

        LinearLayout above = Look.column(c);
        above.setGravity(Gravity.CENTER_HORIZONTAL);
        time = LOOK.text(c, "", 84, LOOK.fg);
        time.setTypeface(Typeface.create("sans-serif-light", Typeface.NORMAL));
        time.setIncludeFontPadding(false);
        time.setFontFeatureSettings("tnum");
        day = LOOK.text(c, "", 17, LOOK.muted);
        hint = LOOK.text(c, "", 15, LOOK.muted);
        hint.setGravity(Gravity.CENTER);
        above.addView(time, Look.tight());
        above.addView(day, Look.below(Look.tight(), 6));
        above.addView(hint, Look.below(Look.tight(), 34));
        pattern = new Pattern(c, this::tried);
        addView(above);
        addView(pattern);
        arrange(getResources().getConfiguration());
        tick();
    }

    @Override
    protected void onConfigurationChanged(Configuration now) {
        super.onConfigurationChanged(now);
        arrange(now);
    }

    /** One under the other, or side by side when the tablet lies on its side. */
    private void arrange(Configuration now) {
        boolean flat = now.screenWidthDp > now.screenHeightDp;
        setOrientation(flat ? HORIZONTAL : VERTICAL);
        LayoutParams first = Look.tight(), second = Look.tight();
        if (flat) second.leftMargin = Look.dp(96);
        else second.topMargin = Look.dp(18);
        getChildAt(0).setLayoutParams(first);
        getChildAt(1).setLayoutParams(second);
    }

    void tick() {
        LocalDateTime now = LocalDateTime.now();
        time.setText(now.format(DateTimeFormatter.ofPattern("HH:mm", Locale.ENGLISH)));
        day.setText(now.format(DateTimeFormatter.ofPattern("EEEE, d MMMM", Locale.ENGLISH)));
    }

    void show() {
        animate().cancel();
        setAlpha(1);
        setVisibility(VISIBLE);
        pattern.setScaleX(1);
        pattern.setScaleY(1);
        pattern.clear();
        say(Key.open(getContext()) ? "" : "Draw your pattern to start");
        tick();
        count();
    }

    /** The screen came on, or went dark. */
    void awake(boolean awake) {
        main.removeCallbacks(idle);
        if (!awake || getVisibility() != VISIBLE) return;
        tick();
        main.postDelayed(idle, 15_000);
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) awake(true);
        return super.dispatchTouchEvent(event);
    }

    private void idle() {
        if (getVisibility() == VISIBLE) sleep.run();
    }

    private void say(String what) {
        hint.setTextColor(LOOK.muted);
        hint.setText(what);
    }

    private void tried(String cells) {
        pattern.rest(true);
        checking.execute(() -> {
            long answer = Key.check(getContext(), cells);
            main.post(() -> answered(answer));
        });
    }

    private void answered(long answer) {
        pattern.rest(false);
        if (answer == Key.RIGHT) {
            main.removeCallbacks(idle);
            say("");
            opened.run();
            pattern.animate().scaleX(1.06f).scaleY(1.06f).setDuration(160);
            animate().alpha(0).setDuration(160).withEndAction(() -> {
                setVisibility(GONE);
                pattern.clear();
                pattern.setScaleX(1);
                pattern.setScaleY(1);
            });
            return;
        }
        pattern.wrong();
        pattern.animate().translationX(Look.dp(9)).setDuration(45).withEndAction(() -> pattern.animate()
                .translationX(-Look.dp(9)).setDuration(80).withEndAction(() -> pattern.animate().translationX(0)
                        .setDuration(60)));
        if (answer > 0) {
            until = System.currentTimeMillis() + answer;
            count();
        } else {
            say("Not that one");
            hint.setTextColor(LOOK.warn);
            main.postDelayed(() -> {
                if ("Not that one".contentEquals(hint.getText())) say("");
            }, 2500);
        }
    }

    /** After too many wrong ones the security chip makes you wait. */
    private void count() {
        long left = until - System.currentTimeMillis();
        pattern.rest(left > 0);
        if (left <= 0) {
            if (until > 0) say("");
            until = 0;
            return;
        }
        say("Too many tries. Wait " + (left + 999) / 1000 + " s");
        main.postDelayed(this::count, 1000 - (999 - left % 1000) % 1000);
    }
}
