package app.trove.client;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.time.LocalDate;

/** A tap on a widget's row: ticks something off, or opens the app there. */
public class TapActivity extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        Intent intent = getIntent();
        String what = intent.getStringExtra("what");
        long id = intent.getLongExtra("id", -1);
        try {
            if ("task".equals(what) && id >= 0) finishTask(id);
            else if ("habit".equals(what) && id >= 0) tickHabit(id, !intent.getBooleanExtra("done", false));
            else if ("open".equals(what)) {
                startActivity(new Intent(this, MainActivity.class)
                        .setData(Uri.parse("trove://tab/" + intent.getStringExtra("tab")))
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            }
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        // A screen that shows nothing must be gone before it would appear.
        finish();
    }

    private void finishTask(long id) throws JSONException {
        Store.queue(this, "PATCH", "todos/" + id, new JSONObject().put("done", true));
        // The widget changes at once; the server is told in the background.
        JSONObject today = Store.today(this);
        if (today != null) {
            JSONArray left = new JSONArray();
            for (JSONObject task : Look.list(today, "tasks")) if (task.optLong("id") != id) left.put(task);
            Store.save(this, "today", today.put("tasks", left).toString());
        }
        Widgets.refresh(this);
        Sync.now(this);
    }

    private void tickHabit(long id, boolean done) throws JSONException {
        Object value = done ? (Object) 1 : JSONObject.NULL;
        Store.queue(this, "PUT", "habits/" + id + "/days/" + LocalDate.now(), new JSONObject().put("value", value));
        JSONObject today = Store.today(this);
        if (today != null) {
            JSONArray habits = today.optJSONArray("habits");
            for (int i = 0; habits != null && i < habits.length(); i++) {
                JSONObject habit = habits.getJSONObject(i);
                if (habit.optLong("id") == id) habit.put("done", done).put("skipped", false);
            }
            Store.save(this, "today", today.toString());
        }
        Widgets.refresh(this);
        Sync.now(this);
    }
}
