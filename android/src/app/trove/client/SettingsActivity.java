package app.trove.client;

import android.app.Activity;
import android.appwidget.AppWidgetManager;
import android.content.ComponentName;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.os.Bundle;
import android.provider.Settings;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/** What is set on the phone itself: the server, and what goes to the inbox. */
public class SettingsActivity extends Activity {
    /** Messengers and mail, listed first. */
    private static final List<String> LIKELY = Arrays.asList(
            "com.discord", "com.snapchat.android", "com.facebook.orca", "com.facebook.katana",
            "org.telegram.messenger", "com.whatsapp", "com.instagram.android", "org.thoughtcrime.securesms",
            "com.google.android.gm", "com.google.android.apps.messaging");

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        setContentView(R.layout.settings);
        MainActivity.pad(findViewById(R.id.root));
        ((TextView) findViewById(R.id.server)).setText(Store.server(this));
        findViewById(R.id.change).setOnClickListener(v -> {
            // A different server: the old token means nothing there.
            Store.prefs(this).edit().remove("server").remove("token").remove("today").remove("outbox").apply();
            Widgets.refresh(this);
            startActivity(new Intent(this, MainActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK));
        });
        findViewById(R.id.refresh).setOnClickListener(v -> {
            ((Button) v).setEnabled(false);
            Sync.soon(this, () -> runOnUiThread(() -> {
                ((Button) v).setEnabled(true);
                status();
            }));
        });
        findViewById(R.id.access).setOnClickListener(v ->
                startActivity(new Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)));
        listApps();
        listWidgets();
    }

    /** A button for each widget that puts it on the home screen. */
    private void listWidgets() {
        AppWidgetManager manager = getSystemService(AppWidgetManager.class);
        LinearLayout list = findViewById(R.id.widgets);
        if (manager == null || !manager.isRequestPinAppWidgetSupported()) return;
        Object[][] widgets = {
            {"Today: the rest of the day", TodayWidget.class},
            {"Tasks: tick them off", TasksWidget.class},
            {"Habits: one tap each", HabitsWidget.class},
            {"Glance: weather and what is next", GlanceWidget.class},
            {"Quick add button", AddWidget.class},
        };
        for (Object[] widget : widgets) {
            Button button = new Button(this);
            button.setText((String) widget[0]);
            button.setAllCaps(false);
            button.setBackgroundResource(R.drawable.button);
            button.setStateListAnimator(null);
            button.setOnClickListener(v ->
                    manager.requestPinAppWidget(new ComponentName(this, (Class<?>) widget[1]), null, null));
            LinearLayout.LayoutParams size = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            size.topMargin = Math.round(8 * getResources().getDisplayMetrics().density);
            list.addView(button, size);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        status();
    }

    private void status() {
        String problem = Store.prefs(this).getString("problem", "");
        String signed = Store.token(this).isEmpty() ? "Not signed in yet: open Trove and sign in."
                : problem.isEmpty() ? "Connected. " + Store.outbox(this).length() + " changes waiting to be sent."
                : problem;
        ((TextView) findViewById(R.id.status)).setText(signed);
        String listeners = Settings.Secure.getString(getContentResolver(), "enabled_notification_listeners");
        String mine = new ComponentName(this, Forwarder.class).flattenToString();
        boolean allowed = listeners != null && Arrays.asList(listeners.split(":")).contains(mine);
        ((Button) findViewById(R.id.access)).setText(allowed ? "Notification access: on" : "Allow notification access");
    }

    private void listApps() {
        PackageManager packages = getPackageManager();
        Map<String, String> apps = new HashMap<>();
        Intent launchable = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
        for (ResolveInfo app : packages.queryIntentActivities(launchable, 0)) {
            String id = app.activityInfo.packageName;
            if (!id.equals(getPackageName())) apps.put(id, app.loadLabel(packages).toString());
        }
        Set<String> chosen = Store.forwarded(this);
        List<String> ids = new ArrayList<>(apps.keySet());
        ids.sort(Comparator.<String, Boolean>comparing(id -> !chosen.contains(id))
                .thenComparing(id -> !LIKELY.contains(id))
                .thenComparing(id -> apps.get(id), String.CASE_INSENSITIVE_ORDER));
        LinearLayout list = findViewById(R.id.apps);
        int height = Math.round(48 * getResources().getDisplayMetrics().density);
        for (String id : ids) {
            CheckBox box = new CheckBox(this);
            box.setText(apps.get(id));
            box.setTextSize(16);
            box.setChecked(chosen.contains(id));
            box.setOnCheckedChangeListener((view, on) -> {
                Set<String> now = Store.forwarded(this);
                if (on) now.add(id);
                else now.remove(id);
                Store.setForwarded(this, now);
            });
            list.addView(box, ViewGroup.LayoutParams.MATCH_PARENT, height);
        }
    }
}
