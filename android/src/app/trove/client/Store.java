package app.trove.client;

import android.content.Context;
import android.content.SharedPreferences;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.HashSet;
import java.util.Set;

/** What the app keeps on the phone. */
final class Store {
    private Store() {}

    static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences("trove", Context.MODE_PRIVATE);
    }

    /** Like "https://trove.tail1234.ts.net", without a slash at the end. */
    static String server(Context c) {
        return prefs(c).getString("server", "");
    }

    static String token(Context c) {
        return prefs(c).getString("token", "");
    }

    static void save(Context c, String key, String value) {
        prefs(c).edit().putString(key, value).apply();
    }

    /** The server's last answer about today, or null. */
    static JSONObject today(Context c) {
        try {
            return new JSONObject(prefs(c).getString("today", ""));
        } catch (JSONException e) {
            return null;
        }
    }

    /** The apps whose notifications go to the inbox. */
    static Set<String> forwarded(Context c) {
        return new HashSet<>(prefs(c).getStringSet("apps", new HashSet<>()));
    }

    static void setForwarded(Context c, Set<String> apps) {
        prefs(c).edit().putStringSet("apps", apps).apply();
    }

    // Changes made without a connection wait here, oldest first.

    static synchronized JSONArray outbox(Context c) {
        try {
            return new JSONArray(prefs(c).getString("outbox", "[]"));
        } catch (JSONException e) {
            return new JSONArray();
        }
    }

    static synchronized void queue(Context c, String method, String path, JSONObject body) {
        try {
            JSONArray waiting = outbox(c);
            // A phone that is long offline keeps only the latest.
            while (waiting.length() >= 300) waiting.remove(0);
            waiting.put(new JSONObject().put("method", method).put("path", path).put("body", body));
            save(c, "outbox", waiting.toString());
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    /** Drops the first entry, once the server has it. */
    static synchronized void sent(Context c) {
        JSONArray waiting = outbox(c);
        if (waiting.length() > 0) waiting.remove(0);
        save(c, "outbox", waiting.toString());
    }
}
