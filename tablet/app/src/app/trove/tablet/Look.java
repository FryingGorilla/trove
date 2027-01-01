package app.trove.tablet;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.graphics.Canvas;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

/** Trove's own colours and shapes, for what is drawn outside its page. */
final class Look {
    final boolean dark;
    final int bg, surface, raised, fg, muted, line, accent, onAccent, warn;

    private Look(boolean dark, int bg, int surface, int raised, int fg, int muted, int line, int accent,
            int onAccent, int warn) {
        this.dark = dark;
        this.bg = bg;
        this.surface = surface;
        this.raised = raised;
        this.fg = fg;
        this.muted = muted;
        this.line = line;
        this.accent = accent;
        this.onAccent = onAccent;
        this.warn = warn;
    }

    static final Look LIGHT = new Look(false, 0xFFF4F4F5, 0xFFFFFFFF, 0xFFECECEF, 0xFF171717, 0xFF66666D,
            0xFFE4E4E7, 0xFF2563EB, 0xFFFFFFFF, 0xFFC2410C);
    static final Look DARK = new Look(true, 0xFF0F0F10, 0xFF19191B, 0xFF27272B, 0xFFEDEDED, 0xFF9A9AA2,
            0xFF2C2C30, 0xFF60A5FA, 0xFF0B1B33, 0xFFFB923C);

    static int dp(float value) {
        return Math.round(value * Resources.getSystem().getDisplayMetrics().density);
    }

    static int fade(int color, float alpha) {
        return color & 0xFFFFFF | Math.round(255 * alpha) << 24;
    }

    static GradientDrawable round(int color, float radius) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(color);
        shape.setCornerRadius(dp(radius));
        return shape;
    }

    /** The same, answering to a touch. */
    Drawable pressed(int color, float radius) {
        return new RippleDrawable(ColorStateList.valueOf(fade(fg, 0.16f)), round(color, radius),
                round(0xFFFFFFFF, radius));
    }

    TextView text(Context c, CharSequence what, float size, int color) {
        TextView view = new TextView(c);
        view.setText(what);
        view.setTextSize(size);
        view.setTextColor(color);
        view.setLineSpacing(0, 1.15f);
        return view;
    }

    TextView title(Context c, CharSequence what, float size) {
        TextView view = text(c, what, size, fg);
        view.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        return view;
    }

    ImageView icon(Context c, int what, int color, int size) {
        ImageView view = new ImageView(c);
        view.setImageResource(what);
        view.setImageTintList(ColorStateList.valueOf(color));
        view.setLayoutParams(new LinearLayout.LayoutParams(dp(size), dp(size)));
        return view;
    }

    /** A button with a word, and an icon when it has one. */
    TextView button(Context c, String what, int icon, boolean main, View.OnClickListener click) {
        TextView view = new Centred(c);
        view.setText(what);
        view.setTextSize(15);
        view.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        int color = main ? onAccent : fg;
        view.setTextColor(color);
        view.setGravity(Gravity.CENTER_VERTICAL);
        view.setMinHeight(dp(46));
        view.setPadding(dp(18), 0, dp(18), 0);
        view.setBackground(pressed(main ? accent : raised, 12));
        if (icon != 0) {
            Drawable drawn = c.getDrawable(icon).mutate();
            drawn.setTint(color);
            drawn.setBounds(0, 0, dp(18), dp(18));
            view.setCompoundDrawables(drawn, null, null, null);
            view.setCompoundDrawablePadding(dp(9));
        }
        view.setOnClickListener(click);
        return view;
    }

    /** A line to type in. */
    EditText line(Context c, String hint) {
        EditText view = new EditText(c);
        view.setHint(hint);
        view.setSingleLine();
        view.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        view.setTextSize(16);
        view.setTextColor(fg);
        view.setHintTextColor(muted);
        view.setBackground(round(raised, 12));
        view.setPadding(dp(14), dp(12), dp(14), dp(12));
        return view;
    }

    static LinearLayout column(Context c) {
        LinearLayout view = new LinearLayout(c);
        view.setOrientation(LinearLayout.VERTICAL);
        return view;
    }

    static LinearLayout row(Context c) {
        LinearLayout view = new LinearLayout(c);
        view.setGravity(Gravity.CENTER_VERTICAL);
        return view;
    }

    static LinearLayout.LayoutParams wide() {
        return new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
    }

    /** Takes what is left of a row. */
    static LinearLayout.LayoutParams rest() {
        return new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1);
    }

    static LinearLayout.LayoutParams below(LinearLayout.LayoutParams where, int gap) {
        where.topMargin = dp(gap);
        return where;
    }

    static LinearLayout.LayoutParams after(LinearLayout.LayoutParams where, int gap) {
        where.leftMargin = dp(gap);
        return where;
    }

    static LinearLayout.LayoutParams tight() {
        return new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
    }

    /** Icon and word together in the middle: Android leaves the icon at the edge. */
    private static final class Centred extends TextView {
        Centred(Context c) {
            super(c);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            float used = getCompoundPaddingLeft() - getPaddingLeft() + getLayout().getLineWidth(0);
            canvas.translate(Math.max(0, (getWidth() - getPaddingLeft() - getPaddingRight() - used) / 2), 0);
            super.onDraw(canvas);
        }
    }
}
