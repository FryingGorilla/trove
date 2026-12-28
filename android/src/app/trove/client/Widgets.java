package app.trove.client;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.widget.RemoteViews;

import org.json.JSONObject;

import java.util.List;

/** What the five widgets show. */
final class Widgets {
    private Widgets() {}

    private static final Class<?>[] ALL = {
        TodayWidget.class, TasksWidget.class, HabitsWidget.class, GlanceWidget.class, AddWidget.class,
    };

    /** Draws every widget again from what was last fetched. */
    static void refresh(Context c) {
        AppWidgetManager manager = AppWidgetManager.getInstance(c);
        for (Class<?> kind : ALL) {
            int[] ids = manager.getAppWidgetIds(new ComponentName(c, kind));
            if (ids.length == 0) continue;
            for (int id : ids) manager.updateAppWidget(id, render(c, kind, id));
            if (kind != GlanceWidget.class && kind != AddWidget.class) {
                manager.notifyAppWidgetViewDataChanged(ids, R.id.list);
            }
        }
    }

    static RemoteViews render(Context c, Class<?> kind, int id) {
        if (kind == TodayWidget.class) return today(c, id);
        if (kind == TasksWidget.class) return tasks(c, id);
        if (kind == HabitsWidget.class) return habits(c, id);
        if (kind == GlanceWidget.class) return glance(c);
        return add(c);
    }

    /** Opens the app at a tab. */
    static PendingIntent open(Context c, String tab) {
        Intent intent = new Intent(c, MainActivity.class)
                .setData(Uri.parse("trove://tab/" + tab))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return PendingIntent.getActivity(c, 0, intent, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private static PendingIntent quickAdd(Context c) {
        Intent intent = new Intent(c, QuickAddActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return PendingIntent.getActivity(c, 1, intent, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    // The list's rows fill in what was tapped, so this one must be mutable.
    private static PendingIntent tap(Context c) {
        Intent intent = new Intent(c, TapActivity.class);
        return PendingIntent.getActivity(c, 2, intent, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_MUTABLE);
    }

    @SuppressWarnings("deprecation")
    private static void rows(Context c, RemoteViews views, int id, String kind, String nothing) {
        Intent service = new Intent(c, ListService.class)
                .putExtra("kind", kind)
                .putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id);
        // Each widget needs its own adapter.
        service.setData(Uri.parse(service.toUri(Intent.URI_INTENT_SCHEME)));
        views.setRemoteAdapter(R.id.list, service);
        views.setEmptyView(R.id.list, R.id.empty);
        views.setPendingIntentTemplate(R.id.list, tap(c));
        String problem = Store.prefs(c).getString("problem", "");
        if (Store.token(c).isEmpty()) {
            views.setTextViewText(R.id.empty, "Open Trove to sign in");
            views.setOnClickPendingIntent(R.id.empty, open(c, "home"));
        } else {
            views.setTextViewText(R.id.empty, !Look.current(Store.today(c)) && !problem.isEmpty() ? problem : nothing);
        }
    }

    private static RemoteViews today(Context c, int id) {
        RemoteViews views = new RemoteViews(c.getPackageName(), R.layout.widget_today);
        JSONObject today = Store.today(c);
        JSONObject weather = today == null ? null : today.optJSONObject("weather");
        views.setTextViewText(R.id.title, Look.date());
        views.setTextViewText(R.id.side, weather == null ? ""
                : Look.sky(weather.optInt("code"), weather.optInt("day") == 1) + " " + Look.degrees(weather.optDouble("temp")));
        rows(c, views, id, "today", "Nothing more today");
        views.setOnClickPendingIntent(R.id.header, open(c, "calendar"));
        return views;
    }

    private static RemoteViews tasks(Context c, int id) {
        RemoteViews views = new RemoteViews(c.getPackageName(), R.layout.widget_tasks);
        int left = Look.list(Store.today(c), "tasks").size();
        views.setTextViewText(R.id.title, "Tasks");
        views.setTextViewText(R.id.side, left == 0 ? "" : left + " due");
        rows(c, views, id, "tasks", "All done");
        views.setOnClickPendingIntent(R.id.header, open(c, "todos"));
        views.setOnClickPendingIntent(R.id.add, quickAdd(c));
        return views;
    }

    private static RemoteViews habits(Context c, int id) {
        RemoteViews views = new RemoteViews(c.getPackageName(), R.layout.widget_habits);
        JSONObject today = Store.today(c);
        List<JSONObject> habits = Look.list(today, "habits");
        long done = Look.current(today) ? habits.stream().filter(h -> h.optBoolean("done")).count() : 0;
        views.setTextViewText(R.id.title, "Habits");
        views.setTextViewText(R.id.side, habits.isEmpty() ? "" : done + " of " + habits.size());
        rows(c, views, id, "habits", "No habits yet");
        views.setOnClickPendingIntent(R.id.header, open(c, "habits"));
        return views;
    }

    private static RemoteViews glance(Context c) {
        RemoteViews views = new RemoteViews(c.getPackageName(), R.layout.widget_glance);
        JSONObject today = Store.today(c);
        JSONObject weather = today == null ? null : today.optJSONObject("weather");
        if (weather == null) {
            views.setTextViewText(R.id.sky, "");
            views.setTextViewText(R.id.temp, "");
            views.setTextViewText(R.id.weather, Look.date());
        } else {
            JSONObject day = Look.list(weather, "days").stream().findFirst().orElse(new JSONObject());
            views.setTextViewText(R.id.sky, Look.sky(weather.optInt("code"), weather.optInt("day") == 1));
            views.setTextViewText(R.id.temp, Look.degrees(weather.optDouble("temp")));
            views.setTextViewText(R.id.weather, Look.skyName(weather.optInt("code")) + "  \u2191"
                    + Look.degrees(day.optDouble("max")) + " \u2193" + Look.degrees(day.optDouble("min"))
                    + (day.optInt("chance") >= 30 ? "  \u2614 " + day.optInt("chance") + "%" : ""));
        }
        List<JSONObject> ahead = Look.ahead(today);
        String now = Look.now();
        String next = ahead.stream()
                .filter(i -> i.optString("start").compareTo(now) >= 0 || !i.optString("end").isEmpty())
                .findFirst()
                .map(i -> (i.optString("start").isEmpty() ? "Today" : i.optString("start")) + "  " + i.optString("title"))
                .orElse("Nothing more today");
        views.setTextViewText(R.id.next, Store.token(c).isEmpty() ? "Open Trove to sign in" : next);
        int tasks = Look.list(today, "tasks").size();
        int unseen = today == null ? 0 : today.optInt("unseen");
        String news = Look.list(today, "news").stream().findFirst().map(n -> n.optString("title")).orElse("");
        String counts = (tasks > 0 ? tasks + (tasks == 1 ? " task" : " tasks") : "")
                + (tasks > 0 && unseen > 0 ? " \u00B7 " : "")
                + (unseen > 0 ? unseen + " unread" : "");
        views.setTextViewText(R.id.more, counts.isEmpty() ? news : counts);
        views.setOnClickPendingIntent(R.id.glance, open(c, "home"));
        return views;
    }

    private static RemoteViews add(Context c) {
        RemoteViews views = new RemoteViews(c.getPackageName(), R.layout.widget_add);
        views.setOnClickPendingIntent(R.id.add, quickAdd(c));
        return views;
    }

    /** What every provider does. */
    abstract static class Provider extends AppWidgetProvider {
        @Override
        public void onUpdate(Context c, AppWidgetManager manager, int[] ids) {
            for (int id : ids) manager.updateAppWidget(id, render(c, getClass(), id));
            Sync.schedule(c);
            Sync.now(c);
        }
    }
}
