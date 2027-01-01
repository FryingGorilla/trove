package app.trove.tablet;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.graphics.Insets;
import android.media.AudioManager;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.wifi.WifiManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.Objects;
import java.util.function.Supplier;

/** The only screen there is: Trove, a thin line above it, and what covers both. */
public final class Home extends Activity implements Web.Told, Rest.Told, Panel.Asked {
    private static final ViewGroup.LayoutParams FULL = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.MATCH_PARENT);

    private final Handler main = new Handler(Looper.getMainLooper());
    private Look look = Look.DARK;
    private FrameLayout whole, middle, above;
    private Strip strip;
    private Panel panel;
    private Lock lock;
    private Web web;
    private Net net;
    private View notice, page;
    private String noticed;
    private boolean online, asked, choosing, drawn;
    private Network gate; // a Wi-Fi that wants a sign-in of its own first
    private final long started = SystemClock.elapsedRealtime();
    private long darkened;
    private boolean timedOut; // dark by itself, not by the button
    private TextView volume;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        setShowWhenLocked(true);
        Window window = getWindow();
        window.setDecorFitsSystemWindows(false);
        window.getAttributes().layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;

        whole = new Edges(this);
        LinearLayout column = Look.column(this);
        strip = new Strip(this, () -> {
            if (panel != null) panel.open();
        });
        column.addView(strip, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Look.dp(Strip.HEIGHT)));
        middle = new FrameLayout(this);
        column.addView(middle, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        above = new FrameLayout(this);
        lock = new Lock(this, this::opened, () -> Tablet.sleep(this));
        whole.addView(column, FULL);
        whole.addView(above, FULL);
        whole.addView(lock, FULL);
        whole.setOnApplyWindowInsetsListener((view, insets) -> {
            Insets taken = insets.getInsets(WindowInsets.Type.ime() | WindowInsets.Type.displayCutout());
            column.setPadding(taken.left, taken.top, taken.right, taken.bottom);
            above.setPadding(taken.left, taken.top, taken.right, taken.bottom);
            return WindowInsets.CONSUMED;
        });
        setContentView(whole);
        alone();
        look(true);
        new Rest(this, this);

        if (Key.exists(this)) cover();
        else lock.setVisibility(View.GONE);
        lock.awake(true);
        if (Key.open(this)) begin();
        else {
            registerReceiver(new BroadcastReceiver() {
                @Override
                public void onReceive(Context c, Intent news) {
                    unregisterReceiver(this);
                    begin();
                }
            }, new IntentFilter(Intent.ACTION_USER_UNLOCKED));
        }
    }

    /** No bars of Android's own, should there be any. */
    private void alone() {
        WindowInsetsController bars = getWindow().getInsetsController();
        if (bars == null) return;
        bars.hide(WindowInsets.Type.systemBars());
        bars.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
    }

    /** What is stored can be read: once per start, after the first pattern. */
    private void begin() {
        if (net != null) return;
        if (Key.exists(this) && !drawn && lock.getVisibility() != View.VISIBLE) cover();
        Tablet.settle(this);
        net = new Net(this, this::update);
        web = new Web(this, this);
        middle.addView(web, 0, FULL);
        panel = new Panel(this, net, this);
        panel.look(look);
        whole.addView(panel, whole.indexOfChild(lock), FULL);
        ConnectivityManager networks = getSystemService(ConnectivityManager.class);
        networks.registerDefaultNetworkCallback(new ConnectivityManager.NetworkCallback() {
            @Override
            public void onAvailable(Network network) {
                changed(true);
            }

            @Override
            public void onLost(Network network) {
                changed(false);
            }

            @Override
            public void onLinkPropertiesChanged(Network network, LinkProperties now) {
                net.tell("net");
            }

            @Override
            public void onCapabilitiesChanged(Network network, NetworkCapabilities now) {
                Network shut = now.hasCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL) ? network : null;
                if (Objects.equals(shut, gate)) {
                    signal();
                    return;
                }
                gate = shut;
                if (shut == null) notice(null);
                update();
            }
        }, main);
        update();
        // Known from last time: loaded at once, while the connection is made.
        if (Store.is(this, "found")) openTrove();
        main.postDelayed(this::update, 6000);
    }

    private void changed(boolean now) {
        online = now;
        if (!now) gate = null;
        net.tell("net");
        update();
    }

    @SuppressWarnings("deprecation")
    private void signal() {
        WifiManager wifi = getSystemService(WifiManager.class);
        strip.wifi(online ? Networks.bars(wifi.getConnectionInfo().getRssi()) : -1);
    }

    private void openTrove() {
        if (asked) return;
        asked = true;
        web.open();
    }

    /** What is between the tablet and Trove, if anything is. */
    private void update() {
        signal();
        panel.changed();
        if (gate != null) {
            say("gate", () -> Setup.page(this, look, R.drawable.ic_wifi, "This Wi-Fi asks for a sign-in",
                    "Its own page opens; afterwards Trove comes back by itself.",
                    look.button(this, "Open its page", 0, true, v -> Tablet.gate(this, gate))));
            return;
        }
        switch (net.state) {
            case "login":
                say("login " + net.url, () -> Setup.page(this, look, R.drawable.ic_tablet, "Let this tablet in",
                        "Scan this with your phone, or open the address on a computer, and sign in to Tailscale.",
                        Setup.code(this, net.qr, net.url, look)));
                return;
            case "approve":
                say("approve", () -> Setup.page(this, look, R.drawable.ic_tablet, "Almost in",
                        "Your tailnet asks for approval of new machines: approve this one in Tailscale's admin page.", null));
                return;
            case "ready":
                Store.set(this, "found", true);
                openTrove();
                break;
            case "missing":
                say("missing", () -> Setup.page(this, look, R.drawable.ic_wifi_off, "No Trove in sight",
                        "This tablet is in your tailnet, but no machine there answers as Trove. It keeps looking.", null));
                return;
            case "finding":
                say("finding", () -> Setup.page(this, look, 0, "Looking for Trove\u2026", "", null));
                return;
            case "failed":
                say("failed " + net.why, () -> Setup.page(this, look, R.drawable.ic_wifi_off, "No connection to your tailnet", net.why, null));
                return;
            default:
        }
        if (web.shown()) {
            notice(null);
        } else if (!online && waited()) {
            say("wifi", () -> Setup.page(this, look, R.drawable.ic_wifi, "Choose your Wi-Fi", "",
                    Setup.card(this, look, new Networks(this, look))));
        } else if (!online) {
            say("waiting", () -> Setup.page(this, look, 0, "Trove", "Waiting for Wi-Fi\u2026", null));
        } else if (web.failed()) {
            say("out", () -> Setup.page(this, look, 0, "Trove is out of reach",
                    "It is tried again every few seconds. Is the machine it runs on switched on?", null));
        } else {
            say("connecting", () -> Setup.page(this, look, 0, "Trove", "Connecting\u2026", null));
        }
    }

    /** A known network gets a moment to answer before others are offered. */
    private boolean waited() {
        return SystemClock.elapsedRealtime() - started > 5500 || !Store.is(this, "found");
    }

    private void say(String what, Supplier<View> shown) {
        if (what.equals(noticed)) return;
        noticed = what;
        notice(shown.get());
    }

    private void notice(View what) {
        if (notice != null) middle.removeView(notice);
        notice = what;
        if (what == null) noticed = null;
        else middle.addView(what, FULL);
    }

    // Web.Told

    @Override
    public void fetched() {
        update();
    }

    @Override
    public void page(View what) {
        View old = page;
        page = what;
        if (old != null) above.removeView(old);
        if (what != null) above.addView(what, FULL);
    }

    @Override
    public void look(boolean dark) {
        look = dark ? Look.DARK : Look.LIGHT;
        whole.setBackgroundColor(look.bg);
        strip.look(look);
        if (panel != null) panel.look(look);
        if (web != null) web.look(look);
    }

    @Override
    public void signedIn() {
        if (!Key.exists(this)) pattern();
    }

    @Override
    public void settings() {
        panel.open();
    }

    // Panel.Asked

    @Override
    public void reload() {
        asked = false;
        openTrove();
    }

    @Override
    public void pattern() {
        if (choosing) return;
        choosing = true;
        page(new Choose(this, look, () -> {
            choosing = false;
            page(null);
        }));
    }

    // Rest.Told

    @Override
    public void dark() {
        darkened = SystemClock.elapsedRealtime();
        timedOut = Tablet.timedOut(this);
        lock.awake(false);
        if (panel != null) panel.gone();
        getSystemService(InputMethodManager.class).hideSoftInputFromWindow(whole.getWindowToken(), 0);
        if (Key.exists(this) && lock.getVisibility() != View.VISIBLE) {
            cover();
            lock.setTag("just now");
        } else {
            lock.setTag(null);
        }
        if (net == null) return;
        web.rest();
        net.tell("sleep");
    }

    @Override
    public void light() {
        strip.tick();
        // Gone dark under your hands a moment ago: no pattern for that.
        if (lock.getTag() != null && SystemClock.elapsedRealtime() - darkened < (timedOut ? 20_000 : 3000)) {
            lock.setVisibility(View.GONE);
            Tablet.only(this, false);
        }
        lock.setTag(null);
        lock.awake(true);
        if (net == null) return;
        net.tell("wake");
        web.wake();
    }

    /** The lock, over whatever was open. */
    private void cover() {
        lock.show();
        if (!hasWindowFocus()) startActivity(new Intent(this, Home.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        Tablet.only(this, true);
    }

    private void opened() {
        drawn = true;
        lock.setTag(null);
        Tablet.only(this, false);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (panel != null) panel.close();
    }

    @Override
    public void onWindowFocusChanged(boolean has) {
        super.onWindowFocusChanged(has);
        if (has) alone();
    }

    @Override
    @SuppressLint({"MissingSuperCall", "GestureBackNavigation"})
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (lock.getVisibility() == View.VISIBLE || web == null) return;
        if (panel.isOpen()) panel.close();
        else if (page instanceof Page && !((Page) page).back()) page(null);
        else if (page instanceof Ask) ((Ask) page).answer(null);
        else if (page == null) web.back();
    }

    @Override
    public boolean onKeyDown(int key, KeyEvent event) {
        if (key != KeyEvent.KEYCODE_VOLUME_UP && key != KeyEvent.KEYCODE_VOLUME_DOWN) return super.onKeyDown(key, event);
        AudioManager audio = getSystemService(AudioManager.class);
        audio.adjustStreamVolume(AudioManager.STREAM_MUSIC,
                key == KeyEvent.KEYCODE_VOLUME_UP ? AudioManager.ADJUST_RAISE : AudioManager.ADJUST_LOWER, 0);
        louder(audio.getStreamVolume(AudioManager.STREAM_MUSIC) / (float) audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC));
        return true;
    }

    private void louder(float now) {
        if (panel != null && panel.louder(now)) return;
        int percent = Math.round(now * 100);
        if (volume == null) {
            volume = look.title(this, "", 15);
            volume.setPadding(Look.dp(18), Look.dp(10), Look.dp(18), Look.dp(10));
            FrameLayout.LayoutParams where = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.TOP | Gravity.CENTER_HORIZONTAL);
            where.topMargin = Look.dp(44);
            whole.addView(volume, where);
        }
        volume.setBackground(Look.round(look.raised, 20));
        volume.setTextColor(look.fg);
        volume.setText(percent == 0 ? "Sound off" : "Volume " + percent + "%");
        volume.animate().cancel();
        volume.setAlpha(1);
        volume.animate().alpha(0).setStartDelay(900).setDuration(250);
    }

    /** A swipe in from either side goes back, as on other tablets. */
    private final class Edges extends FrameLayout {
        private float x, y;
        private boolean edge;

        Edges(Context c) {
            super(c);
        }

        @Override
        public boolean onInterceptTouchEvent(MotionEvent event) {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    x = event.getX();
                    y = event.getY();
                    edge = (x < Look.dp(18) || x > getWidth() - Look.dp(18)) && lock.getVisibility() != VISIBLE;
                    return false;
                case MotionEvent.ACTION_MOVE:
                    return edge && Math.abs(event.getX() - x) > Look.dp(20)
                            && Math.abs(event.getX() - x) > 2 * Math.abs(event.getY() - y);
                default:
                    return false;
            }
        }

        @Override
        @SuppressLint("ClickableViewAccessibility")
        public boolean onTouchEvent(MotionEvent event) {
            if (event.getActionMasked() == MotionEvent.ACTION_UP && edge && Math.abs(event.getX() - x) > Look.dp(48)) onBackPressed();
            return true;
        }
    }
}
