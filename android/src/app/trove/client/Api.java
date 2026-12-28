package app.trove.client;

import android.content.Context;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;

/** Calls to the server. Never on the main thread. */
final class Api {
    private Api() {}

    /** The server answered, and refused. */
    static final class Refused extends IOException {
        final int status;

        Refused(int status, String why) {
            super(why.isEmpty() ? "the server said " + status : why);
            this.status = status;
        }
    }

    static String send(String url, String method, String header, String value, String body)
            throws IOException {
        HttpURLConnection link = (HttpURLConnection) new URL(url).openConnection();
        try {
            link.setRequestMethod(method);
            link.setConnectTimeout(8000);
            link.setReadTimeout(20000);
            link.setRequestProperty(header, value);
            if (body != null) {
                link.setDoOutput(true);
                link.setRequestProperty("Content-Type", "application/json");
                try (OutputStream out = link.getOutputStream()) {
                    out.write(body.getBytes(StandardCharsets.UTF_8));
                }
            }
            int status = link.getResponseCode();
            InputStream in = status < 400 ? link.getInputStream() : link.getErrorStream();
            String answer = in == null ? "" : read(in);
            if (status >= 400) throw new Refused(status, answer);
            return answer;
        } finally {
            link.disconnect();
        }
    }

    /** With the phone's own token. */
    static String call(Context c, String method, String path, String body) throws IOException {
        String server = Store.server(c);
        String token = Store.token(c);
        if (server.isEmpty() || token.isEmpty()) throw new IOException("not signed in");
        return send(server + "/api/" + path, method, "Authorization", "Bearer " + token, body);
    }

    private static String read(InputStream in) throws IOException {
        try (InputStream source = in) {
            ByteArrayOutputStream all = new ByteArrayOutputStream();
            byte[] part = new byte[8192];
            for (int n = source.read(part); n > 0 && all.size() < 4_000_000; n = source.read(part)) {
                all.write(part, 0, n);
            }
            return new String(all.toByteArray(), StandardCharsets.UTF_8);
        }
    }
}
