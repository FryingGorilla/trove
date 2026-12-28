package app.trove.client;

import android.app.job.JobInfo;
import android.app.job.JobScheduler;
import android.content.ComponentName;
import android.content.Context;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.IOException;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;

/** Sends what is waiting, then asks what today looks like. */
final class Sync {
    private Sync() {}

    private static final ScheduledExecutorService WORKER = Executors.newSingleThreadScheduledExecutor();
    private static ScheduledFuture<?> planned;

    /** True if the server was reached. */
    static synchronized boolean run(Context c) {
        try {
            flush(c);
            String today = Api.call(c, "GET", "today", null);
            new JSONObject(today);
            Store.save(c, "today", today);
            Store.save(c, "problem", "");
            Widgets.refresh(c);
            return true;
        } catch (Api.Refused e) {
            // A token that was taken away: the app makes a new one on sign-in.
            if (e.status == 401) Store.save(c, "token", "");
            Store.save(c, "problem", e.status == 401 ? "Signed out: open the app" : e.getMessage());
        } catch (IOException | JSONException e) {
            Store.save(c, "problem", "Cannot reach the server");
            Log.i("trove", "sync: " + e);
        }
        Widgets.refresh(c);
        return false;
    }

    private static void flush(Context c) throws IOException, JSONException {
        for (JSONArray waiting = Store.outbox(c); waiting.length() > 0; waiting = Store.outbox(c)) {
            JSONObject next = waiting.getJSONObject(0);
            try {
                Api.call(c, next.getString("method"), next.getString("path"), next.getJSONObject("body").toString());
            } catch (Api.Refused e) {
                // Signed out or the server is ill: try again later. Anything
                // else will never be accepted.
                if (e.status == 401 || e.status >= 500) throw e;
                Log.w("trove", "dropped " + next.getString("path") + ": " + e.getMessage());
            }
            Store.sent(c);
        }
    }

    /** Soon, on a background thread; several asks in a row make one run. */
    static synchronized void soon(Context c, Runnable after) {
        Context app = c.getApplicationContext();
        if (planned != null && after == null) planned.cancel(false);
        ScheduledFuture<?> next = WORKER.schedule(() -> {
            run(app);
            if (after != null) after.run();
        }, after == null ? 1500 : 0, TimeUnit.MILLISECONDS);
        if (after == null) planned = next;
    }

    /** As a job of its own, which outlives the screen or receiver asking. */
    static void now(Context c) {
        c.getSystemService(JobScheduler.class).schedule(
                new JobInfo.Builder(2, new ComponentName(c, RefreshJob.class))
                        .setOverrideDeadline(0)
                        .build());
    }

    /** Every half hour while there is a network, also after a restart. */
    static void schedule(Context c) {
        JobScheduler jobs = c.getSystemService(JobScheduler.class);
        if (jobs.getPendingJob(1) != null) return;
        jobs.schedule(new JobInfo.Builder(1, new ComponentName(c, RefreshJob.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setPeriodic(30 * 60 * 1000L)
                .setPersisted(true)
                .build());
    }
}
