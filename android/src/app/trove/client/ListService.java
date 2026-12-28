package app.trove.client;

import android.content.Context;
import android.content.Intent;
import android.view.View;
import android.widget.RemoteViews;
import android.widget.RemoteViewsService;

import org.json.JSONObject;

import java.time.LocalDate;
import java.time.format.DateTimeFormatter;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/** The rows of the widgets that scroll. */
public class ListService extends RemoteViewsService {
    @Override
    public RemoteViewsFactory onGetViewFactory(Intent intent) {
        return new Rows(getApplicationContext(), intent.getStringExtra("kind"));
    }

    private static final class Rows implements RemoteViewsFactory {
        private final Context context;
        private final String kind;
        private List<JSONObject> rows = new ArrayList<>();
        private boolean current;

        Rows(Context context, String kind) {
            this.context = context;
            this.kind = kind == null ? "today" : kind;
        }

        @Override
        public void onDataSetChanged() {
            JSONObject today = Store.today(context);
            current = Look.current(today);
            rows = kind.equals("today") ? Look.ahead(today) : Look.list(today, kind);
        }

        @Override
        public RemoteViews getViewAt(int i) {
            if (i >= rows.size()) return null;
            JSONObject item = rows.get(i);
            if (kind.equals("tasks")) return task(item);
            if (kind.equals("habits")) return habit(item);
            return entry(item);
        }

        private RemoteViews view(int layout) {
            return new RemoteViews(context.getPackageName(), layout);
        }

        private RemoteViews entry(JSONObject item) {
            RemoteViews row = view(R.layout.row_today);
            String start = item.optString("start");
            row.setTextViewText(R.id.time, start.isEmpty() ? "all day" : start);
            row.setInt(R.id.bar, "setBackgroundColor", Look.kindColor(item));
            row.setTextViewText(R.id.title, item.optString("title"));
            String end = item.optString("end");
            String detail = end.isEmpty() ? "" : "until " + end;
            String room = item.optString("room");
            if (!room.isEmpty()) detail += " \u00B7 " + room;
            row.setTextViewText(R.id.detail, detail);
            row.setViewVisibility(R.id.detail, detail.isEmpty() ? View.GONE : View.VISIBLE);
            String tab = item.optString("kind").equals("task") ? "todos" : "calendar";
            row.setOnClickFillInIntent(R.id.row, new Intent().putExtra("what", "open").putExtra("tab", tab));
            return row;
        }

        private RemoteViews task(JSONObject item) {
            RemoteViews row = view(R.layout.row_task);
            row.setTextViewText(R.id.title, item.optString("title"));
            List<String> detail = new ArrayList<>();
            if (item.optBoolean("overdue")) {
                LocalDate due = LocalDate.parse(item.optString("due"));
                detail.add("from " + due.format(DateTimeFormatter.ofPattern("d MMM", Locale.getDefault())));
            }
            if (!item.optString("start").isEmpty()) detail.add(item.optString("start"));
            if (item.optInt("priority") == 3) detail.add("high priority");
            row.setTextViewText(R.id.detail, String.join(" \u00B7 ", detail));
            row.setViewVisibility(R.id.detail, detail.isEmpty() ? View.GONE : View.VISIBLE);
            row.setTextColor(R.id.detail, context.getColor(item.optBoolean("overdue") ? R.color.late : R.color.muted));
            int ring = item.optInt("priority") == 3 ? R.color.late : item.optInt("priority") == 2 ? R.color.warm : R.color.muted;
            row.setInt(R.id.check, "setColorFilter", context.getColor(ring));
            row.setOnClickFillInIntent(R.id.check,
                    new Intent().putExtra("what", "task").putExtra("id", item.optLong("id")));
            row.setOnClickFillInIntent(R.id.row, new Intent().putExtra("what", "open").putExtra("tab", "todos"));
            return row;
        }

        private RemoteViews habit(JSONObject item) {
            RemoteViews row = view(R.layout.row_habit);
            boolean done = current && item.optBoolean("done");
            boolean skipped = current && item.optBoolean("skipped");
            int color = Look.habitColor(item.optInt("color"));
            row.setImageViewResource(R.id.dot, done ? R.drawable.dot_full : R.drawable.dot_ring);
            row.setInt(R.id.dot, "setColorFilter", color);
            row.setTextViewText(R.id.mark, done ? "\u2713" : skipped ? "\u2013" : "");
            row.setTextColor(R.id.mark, done ? 0xFFFFFFFF : color);
            row.setTextViewText(R.id.title, item.optString("name"));
            // A measured habit needs an amount, which the app asks for.
            Intent tap = item.optBoolean("measured")
                    ? new Intent().putExtra("what", "open").putExtra("tab", "habits")
                    : new Intent().putExtra("what", "habit").putExtra("id", item.optLong("id")).putExtra("done", done);
            row.setOnClickFillInIntent(R.id.row, tap);
            return row;
        }

        @Override public void onCreate() {}
        @Override public void onDestroy() {}
        @Override public int getCount() { return rows.size(); }
        @Override public RemoteViews getLoadingView() { return null; }
        @Override public int getViewTypeCount() { return 1; }
        @Override public long getItemId(int i) { return i < rows.size() ? rows.get(i).optLong("id", i) : i; }
        @Override public boolean hasStableIds() { return false; }
    }
}
