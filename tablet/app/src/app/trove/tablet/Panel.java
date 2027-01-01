package app.trove.tablet;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioManager;
import android.net.wifi.WifiManager;
import android.os.BatteryManager;
import android.os.PowerManager;
import android.provider.Settings;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.animation.DecelerateInterpolator;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.time.Duration;

/** What is set on the tablet itself: light, sound, Wi-Fi, off. */
@SuppressLint("ViewConstructor")
final class Panel extends FrameLayout {
    interface Asked {
        void reload();

        void pattern();
    }

    private final Activity activity;
    private final Net net;
    private final Asked asked;
    private Look look = Look.DARK;
    private View card;
    private TextView network;
    private FrameLayout networks;
    private Slide volume;

    Panel(Activity activity, Net net, Asked asked) {
        super(activity);
        this.activity = activity;
        this.net = net;
        this.asked = asked;
        setVisibility(GONE);
        setBackgroundColor(0x66000000);
        setOnClickListener(v -> close());
    }

    void look(Look look) {
        this.look = look;
    }

    boolean isOpen() {
        return getVisibility() == VISIBLE;
    }

    void open() {
        if (isOpen()) return;
        removeAllViews();
        card = card();
        LayoutParams where = new LayoutParams(Math.min(Look.dp(440), getResources().getDisplayMetrics().widthPixels - Look.dp(24)),
                ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        where.topMargin = where.bottomMargin = Look.dp(10);
        addView(card, where);
        setVisibility(VISIBLE);
        setAlpha(0);
        card.setTranslationY(-Look.dp(36));
        animate().alpha(1).setDuration(130).withEndAction(null);
        card.animate().translationY(0).setDuration(220).setInterpolator(new DecelerateInterpolator(2));
    }

    void close() {
        if (!isOpen() || card == null) return;
        card.animate().translationY(-Look.dp(24)).setDuration(130);
        animate().alpha(0).setDuration(130).withEndAction(this::gone);
    }

    /** At once: the screen goes dark. */
    void gone() {
        animate().cancel();
        setVisibility(GONE);
        removeAllViews();
        card = null;
        networks = null;
    }

    private View card() {
        LinearLayout column = Look.column(activity);
        column.setPadding(Look.dp(16), Look.dp(16), Look.dp(16), Look.dp(16));

        LinearLayout head = Look.row(activity);
        head.setPadding(Look.dp(4), 0, Look.dp(4), 0);
        head.addView(look.title(activity, "This tablet", 18), Look.rest());
        head.addView(look.text(activity, battery(), 14, look.muted));
        column.addView(head, Look.wide());

        LinearLayout light = Look.row(activity);
        Slide bright = new Slide(activity, look, "Brightness", brightness(), this::brighten, R.drawable.ic_sun);
        light.addView(bright, Look.rest());
        TextView self = look.title(activity, "Auto", 14);
        self.setGravity(Gravity.CENTER);
        self.setOnClickListener(v -> {
            boolean on = Tablet.setting(activity, Settings.System.SCREEN_BRIGHTNESS_MODE, 0) == 0;
            Tablet.set(activity, Settings.System.SCREEN_BRIGHTNESS_MODE, on ? 1 : 0);
            chip(self, on);
            postDelayed(() -> bright.value(brightness()), 600);
        });
        chip(self, Tablet.setting(activity, Settings.System.SCREEN_BRIGHTNESS_MODE, 0) != 0);
        light.addView(self, Look.after(new LinearLayout.LayoutParams(Look.dp(64), Look.dp(50)), 10));
        column.addView(light, Look.below(Look.wide(), 14));

        AudioManager audio = activity.getSystemService(AudioManager.class);
        int loudest = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC);
        volume = new Slide(activity, look, "Volume", audio.getStreamVolume(AudioManager.STREAM_MUSIC) / (float) loudest,
                (to, done) -> audio.setStreamVolume(AudioManager.STREAM_MUSIC, Math.round(to * loudest), 0),
                R.drawable.ic_volume_x, R.drawable.ic_volume, R.drawable.ic_volume_1, R.drawable.ic_volume_2);
        column.addView(volume, Look.below(Look.wide(), 10));

        column.addView(row(R.drawable.ic_wifi, "Wi-Fi", network = look.text(activity, wifi(), 15, look.muted),
                v -> unfold()), Look.below(Look.wide(), 10));
        networks = new FrameLayout(activity);
        column.addView(networks, Look.wide());

        TextView turning = look.text(activity, "", 15, look.muted);
        turning.setText(turns() ? "On" : "Off");
        column.addView(row(R.drawable.ic_rotate_cw, "Turn with the tablet", turning, v -> {
            turn(!turns());
            turning.setText(turns() ? "On" : "Off");
        }), Look.wide());
        TextView resting = look.text(activity, minutes(rests()), 15, look.muted);
        View times = times(resting);
        column.addView(row(R.drawable.ic_moon, "Screen goes dark after", resting,
                v -> times.setVisibility(times.getVisibility() == GONE ? VISIBLE : GONE)), Look.wide());
        column.addView(times, Look.below(Look.wide(), 4));
        column.addView(row(R.drawable.ic_grip, "New pattern", null, v -> {
            close();
            asked.pattern();
        }), Look.wide());
        column.addView(row(R.drawable.ic_refresh_cw, "Load Trove again", look.text(activity, trove(), 15, look.muted), v -> {
            close();
            asked.reload();
        }), Look.wide());

        LinearLayout last = Look.row(activity);
        last.addView(sure("Turn off", R.drawable.ic_power, () -> Tablet.off(activity)), Look.rest());
        last.addView(sure("Restart", R.drawable.ic_rotate_cw, () -> Tablet.restart(activity)), Look.after(Look.rest(), 10));
        column.addView(last, Look.below(Look.wide(), 12));

        ScrollView whole = new ScrollView(activity);
        whole.setBackground(Look.round(look.surface, 24));
        whole.setClipToOutline(true);
        whole.setElevation(Look.dp(16));
        whole.setVerticalScrollBarEnabled(false);
        whole.addView(column);
        // A touch beside its buttons is not a touch beside the panel.
        whole.setClickable(true);
        return whole;
    }

    private void chip(TextView view, boolean on) {
        view.setTextColor(on ? look.onAccent : look.fg);
        view.setBackground(look.pressed(on ? look.accent : look.raised, 14));
    }

    private View row(int icon, String what, TextView now, OnClickListener click) {
        LinearLayout row = Look.row(activity);
        row.setMinimumHeight(Look.dp(50));
        row.setPadding(Look.dp(14), 0, Look.dp(14), 0);
        row.setBackground(look.pressed(0, 12));
        row.setOnClickListener(click);
        row.addView(look.icon(activity, icon, look.fg, 20));
        row.addView(look.text(activity, what, 16, look.fg), Look.after(Look.rest(), 14));
        if (now != null) {
            now.setSingleLine();
            now.setMaxWidth(Look.dp(180));
            row.addView(now, Look.after(Look.tight(), 12));
        }
        return row;
    }

    // Minutes without a touch until the screen goes dark; 0 is never.
    private static final int[] REST = {1, 2, 5, 15, 0};

    private static String minutes(int after) {
        return after == 0 ? "Never" : after + " min";
    }

    private int rests() {
        int after = Tablet.setting(activity, Settings.System.SCREEN_OFF_TIMEOUT, 120_000);
        return after == Integer.MAX_VALUE ? 0 : after / 60_000;
    }

    private View times(TextView now) {
        LinearLayout times = Look.row(activity);
        times.setPadding(0, 0, 0, Look.dp(8));
        times.setVisibility(GONE);
        for (int after : REST) {
            TextView one = look.title(activity, minutes(after), 14);
            one.setGravity(Gravity.CENTER);
            chip(one, after == rests());
            one.setOnClickListener(v -> {
                Tablet.set(activity, Settings.System.SCREEN_OFF_TIMEOUT, after == 0 ? Integer.MAX_VALUE : after * 60_000);
                for (int i = 0; i < REST.length; i++) chip((TextView) times.getChildAt(i), REST[i] == after);
                now.setText(minutes(after));
            });
            times.addView(one, Look.after(new LinearLayout.LayoutParams(0, Look.dp(44), 1), after == REST[0] ? 0 : 8));
        }
        return times;
    }

    /** A button that asks once more before it acts. */
    private TextView sure(String what, int icon, Runnable then) {
        TextView[] made = new TextView[1];
        made[0] = look.button(activity, what, icon, false, v -> {
            if (made[0].getTag() != null) {
                then.run();
                return;
            }
            made[0].setTag("asked");
            made[0].setText("Tap again");
            made[0].setTextColor(look.warn);
            made[0].postDelayed(() -> {
                made[0].setTag(null);
                made[0].setText(what);
                made[0].setTextColor(look.fg);
            }, 2500);
        });
        made[0].setCompoundDrawablePadding(Look.dp(8));
        return made[0];
    }

    private void unfold() {
        if (networks.getChildCount() > 0) networks.removeAllViews();
        else networks.addView(new Networks(activity, look));
    }

    @SuppressWarnings("deprecation")
    private String wifi() {
        WifiManager wifi = activity.getSystemService(WifiManager.class);
        String name = Networks.name(wifi.getConnectionInfo());
        return name != null ? name : wifi.isWifiEnabled() ? "Not connected" : "Off";
    }

    /** The network changed while this is open. */
    void changed() {
        if (isOpen() && network != null) network.setText(wifi());
    }

    /** The volume keys were pressed: shown here while this is open. */
    boolean louder(float now) {
        if (!isOpen()) return false;
        volume.value(now);
        return true;
    }

    private String trove() {
        return "ready".equals(net.state) ? net.server : "Connecting\u2026";
    }

    private String battery() {
        Intent now = activity.registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        int level = now == null ? 0 : now.getIntExtra(BatteryManager.EXTRA_LEVEL, 0) * 100 / now.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
        if (now != null && now.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0) {
            long full = activity.getSystemService(BatteryManager.class).computeChargeTimeRemaining();
            return level + "%" + (level == 100 ? ", charged" : full > 0 ? ", full in " + span(Duration.ofMillis(full)) : ", charging");
        }
        Duration left = null;
        try {
            left = activity.getSystemService(PowerManager.class).getBatteryDischargePrediction();
        } catch (RuntimeException e) {
            // no guess then
        }
        return level + "%" + (left == null ? "" : ", about " + span(left) + " left");
    }

    private static String span(Duration time) {
        long hours = time.toHours();
        return hours >= 48 ? hours / 24 + " days" : hours >= 3 ? hours + " h" : hours > 0 ? hours + " h " + time.toMinutes() % 60 + " min"
                : Math.max(1, time.toMinutes()) + " min";
    }

    // The eye sees the difference between dim and dimmer better than between
    // bright and brighter: the bar follows the eye. At its very lowest this
    // screen looks switched off, so the bar ends above that.
    private static final float DIMMEST = 5 / 255f;

    private float brightness() {
        float light = Tablet.setting(activity, Settings.System.SCREEN_BRIGHTNESS, 128) / 255f;
        return (float) Math.pow(Math.max(0, (light - DIMMEST) / (1 - DIMMEST)), 1 / 2.2);
    }

    private void brighten(float to, boolean done) {
        float light = DIMMEST + (1 - DIMMEST) * (float) Math.pow(to, 2.2);
        WindowManager.LayoutParams window = activity.getWindow().getAttributes();
        // At once while sliding; kept when the finger leaves.
        window.screenBrightness = done ? WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE : light;
        if (done) Tablet.set(activity, Settings.System.SCREEN_BRIGHTNESS, Math.round(light * 255));
        activity.getWindow().setAttributes(window);
    }

    private boolean turns() {
        return Tablet.setting(activity, Settings.System.ACCELEROMETER_ROTATION, 1) != 0;
    }

    @SuppressWarnings("deprecation")
    private void turn(boolean on) {
        // It stays as it lies now.
        if (!on) Tablet.set(activity, Settings.System.USER_ROTATION, activity.getWindowManager().getDefaultDisplay().getRotation());
        Tablet.set(activity, Settings.System.ACCELEROMETER_ROTATION, on ? 1 : 0);
    }
}
