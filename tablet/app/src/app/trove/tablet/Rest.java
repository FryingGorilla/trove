package app.trove.tablet;

import android.app.AlarmManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.wifi.WifiManager;
import android.os.BatteryManager;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.Log;

/**
 * Sleep. When the screen goes dark the page stops at once; a little later Wi-Fi
 * goes off too, so that nothing wakes the chip any more. A screen that comes back
 * sooner finds everything still connected.
 */
final class Rest extends BroadcastReceiver {
    interface Told {
        void dark();

        void light();
    }

    private static final long SOON = 120_000;
    private final Context context;
    private final Told told;
    private final AlarmManager alarms;
    private final WifiManager wifi;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final AlarmManager.OnAlarmListener deep = this::deep;
    private boolean dark;

    Rest(Context context, Told told) {
        this.context = context;
        this.told = told;
        alarms = context.getSystemService(AlarmManager.class);
        wifi = context.getSystemService(WifiManager.class);
        IntentFilter what = new IntentFilter(Intent.ACTION_SCREEN_OFF);
        what.addAction(Intent.ACTION_SCREEN_ON);
        what.addAction(Intent.ACTION_POWER_DISCONNECTED);
        context.registerReceiver(this, what);
        dark = !context.getSystemService(PowerManager.class).isInteractive();
        if (!dark) radio(true);
    }

    @Override
    public void onReceive(Context c, Intent news) {
        switch (String.valueOf(news.getAction())) {
            case Intent.ACTION_SCREEN_OFF:
                dark = true;
                told.dark();
                later();
                break;
            case Intent.ACTION_SCREEN_ON:
                dark = false;
                alarms.cancel(deep);
                radio(true);
                told.light();
                break;
            default: // unplugged
                if (dark) later();
        }
    }

    /** The chip may be asleep by then: an alarm wakes it for this one thing. */
    private void later() {
        alarms.cancel(deep);
        alarms.setExact(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + SOON, "trove:rest", deep, main);
    }

    private void deep() {
        // On the charger there is nothing to save, and the next look is fresh.
        if (!dark || context.getSystemService(BatteryManager.class).isCharging()) return;
        PowerManager.WakeLock awake = context.getSystemService(PowerManager.class)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "trove:rest");
        awake.acquire(4000);
        radio(false);
        main.postDelayed(() -> {
            if (awake.isHeld()) awake.release();
        }, 2500);
    }

    @SuppressWarnings("deprecation") // the system's own app may still switch it
    private void radio(boolean on) {
        try {
            if (Tablet.own() && wifi.isWifiEnabled() != on) wifi.setWifiEnabled(on);
        } catch (SecurityException e) {
            Log.w("Trove", "may not switch Wi-Fi", e);
        }
    }
}
