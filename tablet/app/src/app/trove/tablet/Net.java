package app.trove.tablet;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.File;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** The way to Trove: a small program beside the app that joins the tailnet (../net). */
final class Net {
    static final String ADDRESS = "http://127.0.0.1:8097";

    /** As that program says it: starting, login, approve, finding, missing, ready, failed. */
    String state = "starting";
    String url = "", server = "", why = "";
    List<String> qr = Collections.emptyList();

    private final Context context;
    private final Runnable changed;
    private final Handler main = new Handler(Looper.getMainLooper());
    private Process program;

    Net(Context context, Runnable changed) {
        this.context = context;
        this.changed = changed;
        start();
    }

    private void start() {
        List<String> command = new ArrayList<>();
        command.add(new File(context.getApplicationInfo().nativeLibraryDir, "libnet.so").getPath());
        Collections.addAll(command, "-dir", new File(context.getFilesDir(), "net").getPath());
        String more = Tablet.property("debug.trove.net");
        if (!more.isEmpty()) Collections.addAll(command, more.split(" "));
        try {
            program = new ProcessBuilder(command).redirectError(new File(context.getCacheDir(), "net.log")).start();
        } catch (IOException e) {
            Log.e("Trove", "no way to Trove", e);
            state = "failed";
            why = e.getMessage();
            main.post(changed);
            return;
        }
        Process started = program;
        new Thread(() -> {
            try (BufferedReader lines = new BufferedReader(
                    new InputStreamReader(started.getInputStream(), StandardCharsets.UTF_8))) {
                for (String line = lines.readLine(); line != null; line = lines.readLine()) {
                    String said = line;
                    main.post(() -> heard(said));
                }
            } catch (IOException e) {
                Log.w("Trove", "the way to Trove broke off", e);
            }
            main.postDelayed(this::start, 2000);
        }, "net").start();
    }

    private void heard(String line) {
        try {
            JSONObject news = new JSONObject(line);
            state = news.getString("state");
            url = news.optString("url");
            server = news.optString("server");
            why = news.optString("why");
            List<String> rows = new ArrayList<>();
            JSONArray drawn = news.optJSONArray("qr");
            for (int i = 0; drawn != null && i < drawn.length(); i++) rows.add(drawn.getString(i));
            qr = rows;
            changed.run();
        } catch (JSONException e) {
            Log.w("Trove", "not understood: " + line);
        }
    }

    /** "net" when the network changed, "sleep" and "wake" with the screen. */
    void tell(String order) {
        try {
            program.getOutputStream().write((order + "\n").getBytes(StandardCharsets.UTF_8));
            program.getOutputStream().flush();
        } catch (IOException | NullPointerException e) {
            Log.w("Trove", "not told: " + order);
        }
    }
}
