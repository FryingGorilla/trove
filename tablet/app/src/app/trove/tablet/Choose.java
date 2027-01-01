package app.trove.tablet;

import android.annotation.SuppressLint;
import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.widget.LinearLayout;
import android.widget.TextView;

/** Choosing a pattern: the old one if there is one, the new one, and again. */
@SuppressLint("ViewConstructor")
final class Choose extends LinearLayout {
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable done;
    private final Look look;
    private final TextView title, hint;
    private final Pattern pattern;
    private final boolean first;
    private String old, chosen;

    Choose(Context c, Look look, Runnable done) {
        super(c);
        this.done = done;
        this.look = look;
        first = !Key.exists(c);
        setOrientation(VERTICAL);
        setGravity(Gravity.CENTER);
        setBackgroundColor(look.bg);
        setClickable(true);
        title = look.title(c, "", 26);
        hint = look.text(c, "", 16, look.muted);
        hint.setGravity(Gravity.CENTER);
        addView(title, Look.tight());
        addView(hint, Look.below(Look.tight(), 10));
        pattern = new Pattern(c, this::drawn);
        pattern.look(look);
        addView(pattern, Look.below(Look.tight(), 24));
        // The first one is not skipped: without it anybody opens Trove here.
        if (!first) addView(look.button(c, "Cancel", 0, false, v -> done.run()), Look.below(Look.tight(), 24));
        if (first) ask("Draw a pattern", "It opens Trove on this tablet from now on, instead of your password.");
        else ask("Your pattern now", "Before you choose another");
    }

    private void ask(String what, String more) {
        title.setText(what);
        hint.setText(more);
        hint.setTextColor(look.muted);
    }

    private void complain(String what) {
        pattern.wrong();
        hint.setText(what);
        hint.setTextColor(look.warn);
    }

    private void drawn(String cells) {
        if (!first && old == null) {
            pattern.rest(true);
            new Thread(() -> {
                long answer = Key.check(getContext(), cells);
                main.post(() -> {
                    pattern.rest(false);
                    if (answer == Key.RIGHT) {
                        old = cells;
                        pattern.clear();
                        ask("Draw the new pattern", "Over at least 4 dots");
                    } else {
                        complain(answer > 0 ? "Too many tries. Wait " + (answer + 999) / 1000 + " s" : "Not that one");
                    }
                });
            }).start();
        } else if (cells.length() < 4) {
            complain("Over at least 4 dots");
        } else if (chosen == null) {
            chosen = cells;
            pattern.clear();
            ask("Once more", "To be sure of it");
        } else if (!chosen.equals(cells)) {
            chosen = null;
            complain("That was another one. Choose again");
        } else {
            pattern.rest(true);
            new Thread(() -> {
                boolean kept = Key.change(getContext(), old, cells);
                main.post(() -> {
                    pattern.rest(false);
                    if (kept) {
                        done.run();
                    } else {
                        chosen = null;
                        complain("The tablet did not keep it. Try another one");
                    }
                });
            }).start();
        }
    }
}
