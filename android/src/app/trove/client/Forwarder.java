package app.trove.client;

import android.app.Notification;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.os.Parcelable;
import android.service.notification.NotificationListenerService;
import android.service.notification.StatusBarNotification;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Passes the notifications of the apps picked in settings on to the server's
 * inbox. It only reads: nothing is answered, opened or dismissed.
 */
public class Forwarder extends NotificationListenerService {
    @Override
    public void onNotificationPosted(StatusBarNotification posted) {
        String from = posted.getPackageName();
        if (!Store.forwarded(this).contains(from)) return;
        Notification note = posted.getNotification();
        // Not progress bars, calls in progress or "3 new messages" headings.
        if ((note.flags & (Notification.FLAG_ONGOING_EVENT | Notification.FLAG_GROUP_SUMMARY)) != 0) return;
        try {
            JSONArray items = read(from, note, posted.getPostTime());
            if (items.length() == 0) return;
            Store.queue(this, "POST", "inbox", new JSONObject().put("items", items));
            Sync.soon(this, null);
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    private String appName(String from) {
        try {
            PackageManager packages = getPackageManager();
            ApplicationInfo info = packages.getApplicationInfo(from, 0);
            return packages.getApplicationLabel(info).toString();
        } catch (PackageManager.NameNotFoundException e) {
            return from;
        }
    }

    private JSONArray read(String from, Notification note, long at) throws JSONException {
        String app = appName(from);
        Bundle extras = note.extras;
        String title = text(extras.getCharSequence(Notification.EXTRA_TITLE));
        String conversation = text(extras.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE));
        JSONArray items = new JSONArray();
        // Chats list their last messages one by one, each with who and when.
        Parcelable[] messages = extras.getParcelableArray(Notification.EXTRA_MESSAGES);
        if (messages != null) {
            for (int i = Math.max(0, messages.length - 5); i < messages.length; i++) {
                if (!(messages[i] instanceof Bundle)) continue;
                Bundle message = (Bundle) messages[i];
                String body = text(message.getCharSequence("text"));
                String sender = text(message.getCharSequence("sender"));
                long time = message.getLong("time", at);
                // No sender means it is one's own reply.
                if (body.isEmpty() || (sender.isEmpty() && !conversation.isEmpty())) continue;
                if (sender.isEmpty()) sender = title;
                items.put(item(app, sender, conversation, body, time, from));
            }
            if (items.length() > 0) return items;
        }
        String body = text(extras.getCharSequence(Notification.EXTRA_BIG_TEXT));
        if (body.isEmpty()) body = text(extras.getCharSequence(Notification.EXTRA_TEXT));
        if (title.isEmpty() && body.isEmpty()) return items;
        return items.put(item(app, title, "", body, at, from));
    }

    private static JSONObject item(String app, String sender, String title, String body, long at, String from)
            throws JSONException {
        // The same message, shown again, keeps the same key.
        long minute = at / 60000;
        String key = from + "|" + minute + "|" + Integer.toHexString((sender + "\n" + body).hashCode());
        return new JSONObject().put("app", app).put("sender", cut(sender, 200)).put("title", cut(title, 300))
                .put("text", cut(body, 4000)).put("key", key).put("at", at / 1000);
    }

    private static String text(CharSequence value) {
        return value == null ? "" : value.toString().trim();
    }

    private static String cut(String value, int limit) {
        return value.length() > limit ? value.substring(0, limit) : value;
    }
}
