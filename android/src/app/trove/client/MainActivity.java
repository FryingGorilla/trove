package app.trove.client;

import android.Manifest;
import android.app.Activity;
import android.app.DownloadManager;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.view.View;
import android.view.WindowInsets;
import android.webkit.CookieManager;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.URLUtil;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.EditText;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.IOException;
import java.util.ArrayList;
import java.util.List;

/** The web interface, plus what only an app can do. */
public class MainActivity extends Activity {
    private static final int PICK_FILES = 1;
    private static final int DEVICES = 2;

    private WebView web;
    private ValueCallback<Uri[]> picking;
    private PermissionRequest asking;
    private boolean signingIn;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (Store.server(this).isEmpty()) askAddress();
        else openWeb();
    }

    /** Keeps the content clear of the bars and the keyboard. */
    static void pad(View root) {
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            if (Build.VERSION.SDK_INT < 30) return insets;
            Insets taken = insets.getInsets(WindowInsets.Type.systemBars()
                    | WindowInsets.Type.ime() | WindowInsets.Type.displayCutout());
            view.setPadding(taken.left, taken.top, taken.right, taken.bottom);
            return WindowInsets.CONSUMED;
        });
    }

    private void askAddress() {
        setContentView(R.layout.setup);
        pad(findViewById(R.id.root));
        EditText address = findViewById(R.id.address);
        TextView said = findViewById(R.id.said);
        findViewById(R.id.connect).setOnClickListener(button -> {
            String typed = address.getText().toString().trim().replaceAll("/+$", "");
            if (typed.isEmpty()) return;
            String url = typed.contains("://") ? typed : "https://" + typed;
            said.setText("Looking\u2026");
            button.setEnabled(false);
            new Thread(() -> {
                String problem = "";
                try {
                    String page = Api.send(url + "/", "GET", "Accept", "text/html", null);
                    if (!page.contains("Trove")) problem = "That is not a Trove server.";
                } catch (IOException e) {
                    problem = "Cannot reach it: " + e.getMessage();
                }
                String result = problem;
                runOnUiThread(() -> {
                    button.setEnabled(true);
                    said.setText(result);
                    if (result.isEmpty()) {
                        Store.save(this, "server", url);
                        openWeb();
                    }
                });
            }).start();
        });
    }

    private void openWeb() {
        setContentView(R.layout.main);
        pad(findViewById(R.id.root));
        web = findViewById(R.id.web);
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        // The camera shows its picture by itself.
        settings.setMediaPlaybackRequiresUserGesture(false);
        settings.setAllowFileAccess(false);
        settings.setUserAgentString(settings.getUserAgentString() + " TroveAndroid");
        web.setBackgroundColor(getColor(R.color.page));
        // Only the server's own pages are ever shown here, so only they can
        // reach this.
        web.addJavascriptInterface(new Bridge(), "TroveApp");
        web.setWebViewClient(new Client());
        web.setWebChromeClient(new Chrome());
        web.setDownloadListener((url, agent, disposition, type, length) -> download(url, disposition, type));
        web.loadUrl(Store.server(this) + "/" + fragment(getIntent()));
    }

    /** "trove://tab/todos" from a widget or shortcut becomes "#todos". */
    private static String fragment(Intent intent) {
        Uri data = intent == null ? null : intent.getData();
        if (data == null || !"trove".equals(data.getScheme())) return "";
        String tab = data.getLastPathSegment();
        return tab != null && tab.matches("[a-z]+") ? "#" + tab : "";
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        String fragment = fragment(intent);
        if (web != null && !fragment.isEmpty()) {
            web.evaluateJavascript("location.hash='" + fragment.substring(1) + "'", null);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        // The address was changed in the phone settings.
        if (web != null && web.getUrl() != null && !ours(Uri.parse(web.getUrl()))) {
            web.loadUrl(Store.server(this) + "/");
        }
    }

    @Override
    protected void onPause() {
        super.onPause();
        CookieManager.getInstance().flush();
        // So that widgets show what was just changed here.
        if (!Store.token(this).isEmpty()) {
            Sync.schedule(this);
            Sync.now(this);
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (web != null && web.canGoBack()) web.goBack();
        else super.onBackPressed();
    }

    private boolean ours(Uri url) {
        Uri server = Uri.parse(Store.server(this));
        return url.getScheme() != null && url.getScheme().equals(server.getScheme())
                && url.getAuthority() != null && url.getAuthority().equals(server.getAuthority());
    }

    /** The phone gets a token of its own, for widgets and the inbox. */
    private void getToken() {
        if (signingIn || !Store.token(this).isEmpty()) return;
        String server = Store.server(this);
        String cookie = CookieManager.getInstance().getCookie(server + "/api/devices");
        if (cookie == null) return;
        signingIn = true;
        boolean named = Build.MODEL.startsWith(Build.MANUFACTURER) || Build.MANUFACTURER.equals("unknown");
        String name = (named ? "" : Build.MANUFACTURER + " ") + Build.MODEL;
        new Thread(() -> {
            try {
                String answer = Api.send(server + "/api/devices", "POST", "Cookie", cookie,
                        new JSONObject().put("name", name.length() > 60 ? name.substring(0, 60) : name).toString());
                Store.save(this, "token", new JSONObject(answer).getString("token"));
                Sync.schedule(this);
                Sync.now(this);
            } catch (IOException | JSONException e) {
                runOnUiThread(() -> Toast.makeText(this, "Widgets could not sign in: " + e.getMessage(),
                        Toast.LENGTH_LONG).show());
            } finally {
                signingIn = false;
            }
        }).start();
    }

    /** What the interface may ask of the app, as window.TroveApp. */
    private final class Bridge {
        @JavascriptInterface
        public void signedIn() {
            runOnUiThread(MainActivity.this::getToken);
        }

        @JavascriptInterface
        public void openSettings() {
            runOnUiThread(() -> startActivity(new Intent(MainActivity.this, SettingsActivity.class)));
        }
    }

    private final class Client extends WebViewClient {
        @Override
        public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            if (ours(request.getUrl())) return false;
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, request.getUrl()));
            } catch (ActivityNotFoundException e) {
                Toast.makeText(MainActivity.this, "Nothing can open that", Toast.LENGTH_SHORT).show();
            }
            return true;
        }

        @Override
        public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
            if (!request.isForMainFrame()) return;
            String why = String.valueOf(error.getDescription()).replaceAll("[<>&]", "");
            view.loadDataWithBaseURL(null, "<meta name=viewport content='width=device-width'>"
                    + "<body style='font-family:sans-serif;padding:2rem;text-align:center;color:#888'>"
                    + "<h3>Cannot reach Trove</h3><p>" + why + "</p>"
                    + "<p>Is Tailscale on?</p><p><a href='" + Store.server(MainActivity.this) + "/'>Try again</a></p>"
                    + "<p><a href='#' onclick='TroveApp.openSettings()'>Phone settings</a></p>",
                    "text/html", "utf-8", null);
        }
    }

    private final class Chrome extends WebChromeClient {
        @Override
        public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> callback, FileChooserParams params) {
            if (picking != null) picking.onReceiveValue(null);
            picking = callback;
            Intent intent = params.createIntent();
            intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, params.getMode() == FileChooserParams.MODE_OPEN_MULTIPLE);
            try {
                startActivityForResult(intent, PICK_FILES);
            } catch (ActivityNotFoundException e) {
                picking = null;
                return false;
            }
            return true;
        }

        @Override
        public void onPermissionRequest(PermissionRequest request) {
            runOnUiThread(() -> {
                List<String> missing = new ArrayList<>();
                for (String wanted : request.getResources()) {
                    if (needed(wanted) != null && !has(needed(wanted))) missing.add(needed(wanted));
                }
                if (missing.isEmpty() || !ours(request.getOrigin())) {
                    answer(request);
                } else {
                    asking = request;
                    requestPermissions(missing.toArray(new String[0]), DEVICES);
                }
            });
        }
    }

    /** What the app needs to give a page this. */
    private static String needed(String wanted) {
        if (PermissionRequest.RESOURCE_AUDIO_CAPTURE.equals(wanted)) return Manifest.permission.RECORD_AUDIO;
        if (PermissionRequest.RESOURCE_VIDEO_CAPTURE.equals(wanted)) return Manifest.permission.CAMERA;
        return null;
    }

    private boolean has(String permission) {
        return checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
    }

    /** Passes on to Trove's own page what the app itself was given. */
    private void answer(PermissionRequest request) {
        List<String> granted = new ArrayList<>();
        for (String wanted : request.getResources()) {
            if (ours(request.getOrigin()) && needed(wanted) != null && has(needed(wanted))) granted.add(wanted);
        }
        if (granted.isEmpty()) request.deny();
        else request.grant(granted.toArray(new String[0]));
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] granted) {
        if (request != DEVICES || asking == null) return;
        answer(asking);
        asking = null;
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request != PICK_FILES || picking == null) return;
        Uri[] chosen = null;
        if (result == RESULT_OK && data != null && data.getClipData() != null) {
            chosen = new Uri[data.getClipData().getItemCount()];
            for (int i = 0; i < chosen.length; i++) chosen[i] = data.getClipData().getItemAt(i).getUri();
        } else {
            chosen = WebChromeClient.FileChooserParams.parseResult(result, data);
        }
        picking.onReceiveValue(chosen);
        picking = null;
    }

    private void download(String url, String disposition, String type) {
        Uri from = Uri.parse(url);
        if (!ours(from)) return;
        String name = URLUtil.guessFileName(url, disposition, type);
        DownloadManager.Request wanted = new DownloadManager.Request(from)
                .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
        String cookie = CookieManager.getInstance().getCookie(url);
        if (cookie != null) wanted.addRequestHeader("Cookie", cookie);
        if (Build.VERSION.SDK_INT >= 29) wanted.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name);
        else wanted.setDestinationInExternalFilesDir(this, Environment.DIRECTORY_DOWNLOADS, name);
        getSystemService(DownloadManager.class).enqueue(wanted);
        Toast.makeText(this, "Downloading " + name, Toast.LENGTH_SHORT).show();
    }
}
