package app.trove.client;

import org.json.JSONArray;
import org.json.JSONObject;

import java.time.LocalDate;
import java.time.LocalTime;
import java.time.format.DateTimeFormatter;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;

/** How the server's answer is read and worded. */
final class Look {
    private Look() {}

    /** Loop Habit Tracker's colours, in the order the server numbers them. */
    static final int[] HABIT_COLORS = {
        0xFFD32F2F, 0xFFE64A19, 0xFFF57C00, 0xFFFF8F00, 0xFFF9A825, 0xFFAFB42B, 0xFF7CB342,
        0xFF388E3C, 0xFF00897B, 0xFF00ACC1, 0xFF039BE5, 0xFF1976D2, 0xFF5E6BD0, 0xFF7E57C2,
        0xFF8E24AA, 0xFFD81B60, 0xFF8D6E63, 0xFF757575, 0xFF78909C, 0xFF9E9E9E,
    };

    static int habitColor(int index) {
        return HABIT_COLORS[Math.floorMod(index, HABIT_COLORS.length)];
    }

    static String now() {
        return LocalTime.now().format(DateTimeFormatter.ofPattern("HH:mm"));
    }

    static String date() {
        return LocalDate.now().format(DateTimeFormatter.ofPattern("EEE d MMM", Locale.getDefault()));
    }

    /** Whether what was fetched is still about today. */
    static boolean current(JSONObject today) {
        return today != null && LocalDate.now().toString().equals(today.optString("day"));
    }

    static List<JSONObject> list(JSONObject today, String name) {
        List<JSONObject> out = new ArrayList<>();
        JSONArray array = today == null ? null : today.optJSONArray(name);
        for (int i = 0; array != null && i < array.length(); i++) {
            JSONObject item = array.optJSONObject(i);
            if (item != null) out.add(item);
        }
        return out;
    }

    /**
     * What is left of the day, in order: events and lessons until they end,
     * tasks with a time until ticked, habits that were given a time.
     */
    static List<JSONObject> ahead(JSONObject today) {
        List<JSONObject> out = new ArrayList<>();
        if (!current(today)) return out;
        String now = now();
        for (JSONObject item : list(today, "agenda")) {
            String start = item.optString("start");
            String end = item.optString("end");
            if (start.isEmpty() || end.isEmpty() || end.compareTo(now) > 0) out.add(item);
        }
        try {
            for (JSONObject task : list(today, "tasks")) {
                if (task.optString("start").isEmpty() || task.optBoolean("overdue")) continue;
                out.add(new JSONObject(task.toString()).put("kind", "task"));
            }
            for (JSONObject habit : list(today, "habits")) {
                if (habit.isNull("start") || habit.optBoolean("done") || habit.optBoolean("skipped")) continue;
                out.add(new JSONObject().put("kind", "habit").put("title", habit.optString("name"))
                        .put("start", habit.optString("start")).put("color", habit.optInt("color")));
            }
        } catch (org.json.JSONException e) {
            throw new IllegalStateException(e);
        }
        out.sort(Comparator.comparing((JSONObject o) -> o.optString("start")));
        return out;
    }

    static int kindColor(JSONObject item) {
        switch (item.optString("kind")) {
            case "lesson":
                return 0xFF7C4DFF;
            case "google":
                return 0xFF1E8E5A;
            case "habit":
                return habitColor(item.optInt("color"));
            case "task":
                return 0xFFE8710A;
            default:
                return 0xFF2F6FEB;
        }
    }

    static String sky(int code, boolean day) {
        if (code == 0) return day ? "\u2600\uFE0F" : "\uD83C\uDF19";
        if (code <= 2) return "\u26C5";
        if (code == 3) return "\u2601\uFE0F";
        if (code <= 48) return "\uD83C\uDF2B\uFE0F";
        if (code <= 57) return "\uD83C\uDF26\uFE0F";
        if (code <= 67) return "\uD83C\uDF27\uFE0F";
        if (code <= 77) return "\uD83C\uDF28\uFE0F";
        if (code <= 82) return "\uD83C\uDF27\uFE0F";
        if (code <= 86) return "\uD83C\uDF28\uFE0F";
        return "\u26C8\uFE0F";
    }

    static String skyName(int code) {
        if (code == 0) return "Clear";
        if (code <= 2) return "Partly cloudy";
        if (code == 3) return "Cloudy";
        if (code <= 48) return "Fog";
        if (code <= 57) return "Drizzle";
        if (code <= 67 || (code >= 80 && code <= 82)) return "Rain";
        if (code <= 86) return "Snow";
        return "Thunderstorm";
    }

    static String degrees(double value) {
        return Math.round(value) + "\u00B0";
    }
}
