package app.trove.tablet;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.Process;
import android.util.Log;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.JavascriptInterface;
import android.webkit.JsPromptResult;
import android.webkit.JsResult;
import android.webkit.PermissionRequest;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewRenderProcess;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.function.Consumer;

/** Trove's page, kept ready for as long as the tablet is on. */
@SuppressLint("ViewConstructor")
final class Web extends FrameLayout {
    interface Told {
        /** The page is light or dark. */
        void look(boolean dark);

        /** Somebody is signed in to Trove. */
        void signedIn();

        void settings();

        /** The page is there now, or could not be fetched. */
        void fetched();

        /** Shows, or closes, what was opened from Trove. */
        void page(View what);
    }

    // Tells the app the page's colours, and the time zone kept in Trove.
    private static final String ASK = "(() => { if (window.troveAsked) return; window.troveAsked = true;"
            + "const root = document.documentElement, night = matchMedia('(prefers-color-scheme: dark)');"
            + "const tell = () => { TroveApp.night(root.dataset.theme !== 'light');"
            + "TroveApp.look(root.dataset.theme ? root.dataset.theme === 'dark' : night.matches); };"
            + "new MutationObserver(tell).observe(root, { attributeFilter: ['data-theme'] });"
            + "night.addEventListener('change', tell); tell(); })()";
    private static final String ZONE = "fetch('/api/planner').then((r) => r.ok ? r.json() : {}).then((p) => TroveApp.zone(p.zone || ''), () => {})";

    // What lies over a page of Trove closes at a touch beside it.
    private static final String CLOSE = "(() => { const over = [...document.querySelectorAll('.modal, .shade')].pop();"
            + "if (over) over.click(); return !!over; })()";

    private final Activity activity;
    private final Told told;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable retry = this::open, doubt = this::stuck;
    private WebView view;
    // Nothing came of the last try; what loads now is an error; Trove has been here.
    private boolean failed, error, shown, resting, asking;
    private Look look = Look.DARK;
    private int anew;

    Web(Activity activity, Told told) {
        super(activity);
        this.activity = activity;
        this.told = told;
        make();
    }

    @SuppressLint("SetJavaScriptEnabled")
    private void make() {
        view = new WebView(activity);
        WebSettings settings = view.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setMediaPlaybackRequiresUserGesture(false);
        settings.setUserAgentString(settings.getUserAgentString() + " TroveTablet");
        // What scrolls into view is already drawn.
        settings.setOffscreenPreRaster(true);
        view.setRendererPriorityPolicy(WebView.RENDERER_PRIORITY_IMPORTANT, false);
        view.setBackgroundColor(Look.DARK.bg);
        view.setOverScrollMode(OVER_SCROLL_NEVER);
        // Only Trove's own pages are ever shown in this one.
        view.addJavascriptInterface(new Bridge(), "TroveApp");
        view.setWebViewClient(new Client());
        view.setWebChromeClient(new Chrome());
        view.setDownloadListener((url, agent, disposition, type, length) -> file(Uri.parse(url)));
        addView(view, new LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
    }

    void open() {
        main.removeCallbacks(retry);
        error = false;
        view.loadUrl(Net.ADDRESS + "/" + (shown && view.getUrl() != null && view.getUrl().contains("#")
                ? view.getUrl().substring(view.getUrl().indexOf('#')) : ""));
        check();
    }

    /** Does the page still answer? Whether Trove does is another matter. */
    private void check() {
        main.removeCallbacks(doubt);
        if (asking) return;
        main.postDelayed(doubt, 6000);
        view.evaluateJavascript("1", answer -> {
            main.removeCallbacks(doubt);
            anew = 0;
        });
    }

    /** It does not: it is made anew, and if that does not help, the whole app is. */
    private void stuck() {
        if (resting) return;
        Log.w("Trove", "the page does not answer");
        if (++anew > 2) Process.killProcess(Process.myPid());
        // Ended, its process calls onRenderProcessGone; a new page would share it.
        WebViewRenderProcess drawing = view.getWebViewRenderProcess();
        if (drawing == null || !drawing.terminate()) again();
    }

    private void again() {
        WebView gone = view;
        removeView(gone);
        gone.destroy();
        make();
        open();
    }

    boolean shown() {
        return shown && !failed;
    }

    boolean failed() {
        return failed;
    }

    void look(Look look) {
        this.look = look;
        view.setBackgroundColor(look.bg);
    }

    void rest() {
        resting = true;
        main.removeCallbacks(doubt);
        view.onPause();
        view.pauseTimers();
        CookieManager.getInstance().flush();
    }

    void wake() {
        resting = false;
        view.resumeTimers();
        view.onResume();
        if (failed) open();
        else check();
    }

    /** Closes what is open over the page, or goes to the page before. */
    void back() {
        view.evaluateJavascript(CLOSE, closed -> {
            if (!"true".equals(closed) && view.canGoBack()) view.goBack();
        });
    }

    private static boolean ours(Uri url) {
        return Net.ADDRESS.equals(url.getScheme() + "://" + url.getAuthority());
    }

    /** A file kept in Trove, or a page elsewhere: shown over Trove, never instead of it. */
    private void file(Uri url) {
        told.page(new Page(activity, look, url, ours(url), () -> told.page(null)));
    }

    /** What Trove's interface may ask, as window.TroveApp. */
    private final class Bridge {
        @JavascriptInterface
        public void signedIn() {
            main.post(() -> {
                told.signedIn();
                view.evaluateJavascript(ZONE, null);
            });
        }

        @JavascriptInterface
        public void openSettings() {
            main.post(told::settings);
        }

        /** The keyboard goes along with a light Trove; without a choice the tablet is dark. */
        @JavascriptInterface
        public void night(boolean dark) {
            main.post(() -> Tablet.night(activity, dark));
        }

        @JavascriptInterface
        public void look(boolean dark) {
            main.post(() -> told.look(dark));
        }

        @JavascriptInterface
        public void zone(String zone) {
            main.post(() -> Tablet.zone(activity, zone));
        }
    }

    private final class Client extends WebViewClient {
        @Override
        public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            Uri url = request.getUrl();
            boolean page = ours(url) && !String.valueOf(url.getPath()).startsWith("/api/");
            if (page) return false;
            if (ours(url) || "https".equals(url.getScheme()) || "http".equals(url.getScheme())) file(url);
            return true;
        }

        @Override
        public void onPageCommitVisible(WebView view, String url) {
            if (!error) view.evaluateJavascript(ASK, null);
        }

        // An error is a page too, and comes here after it was reported below.
        @Override
        public void onPageFinished(WebView view, String url) {
            if (error) return;
            failed = false;
            shown = true;
            view.evaluateJavascript(ASK, null);
            told.fetched();
        }

        @Override
        public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
            if (request.isForMainFrame()) missing();
        }

        @Override
        public void onReceivedHttpError(WebView view, WebResourceRequest request, WebResourceResponse answer) {
            if (request.isForMainFrame() && answer.getStatusCode() >= 500) missing();
        }

        @Override
        public boolean onRenderProcessGone(WebView gone, RenderProcessGoneDetail why) {
            again();
            return true;
        }
    }

    /** Trove did not answer: tried again until it does. */
    private void missing() {
        failed = error = true;
        main.removeCallbacks(retry);
        main.postDelayed(retry, 4000);
        told.fetched();
    }

    /** What a page asks for, and what the app needs for it. */
    private static final Map<String, String> NEEDED = Map.of(
            PermissionRequest.RESOURCE_AUDIO_CAPTURE, Manifest.permission.RECORD_AUDIO,
            PermissionRequest.RESOURCE_VIDEO_CAPTURE, Manifest.permission.CAMERA);

    private final class Chrome extends WebChromeClient {
        private CustomViewCallback leave;

        /** The page stands still until it has its answer. */
        private boolean ask(String what, String filled, boolean choice, Consumer<String> answer) {
            asking = true;
            told.page(new Ask(activity, look, what, filled, choice, said -> {
                asking = false;
                answer.accept(said);
            }, () -> told.page(null)));
            return true;
        }

        @Override
        public boolean onJsAlert(WebView view, String url, String what, JsResult result) {
            return ask(what, null, false, said -> result.confirm());
        }

        @Override
        public boolean onJsConfirm(WebView view, String url, String what, JsResult result) {
            return ask(what, null, true, said -> {
                if (said == null) result.cancel();
                else result.confirm();
            });
        }

        @Override
        public boolean onJsPrompt(WebView view, String url, String what, String filled, JsPromptResult result) {
            return ask(what, filled == null ? "" : filled, true, said -> {
                if (said == null) result.cancel();
                else result.confirm(said);
            });
        }

        @Override
        public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> chosen, FileChooserParams wanted) {
            chosen.onReceiveValue(null);
            told.page(new Ask(activity, look, "This tablet keeps no files of its own, so there is nothing to choose from.", null, false,
                    said -> { }, () -> told.page(null)));
            return true;
        }

        @Override
        public void onPermissionRequest(PermissionRequest request) {
            main.post(() -> {
                List<String> granted = new ArrayList<>();
                for (String wanted : request.getResources()) {
                    String needed = NEEDED.get(wanted);
                    if (needed != null && activity.checkSelfPermission(needed) == PackageManager.PERMISSION_GRANTED) granted.add(wanted);
                }
                if (granted.isEmpty() || !ours(request.getOrigin())) request.deny();
                else request.grant(granted.toArray(new String[0]));
            });
        }

        @Override
        public void onShowCustomView(View video, CustomViewCallback callback) {
            leave = callback;
            FrameLayout whole = new FrameLayout(activity);
            whole.setBackgroundColor(0xFF000000);
            whole.addView(video, new LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT, Gravity.CENTER));
            told.page(whole);
        }

        @Override
        public void onHideCustomView() {
            told.page(null);
            if (leave != null) leave.onCustomViewHidden();
            leave = null;
        }
    }
}
