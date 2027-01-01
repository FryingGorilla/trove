package app.trove.tablet;

import android.content.Context;
import android.content.SharedPreferences;

/** What the app remembers. Readable only once the pattern was drawn. */
final class Store {
    private Store() {}

    static SharedPreferences of(Context c) {
        return c.getSharedPreferences("trove", Context.MODE_PRIVATE);
    }

    static boolean is(Context c, String name) {
        return of(c).getBoolean(name, false);
    }

    static void set(Context c, String name, boolean value) {
        of(c).edit().putBoolean(name, value).apply();
    }
}
