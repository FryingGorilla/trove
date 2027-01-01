package app.trove.tablet;

import android.annotation.SuppressLint;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.wifi.ScanResult;
import android.net.wifi.SupplicantState;
import android.net.wifi.WifiConfiguration;
import android.net.wifi.WifiInfo;
import android.net.wifi.WifiManager;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.text.InputType;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/** The Wi-Fi networks around, to choose one. */
@SuppressLint("ViewConstructor")
@SuppressWarnings("deprecation") // the system's own app may still choose the network
final class Networks extends LinearLayout {
    private final WifiManager wifi;
    private final Look look;
    private final LinearLayout list;
    private final TextView said;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable again = this::scan;
    private String asked; // whose password is being typed
    private String trying;

    private final BroadcastReceiver watcher = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent news) {
            if (WifiManager.SUPPLICANT_STATE_CHANGED_ACTION.equals(news.getAction())) supplicant(news);
            fill();
        }
    };

    Networks(Context c, Look look) {
        super(c);
        this.look = look;
        setOrientation(VERTICAL);
        wifi = c.getSystemService(WifiManager.class);
        said = look.text(c, "Looking for networks\u2026", 14, look.muted);
        said.setPadding(Look.dp(14), Look.dp(8), Look.dp(14), Look.dp(8));
        list = Look.column(c);
        addView(said, Look.wide());
        addView(list, Look.wide());
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        IntentFilter what = new IntentFilter(WifiManager.SCAN_RESULTS_AVAILABLE_ACTION);
        what.addAction(WifiManager.SUPPLICANT_STATE_CHANGED_ACTION);
        what.addAction(WifiManager.NETWORK_STATE_CHANGED_ACTION);
        getContext().registerReceiver(watcher, what);
        fill();
        scan();
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        getContext().unregisterReceiver(watcher);
        main.removeCallbacks(again);
    }

    private void scan() {
        try {
            wifi.startScan();
        } catch (SecurityException e) {
            said.setText("This app may not look for networks");
        }
        main.removeCallbacks(again);
        main.postDelayed(again, 12_000);
    }

    /** The name without the quotes Android puts around it, or null. */
    static String name(WifiInfo info) {
        if (info == null || info.getNetworkId() < 0) return null;
        return bare(info.getSSID());
    }

    private static String bare(String ssid) {
        if (ssid == null || ssid.equals(WifiManager.UNKNOWN_SSID)) return null;
        return ssid.length() > 1 && ssid.startsWith("\"") ? ssid.substring(1, ssid.length() - 1) : ssid;
    }

    static int bars(int rssi) {
        return rssi >= -60 ? 3 : rssi >= -72 ? 2 : 1;
    }

    private Map<String, Integer> saved() {
        Map<String, Integer> known = new HashMap<>();
        try {
            for (WifiConfiguration one : wifi.getConfiguredNetworks()) known.put(bare(one.SSID), one.networkId);
        } catch (SecurityException e) {
            return known;
        }
        return known;
    }

    private void fill() {
        // Not under the fingers of someone typing a password.
        if (asked != null) return;
        List<ScanResult> found;
        try {
            found = wifi.getScanResults();
        } catch (SecurityException e) {
            return;
        }
        Map<String, ScanResult> best = new HashMap<>();
        for (ScanResult one : found) {
            if (one.SSID == null || one.SSID.isEmpty()) continue;
            ScanResult before = best.get(one.SSID);
            if (before == null || before.level < one.level) best.put(one.SSID, one);
        }
        String now = name(wifi.getConnectionInfo());
        Map<String, Integer> known = saved();
        List<ScanResult> shown = new ArrayList<>(best.values());
        shown.sort((a, b) -> {
            int first = rank(a, now, known) - rank(b, now, known);
            return first != 0 ? first : b.level - a.level;
        });
        list.removeAllViews();
        for (ScanResult one : shown.subList(0, Math.min(8, shown.size()))) {
            list.addView(row(one, one.SSID.equals(now), known.get(one.SSID)), Look.wide());
        }
        if (!shown.isEmpty() && trying == null) said.setVisibility(GONE);
    }

    private static int rank(ScanResult one, String now, Map<String, Integer> known) {
        return one.SSID.equals(now) ? 0 : known.containsKey(one.SSID) ? 1 : 2;
    }

    private View row(ScanResult one, boolean here, Integer known) {
        Context c = getContext();
        LinearLayout row = Look.row(c);
        row.setPadding(Look.dp(14), 0, Look.dp(14), 0);
        row.setMinimumHeight(Look.dp(50));
        row.setBackground(look.pressed(0, 12));
        ImageView waves = look.icon(c, R.drawable.ic_wifi, here ? look.accent : look.fg, 20);
        waves.setAlpha(new float[] {1, 0.45f, 0.7f, 1}[bars(one.level)]);
        row.addView(waves);
        TextView name = look.text(c, one.SSID, 16, look.fg);
        name.setSingleLine();
        row.addView(name, Look.after(Look.rest(), 14));
        boolean open = open(one);
        if (here) row.addView(look.icon(c, R.drawable.ic_check, look.accent, 20));
        else if (known != null) row.addView(look.text(c, "Saved", 13, look.muted));
        else if (!open) row.addView(look.icon(c, R.drawable.ic_lock, look.muted, 16));
        row.setOnClickListener(v -> {
            if (here) return;
            if (known != null) join(one.SSID, known);
            else if (open) join(one.SSID, add(one, null));
            // A school's or a company's, with a user name: Android's own page knows all kinds.
            else if (one.capabilities.contains("EAP")) c.startActivity(new Intent(Settings.ACTION_WIFI_SETTINGS));
            else ask(one);
        });
        return row;
    }

    private static boolean open(ScanResult one) {
        return !one.capabilities.contains("PSK") && !one.capabilities.contains("SAE") && !one.capabilities.contains("EAP")
                && !one.capabilities.contains("WEP");
    }

    private void ask(ScanResult one) {
        asked = one.SSID;
        Context c = getContext();
        list.removeAllViews();
        said.setVisibility(GONE);
        LinearLayout box = Look.column(c);
        box.setPadding(Look.dp(14), Look.dp(8), Look.dp(14), Look.dp(8));
        box.addView(look.title(c, one.SSID, 17));
        EditText field = look.line(c, "Password");
        // Shown as typed: Wi-Fi passwords are long, and only you see this.
        field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD);
        field.setImeOptions(EditorInfo.IME_ACTION_GO | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        box.addView(field, Look.below(Look.wide(), 10));
        Runnable go = () -> {
            String password = field.getText().toString();
            if (password.length() < 8) {
                say("At least 8 characters", true);
                return;
            }
            asked = null;
            hide(field);
            join(one.SSID, add(one, password));
        };
        field.setOnEditorActionListener((v, action, event) -> {
            go.run();
            return true;
        });
        LinearLayout row = Look.row(c);
        row.addView(look.button(c, "Connect", 0, true, v -> go.run()), Look.rest());
        row.addView(look.button(c, "Cancel", 0, false, v -> {
            asked = null;
            hide(field);
            fill();
        }), Look.after(Look.tight(), 10));
        box.addView(row, Look.below(Look.wide(), 12));
        list.addView(box, Look.wide());
        field.requestFocus();
        c.getSystemService(InputMethodManager.class).showSoftInput(field, 0);
    }

    private void hide(View field) {
        getContext().getSystemService(InputMethodManager.class).hideSoftInputFromWindow(field.getWindowToken(), 0);
    }

    private int add(ScanResult one, String password) {
        WifiConfiguration made = new WifiConfiguration();
        made.SSID = "\"" + one.SSID + "\"";
        if (password == null) {
            made.setSecurityParams(one.capabilities.contains("OWE") && !one.capabilities.contains("OWE_TRANSITION")
                    ? WifiConfiguration.SECURITY_TYPE_OWE : WifiConfiguration.SECURITY_TYPE_OPEN);
        } else {
            made.setSecurityParams(one.capabilities.contains("PSK") ? WifiConfiguration.SECURITY_TYPE_PSK
                    : WifiConfiguration.SECURITY_TYPE_SAE);
            made.preSharedKey = "\"" + password + "\"";
        }
        try {
            return wifi.addNetwork(made);
        } catch (SecurityException e) {
            return -1;
        }
    }

    private void join(String name, int id) {
        if (id < 0 || !wifi.enableNetwork(id, true)) {
            say("\u201c" + name + "\u201d could not be added", true);
            fill();
            return;
        }
        trying = name;
        say("Connecting to \u201c" + name + "\u201d\u2026", false);
        fill();
    }

    private void supplicant(Intent news) {
        if (trying == null) return;
        SupplicantState state = news.getParcelableExtra(WifiManager.EXTRA_NEW_STATE);
        if (state == SupplicantState.COMPLETED) {
            trying = null;
            said.setVisibility(GONE);
        } else if (news.getIntExtra(WifiManager.EXTRA_SUPPLICANT_ERROR, 0) == WifiManager.ERROR_AUTHENTICATING) {
            String name = trying;
            trying = null;
            Integer id = saved().get(name);
            if (id != null) wifi.removeNetwork(id);
            say("That was not the password of \u201c" + name + "\u201d", true);
        }
    }

    private void say(String what, boolean bad) {
        said.setText(what);
        said.setTextColor(bad ? look.warn : look.muted);
        said.setVisibility(VISIBLE);
    }
}
