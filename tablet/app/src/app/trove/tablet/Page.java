package app.trove.tablet;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.pdf.PdfRenderer;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.MimeTypeMap;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.BaseAdapter;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.MediaController;
import android.widget.TextView;
import android.widget.VideoView;

import java.io.DataInputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Something opened from Trove: a file kept there, or an article elsewhere. */
@SuppressLint("ViewConstructor")
final class Page extends LinearLayout {
    // Shown as they are, whatever they are called by the server.
    private static final Set<String> WORDS = Set.of("txt", "md", "csv", "tsv", "log", "json", "xml", "html", "css", "js",
            "ts", "svelte", "py", "rs", "go", "c", "h", "cpp", "java", "kt", "sh", "sql", "tex", "yml", "yaml", "toml", "ini");
    private static final int LONGEST = 1 << 20;

    private final Look look;
    private final FrameLayout content;
    private final TextView name;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final boolean ours;
    private final Runnable over;
    private WebView web;
    private VideoView film;
    private PdfRenderer pages;
    private volatile boolean gone;
    private final ExecutorService drawing = Executors.newSingleThreadExecutor();

    Page(Context c, Look look, Uri url, boolean ours, Runnable over) {
        super(c);
        this.look = look;
        this.over = over;
        this.ours = ours;
        setOrientation(VERTICAL);
        setBackgroundColor(look.bg);
        setClickable(true);
        LinearLayout head = Look.row(c);
        head.setPadding(Look.dp(8), Look.dp(4), Look.dp(16), Look.dp(4));
        ImageView close = look.icon(c, R.drawable.ic_arrow_left, look.fg, 48);
        close.setPadding(Look.dp(12), Look.dp(12), Look.dp(12), Look.dp(12));
        close.setBackground(look.pressed(0, 24));
        close.setContentDescription("Back to Trove");
        close.setOnClickListener(v -> over.run());
        head.addView(close);
        name = look.title(c, ours ? last(url.getQueryParameter("path")) : url.getHost(), 16);
        name.setSingleLine();
        head.addView(name, Look.after(Look.rest(), 6));
        addView(head, Look.wide());
        content = new FrameLayout(c);
        addView(content, new LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        web = show();
        String file = ours ? last(url.getQueryParameter("path")) : "", kind = kind(file, "");
        // Pictures and pages are for the browser; the rest has a better place here.
        if (file.isEmpty() || kind.startsWith("image/")) {
            content.addView(web);
            web.loadUrl(url.toString());
        } else {
            open(url.toString(), file, kind);
        }
    }

    private static String kind(String file, String told) {
        String ending = file.substring(file.lastIndexOf('.') + 1).toLowerCase(Locale.ROOT);
        if (WORDS.contains(ending)) return "text/plain";
        String known = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ending);
        return known == null ? told : known;
    }

    private static String last(String path) {
        return path == null ? "" : path.substring(path.lastIndexOf('/') + 1);
    }

    /** What a file is called, by the server or else by its address. */
    private static String called(String at, String disposition) {
        Matcher found = Pattern.compile("filename\\*=UTF-8''([^;]+)|filename=\"?([^\";]+)").matcher(disposition == null ? "" : disposition);
        String best = null;
        while (found.find()) best = found.group(1) != null ? Uri.decode(found.group(1)) : best == null ? found.group(2) : best;
        return best != null ? best : last(Uri.parse(at).getPath());
    }

    @SuppressLint("SetJavaScriptEnabled")
    private WebView show() {
        WebView web = new WebView(getContext());
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(!ours);
        settings.setDomStorageEnabled(!ours);
        settings.setAllowFileAccess(false);
        settings.setUseWideViewPort(true);
        settings.setLoadWithOverviewMode(true);
        settings.setBuiltInZoomControls(true);
        settings.setDisplayZoomControls(false);
        CookieManager.getInstance().setAcceptThirdPartyCookies(web, false);
        web.setBackgroundColor(ours ? look.bg : 0xFFFFFFFF);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                String scheme = request.getUrl().getScheme();
                return !"https".equals(scheme) && !"http".equals(scheme);
            }

            @Override
            public void onPageFinished(WebView view, String at) {
                if (!ours && view.getTitle() != null && !view.getTitle().isEmpty()) name.setText(view.getTitle());
            }

            @Override
            public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail why) {
                over.run();
                return true;
            }
        });
        // What a page cannot show is a file.
        web.setDownloadListener((at, agent, disposition, type, length) -> open(at, called(at, disposition), String.valueOf(type)));
        return web;
    }

    /** Back within the page; false when it is time to leave it. */
    boolean back() {
        if (!web.canGoBack() || web.getParent() == null) return false;
        web.goBack();
        return true;
    }

    private TextView say(String what) {
        content.removeAllViews();
        TextView text = look.text(getContext(), what, 16, look.muted);
        text.setPadding(Look.dp(24), Look.dp(24), Look.dp(24), Look.dp(24));
        content.addView(text);
        return text;
    }

    private void open(String at, String file, String type) {
        name.setText(file);
        String kind = kind(file, type);
        if (kind.startsWith("application/pdf")) fetch(at, this::document);
        else if (kind.startsWith("audio/") || kind.startsWith("video/")) fetch(at, this::play);
        else if (kind.startsWith("text/")) fetch(at, this::words);
        else say("This kind of file cannot be shown on the tablet.");
    }

    private interface Opening {
        void open(File file) throws IOException;
    }

    /** Brings the whole file here first: a film is watched back and forth, and Trove hands it out only once. */
    private void fetch(String at, Opening opening) {
        TextView saying = say("Opening\u2026");
        String cookie = ours ? CookieManager.getInstance().getCookie(at) : null;
        File kept = new File(getContext().getCacheDir(), "opened");
        drawing.execute(() -> {
            try {
                HttpURLConnection link = (HttpURLConnection) new URL(at).openConnection();
                if (cookie != null) link.setRequestProperty("Cookie", cookie);
                long whole = link.getContentLengthLong(), got = 0, told = 0;
                try (InputStream in = link.getInputStream(); OutputStream out = new FileOutputStream(kept)) {
                    byte[] part = new byte[1 << 16];
                    for (int more = in.read(part); more >= 0 && !gone; more = in.read(part)) {
                        out.write(part, 0, more);
                        got += more;
                        long percent = whole > 0 ? got * 100 / whole : 0;
                        if (percent < told + 5) continue;
                        told = percent;
                        main.post(() -> saying.setText("Opening\u2026 " + percent + "%"));
                    }
                }
                if (!gone) opening.open(kept);
            } catch (IOException | SecurityException e) {
                main.post(() -> say("It could not be opened: " + e.getMessage()));
            }
        });
    }

    private void document(File file) throws IOException {
        pages = new PdfRenderer(ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY));
        main.post(this::read);
    }

    private void words(File file) throws IOException {
        byte[] some = new byte[(int) Math.min(LONGEST, file.length())];
        try (DataInputStream in = new DataInputStream(new FileInputStream(file))) {
            in.readFully(some);
        }
        String text = new String(some, StandardCharsets.UTF_8) + (file.length() > LONGEST ? "\n\n\u2026 and more" : "");
        String page = "<meta name=viewport content='width=device-width'><style>body { margin: 24px; background: #"
                + colour(look.bg) + "; color: #" + colour(look.fg) + "; } pre { font: 15px/1.5 sans-serif;"
                + " white-space: pre-wrap; overflow-wrap: anywhere; margin: 0; }</style><pre>" + TextUtils.htmlEncode(text) + "</pre>";
        main.post(() -> {
            if (gone || web == null) return;
            content.removeAllViews();
            content.addView(web);
            web.loadDataWithBaseURL(null, page, "text/html", "utf-8", null);
        });
    }

    private static String colour(int c) {
        return String.format("%06x", c & 0xFFFFFF);
    }

    private void play(File file) {
        main.post(() -> {
            if (gone) return;
            content.removeAllViews();
            film = new VideoView(getContext());
            MediaController controls = new MediaController(getContext());
            film.setMediaController(controls);
            film.setOnPreparedListener(player -> {
                film.start();
                controls.show(0);
            });
            film.setOnErrorListener((player, what, more) -> {
                say("It could not be played on the tablet.");
                return true;
            });
            content.addView(film, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT, Gravity.CENTER));
            film.setVideoPath(file.getPath());
        });
    }

    private void read() {
        ListView list = new ListView(getContext());
        list.setDivider(null);
        list.setDividerHeight(Look.dp(10));
        list.setSelector(android.R.color.transparent);
        int count = pages.getPageCount();
        list.setAdapter(new BaseAdapter() {
            @Override
            public int getCount() {
                return count;
            }

            @Override
            public Object getItem(int page) {
                return page;
            }

            @Override
            public long getItemId(int page) {
                return page;
            }

            @Override
            public View getView(int page, View old, ViewGroup parent) {
                ImageView sheet = old != null ? (ImageView) old : new ImageView(getContext());
                sheet.setAdjustViewBounds(true);
                sheet.setBackgroundColor(0xFFFFFFFF);
                sheet.setMinimumHeight(parent.getWidth());
                sheet.setImageDrawable(null);
                sheet.setTag(page);
                draw(page, parent.getWidth(), sheet);
                return sheet;
            }
        });
        content.removeAllViews();
        content.addView(list);
    }

    private void draw(int number, int width, ImageView sheet) {
        drawing.execute(() -> {
            if (!Integer.valueOf(number).equals(sheet.getTag()) || pages == null) return;
            try (PdfRenderer.Page page = pages.openPage(number)) {
                Bitmap drawn = Bitmap.createBitmap(width, Math.max(1, width * page.getHeight() / page.getWidth()),
                        Bitmap.Config.ARGB_8888);
                drawn.eraseColor(0xFFFFFFFF);
                page.render(drawn, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY);
                main.post(() -> {
                    if (Integer.valueOf(number).equals(sheet.getTag())) sheet.setImageBitmap(drawn);
                });
            }
        });
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        gone = true;
        if (film != null) film.stopPlayback();
        content.removeAllViews();
        web.destroy();
        drawing.execute(() -> {
            if (pages != null) pages.close();
            pages = null;
            new File(getContext().getCacheDir(), "opened").delete();
        });
        drawing.shutdown();
    }
}
