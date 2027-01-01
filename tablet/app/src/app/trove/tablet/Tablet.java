package app.trove.tablet;

import android.app.Activity;
import android.app.AlarmManager;
import android.app.UiModeManager;
import android.content.Context;
import android.content.pm.PackageManager;
import android.icu.util.TimeZone;
import android.icu.util.ULocale;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.PowerManager;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.Log;
import android.view.inputmethod.InputMethodInfo;
import android.view.inputmethod.InputMethodManager;
import android.view.inputmethod.InputMethodSubtype;

/** What only the tablet's own system app may do. */
final class Tablet {
    private Tablet() {}

    static String property(String name) {
        try {
            return (String) Class.forName("android.os.SystemProperties").getMethod("get", String.class).invoke(null, name);
        } catch (ReflectiveOperationException e) {
            return "";
        }
    }

    /** Whether this is the system that holds only Trove, not the app on another Android. */
    static boolean own() {
        return "1".equals(property("ro.trove.tablet"));
    }

    static void sleep(Context c) {
        power(c, "goToSleep", new Class<?>[] {long.class}, SystemClock.uptimeMillis());
    }

    /** Whether the screen went dark because nobody touched it. */
    static boolean timedOut(Context c) {
        try {
            return (int) PowerManager.class.getMethod("getLastSleepReason").invoke(c.getSystemService(PowerManager.class)) == 2;
        } catch (ReflectiveOperationException e) {
            return false;
        }
    }

    static void off(Context c) {
        power(c, "shutdown", new Class<?>[] {boolean.class, String.class, boolean.class}, false, null, false);
    }

    static void restart(Context c) {
        try {
            c.getSystemService(PowerManager.class).reboot(null);
        } catch (SecurityException e) {
            Log.w("Trove", "may not restart", e);
        }
    }

    private static void power(Context c, String what, Class<?>[] kinds, Object... with) {
        try {
            PowerManager.class.getMethod(what, kinds).invoke(c.getSystemService(PowerManager.class), with);
        } catch (ReflectiveOperationException e) {
            Log.w("Trove", "may not " + what, e);
        }
    }

    /** While it is locked nothing else opens, whatever keys are pressed on a keyboard plugged in. */
    static void only(Activity activity, boolean locked) {
        if (!own()) return;
        try {
            Object tasks = Class.forName("android.app.ActivityTaskManager").getMethod("getService").invoke(null);
            Class<?> kind = Class.forName("android.app.IActivityTaskManager");
            if (locked) kind.getMethod("startSystemLockTaskMode", int.class).invoke(tasks, activity.getTaskId());
            else kind.getMethod("stopSystemLockTaskMode").invoke(tasks);
        } catch (ReflectiveOperationException e) {
            Log.w("Trove", "other apps may open", e);
        }
    }

    /** The page on which a Wi-Fi network asks for a name or a room number. */
    static void gate(Context c, Network network) {
        try {
            ConnectivityManager networks = c.getSystemService(ConnectivityManager.class);
            ConnectivityManager.class.getMethod("startCaptivePortalApp", Network.class).invoke(networks, network);
        } catch (ReflectiveOperationException e) {
            Log.w("Trove", "no sign-in page", e);
        }
    }

    /** The keyboard writes English, and the language of the place the tablet is in. */
    private static void languages(Context c) {
        String place = TimeZone.getRegion(java.util.TimeZone.getDefault().getID());
        String local = ULocale.addLikelySubtags(new ULocale("und", place)).getLanguage();
        for (InputMethodInfo keyboard : c.getSystemService(InputMethodManager.class).getInputMethodList()) {
            if (!keyboard.getPackageName().equals("com.android.inputmethod.latin")) continue;
            StringBuilder chosen = new StringBuilder(keyboard.getId());
            for (int i = 0; i < keyboard.getSubtypeCount(); i++) {
                InputMethodSubtype one = keyboard.getSubtypeAt(i);
                String language = one.getLanguageTag().isEmpty() ? one.getLocale().replace('_', '-') : one.getLanguageTag();
                if (language.equals("en-US") || language.split("-")[0].equals(local) && !local.equals("en")) {
                    chosen.append(';').append(one.hashCode());
                }
            }
            Settings.Secure.putString(c.getContentResolver(), Settings.Secure.ENABLED_INPUT_METHODS, chosen.toString());
        }
    }

    static void zone(Context c, String zone) {
        try {
            if (!zone.isEmpty() && !zone.equals(java.util.TimeZone.getDefault().getID())) {
                c.getSystemService(AlarmManager.class).setTimeZone(zone);
                if (own()) languages(c);
            }
        } catch (SecurityException | IllegalArgumentException e) {
            Log.w("Trove", "the time zone stays", e);
        }
    }

    /** Android's own dark or light, which the keyboard follows. */
    static void night(Context c, boolean dark) {
        UiModeManager modes = c.getSystemService(UiModeManager.class);
        int wanted = dark ? UiModeManager.MODE_NIGHT_YES : UiModeManager.MODE_NIGHT_NO;
        if (own() && modes.getNightMode() != wanted) modes.setNightMode(wanted);
    }

    static int setting(Context c, String name, int otherwise) {
        return Settings.System.getInt(c.getContentResolver(), name, otherwise);
    }

    static void set(Context c, String name, int value) {
        try {
            Settings.System.putInt(c.getContentResolver(), name, value);
        } catch (SecurityException e) {
            Log.w("Trove", "may not change " + name);
        }
    }

    /**
     * Once after the system was installed or wiped: no start assistant, nothing
     * that listens or looks around while the tablet sleeps.
     */
    static void settle(Context c) {
        if (!own()) return;
        int version = 1;
        if (Settings.Global.getInt(c.getContentResolver(), "trove_settled", 0) == version) return;
        String[][] global = {
            {"device_provisioned", "1"}, {"wifi_scan_always_enabled", "0"}, {"ble_scan_always_enabled", "0"},
            {"wifi_wakeup_enabled", "0"}, {"wifi_networks_available_notification_on", "0"}, {"bluetooth_on", "0"},
            {"stay_on_while_plugged_in", "0"}, {"window_animation_scale", "0.5"}, {"transition_animation_scale", "0.5"},
            {"hide_error_dialogs", "1"}, {"auto_time", "1"}, {"auto_time_zone", "0"}, {"mobile_data", "0"},
            {"adb_enabled", "1"},
        };
        String[][] secure = {
            {"user_setup_complete", "1"}, {"location_mode", "0"}, {"screensaver_enabled", "0"}, {"doze_enabled", "0"},
            {"doze_always_on", "0"}, {"doze_pulse_on_pick_up", "0"}, {"wake_gesture_enabled", "0"},
            {"lock_screen_show_notifications", "0"}, {"immersive_mode_confirmations", "confirmed"},
            {"ui_night_mode", "2"},
        };
        String[][] system = {
            {"screen_off_timeout", "120000"}, {"screen_brightness_mode", "1"}, {"accelerometer_rotation", "1"},
            {"haptic_feedback_enabled", "0"}, {"sound_effects_enabled", "0"}, {"lockscreen_sounds_enabled", "0"},
            {"time_12_24", "24"},
        };
        for (String[] s : global) Settings.Global.putString(c.getContentResolver(), s[0], s[1]);
        for (String[] s : secure) Settings.Secure.putString(c.getContentResolver(), s[0], s[1]);
        for (String[] s : system) Settings.System.putString(c.getContentResolver(), s[0], s[1]);
        languages(c);
        // Trove draws the lock, the status line and the settings itself.
        for (String unused : new String[] {"com.android.systemui", "com.android.bluetooth"}) {
            try {
                c.getPackageManager().setApplicationEnabledSetting(unused,
                        PackageManager.COMPONENT_ENABLED_STATE_DISABLED_USER, 0);
            } catch (IllegalArgumentException | SecurityException e) {
                Log.i("Trove", "not switched off: " + unused);
            }
        }
        Settings.Global.putInt(c.getContentResolver(), "trove_settled", version);
    }

    static boolean has(Context c, String permission) {
        return c.checkSelfPermission("android.permission." + permission) == PackageManager.PERMISSION_GRANTED;
    }
}
