package app.trove.tablet;

import android.annotation.SuppressLint;
import android.content.Context;
import android.text.InputType;
import android.view.Gravity;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;

import java.util.function.Consumer;

/** What Trove's page asks with the browser's own questions, in Trove's look. */
@SuppressLint("ViewConstructor")
final class Ask extends FrameLayout {
    private final Consumer<String> told;
    private final Runnable closed;
    private EditText line;
    private boolean answered;

    /**
     * Without "filled" there is nothing to type, and without "choice" only one
     * answer. The answer is null for no; it is always given, whatever closes this.
     */
    Ask(Context c, Look look, String what, String filled, boolean choice, Consumer<String> told, Runnable closed) {
        super(c);
        this.told = told;
        this.closed = closed;
        setBackgroundColor(0x99000000);
        setOnClickListener(v -> answer(null));

        LinearLayout card = Look.column(c);
        card.setBackground(Look.round(look.surface, 18));
        card.setPadding(Look.dp(20), Look.dp(20), Look.dp(20), Look.dp(20));
        card.setClickable(true);
        // First the question, then what there is to know about it.
        int end = what.indexOf("? ") + 1;
        card.addView(look.title(c, end > 0 ? what.substring(0, end) : what, 18));
        if (end > 0) card.addView(look.text(c, what.substring(end).trim(), 15, look.muted), Look.below(Look.wide(), 8));
        if (filled != null) {
            line = look.line(c, "");
            line.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            line.setText(filled);
            line.selectAll();
            line.setOnEditorActionListener((v, action, event) -> {
                answer(line.getText().toString());
                return true;
            });
            card.addView(line, Look.below(Look.wide(), 14));
        }
        LinearLayout row = Look.row(c);
        row.setGravity(Gravity.END);
        if (choice) row.addView(look.button(c, "Cancel", 0, false, v -> answer(null)));
        row.addView(look.button(c, choice && filled == null ? verb(what) : "OK", 0, true,
                v -> answer(line == null ? "" : line.getText().toString())), Look.after(Look.tight(), 10));
        card.addView(row, Look.below(Look.wide(), 20));

        int margin = Look.dp(24);
        LayoutParams where = new LayoutParams(Math.min(Look.dp(440), getResources().getDisplayMetrics().widthPixels - 2 * margin),
                LayoutParams.WRAP_CONTENT, Gravity.CENTER);
        addView(card, where);
    }

    /** "Delete the note?" is answered with "Delete". */
    private static String verb(String question) {
        String[] words = question.split("[ ?]", 3);
        if (!question.contains("?") || words.length < 2) return "OK";
        return words[1].equals("out") || words[1].equals("off") ? words[0] + " " + words[1] : words[0];
    }

    void answer(String what) {
        if (answered) return;
        answered = true;
        if (line != null) keyboard().hideSoftInputFromWindow(getWindowToken(), 0);
        told.accept(what);
        closed.run();
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        if (line == null) return;
        line.requestFocus();
        post(() -> keyboard().showSoftInput(line, 0));
    }

    private InputMethodManager keyboard() {
        return getContext().getSystemService(InputMethodManager.class);
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        // Taken away by something else: the page is waiting all the same.
        if (!answered) told.accept(null);
        answered = true;
    }
}
