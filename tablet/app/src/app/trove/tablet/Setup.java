package app.trove.tablet;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.List;

/** The few things said or asked before Trove can be shown. */
final class Setup {
    private Setup() {}

    /** One thing in the middle of an empty page. `icon` may be 0, `content` null. */
    static View page(Context c, Look look, int icon, String title, String text, View content) {
        LinearLayout column = Look.column(c);
        column.setGravity(Gravity.CENTER_HORIZONTAL);
        column.setPadding(Look.dp(24), Look.dp(40), Look.dp(24), Look.dp(40));
        if (icon != 0) column.addView(look.icon(c, icon, look.accent, 40));
        TextView head = look.title(c, title, 26);
        head.setGravity(Gravity.CENTER);
        column.addView(head, Look.below(Look.tight(), icon != 0 ? 18 : 0));
        if (!text.isEmpty()) {
            TextView more = look.text(c, text, 16, look.muted);
            more.setGravity(Gravity.CENTER);
            more.setMaxWidth(Look.dp(420));
            column.addView(more, Look.below(Look.tight(), 10));
        }
        if (content != null) {
            LinearLayout.LayoutParams where = Look.below(new LinearLayout.LayoutParams(
                    Math.min(Look.dp(420), c.getResources().getDisplayMetrics().widthPixels - Look.dp(48)),
                    LinearLayout.LayoutParams.WRAP_CONTENT), 26);
            column.addView(content, where);
        }
        // In the middle when it fits, scrolled when it does not.
        LinearLayout middle = Look.column(c);
        middle.setGravity(Gravity.CENTER);
        middle.addView(column, Look.wide());
        ScrollView whole = new ScrollView(c);
        whole.setFillViewport(true);
        whole.setBackgroundColor(look.bg);
        whole.setClickable(true);
        whole.addView(middle);
        return whole;
    }

    static View card(Context c, Look look, View inside) {
        LinearLayout card = Look.column(c);
        card.setBackground(Look.round(look.surface, 18));
        card.setPadding(Look.dp(6), Look.dp(6), Look.dp(6), Look.dp(6));
        card.addView(inside, Look.wide());
        return card;
    }

    static View code(Context c, List<String> rows, String address, Look look) {
        LinearLayout column = Look.column(c);
        column.setGravity(Gravity.CENTER_HORIZONTAL);
        column.addView(new Code(c, rows), new LinearLayout.LayoutParams(Look.dp(252), Look.dp(252)));
        TextView text = look.text(c, address, 14, look.fg);
        text.setGravity(Gravity.CENTER);
        text.setTextIsSelectable(true);
        column.addView(text, Look.below(Look.wide(), 16));
        return column;
    }

    /** A code for another phone's camera. */
    @SuppressLint("ViewConstructor")
    private static final class Code extends View {
        private final List<String> rows;
        private final Paint paint = new Paint();

        Code(Context c, List<String> rows) {
            super(c);
            this.rows = rows;
            setBackground(Look.round(0xFFFFFFFF, 18));
            setContentDescription("Code to scan with a phone");
        }

        @Override
        protected void onDraw(Canvas canvas) {
            if (rows.isEmpty()) return;
            paint.setColor(0xFF0F0F10);
            int cell = (getWidth() - Look.dp(32)) / rows.size(), edge = (getWidth() - cell * rows.size()) / 2;
            for (int y = 0; y < rows.size(); y++) {
                for (int x = 0; x < rows.get(y).length(); x++) {
                    if (rows.get(y).charAt(x) != '1') continue;
                    canvas.drawRect(edge + x * cell, edge + y * cell, edge + (x + 1) * cell, edge + (y + 1) * cell, paint);
                }
            }
        }
    }
}
