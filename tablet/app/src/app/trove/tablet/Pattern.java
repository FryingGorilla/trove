package app.trove.tablet;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.view.MotionEvent;
import android.view.View;

/** Nine dots to draw a pattern over. Its cells are told as 1 to 9, like a keypad. */
final class Pattern extends View {
    interface Drawn {
        void drawn(String cells);
    }

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path = new Path();
    private final StringBuilder cells = new StringBuilder();
    private final float[] size = new float[10];
    private final Drawn then;
    private final Runnable clearing = this::clear;
    private Look look = Look.DARK;
    private boolean drawing, wrong, resting;
    private float x, y;

    Pattern(Context c, Drawn then) {
        super(c);
        this.then = then;
        paint.setStrokeCap(Paint.Cap.ROUND);
        paint.setStrokeJoin(Paint.Join.ROUND);
        setContentDescription("Draw your pattern");
    }

    void look(Look look) {
        this.look = look;
        invalidate();
    }

    /** Shows that it was not the one, for a moment. */
    void wrong() {
        wrong = true;
        invalidate();
        postDelayed(clearing, 700);
    }

    void clear() {
        wrong = drawing = false;
        cells.setLength(0);
        invalidate();
    }

    /** While it is being checked, or has to wait. */
    void rest(boolean resting) {
        this.resting = resting;
        setAlpha(resting && cells.length() == 0 ? 0.35f : 1);
    }

    @Override
    protected void onMeasure(int width, int height) {
        int most = Look.dp(312);
        int side = Math.min(most, Math.min(room(width, most), room(height, most)));
        setMeasuredDimension(side, side);
    }

    private static int room(int spec, int most) {
        return MeasureSpec.getMode(spec) == MeasureSpec.UNSPECIFIED ? most : MeasureSpec.getSize(spec);
    }

    private float across(int cell) {
        return getWidth() * ((cell - 1) % 3 * 2 + 1) / 6f;
    }

    private float down(int cell) {
        return getHeight() * ((cell - 1) / 3 * 2 + 1) / 6f;
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                if (resting) return false;
                removeCallbacks(clearing);
                clear();
                drawing = true;
                getParent().requestDisallowInterceptTouchEvent(true);
                at(event.getX(), event.getY());
                break;
            case MotionEvent.ACTION_MOVE:
                if (!drawing) return true;
                for (int i = 0; i < event.getHistorySize(); i++) at(event.getHistoricalX(i), event.getHistoricalY(i));
                at(event.getX(), event.getY());
                break;
            case MotionEvent.ACTION_UP:
                if (!drawing) return true;
                drawing = false;
                invalidate();
                // A touch that reached no dot was no try.
                if (cells.length() == 1) clear();
                else if (cells.length() > 0) then.drawn(cells.toString());
                break;
            case MotionEvent.ACTION_CANCEL:
                clear();
                break;
            default:
        }
        return true;
    }

    private void at(float x, float y) {
        this.x = x;
        this.y = y;
        float reach = getWidth() / 6f * 0.72f;
        for (int cell = 1; cell <= 9; cell++) {
            if (!has(cell) && Math.hypot(x - across(cell), y - down(cell)) < reach) add(cell);
        }
        invalidate();
    }

    private boolean has(int cell) {
        return cells.indexOf(String.valueOf(cell)) >= 0;
    }

    private void add(int cell) {
        if (cells.length() > 0) {
            // A line over a dot takes it along, as on every such lock.
            int last = cells.charAt(cells.length() - 1) - '1', next = cell - 1;
            int columns = last % 3 + next % 3, rows = last / 3 + next / 3;
            int middle = columns % 2 == 0 && rows % 2 == 0 ? rows / 2 * 3 + columns / 2 + 1 : 0;
            if (middle > 0 && middle != cell && middle != last + 1 && !has(middle)) cells.append(middle);
        }
        cells.append(cell);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        int color = wrong ? look.warn : look.accent;
        if (cells.length() > 0) {
            path.rewind();
            path.moveTo(across(cells.charAt(0) - '0'), down(cells.charAt(0) - '0'));
            for (int i = 1; i < cells.length(); i++) path.lineTo(across(cells.charAt(i) - '0'), down(cells.charAt(i) - '0'));
            if (drawing) path.lineTo(x, y);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(Look.dp(5));
            paint.setColor(Look.fade(color, 0.45f));
            canvas.drawPath(path, paint);
        }
        paint.setStyle(Paint.Style.FILL);
        boolean moving = false;
        for (int cell = 1; cell <= 9; cell++) {
            float wanted = has(cell) ? 1 : 0;
            size[cell] += (wanted - size[cell]) * 0.35f;
            if (Math.abs(wanted - size[cell]) > 0.01f) moving = true;
            else size[cell] = wanted;
            if (size[cell] > 0) {
                paint.setColor(Look.fade(color, 0.22f * size[cell]));
                canvas.drawCircle(across(cell), down(cell), Look.dp(8 + 16 * size[cell]), paint);
            }
            paint.setColor(wanted > 0 ? color : Look.fade(look.fg, 0.55f));
            canvas.drawCircle(across(cell), down(cell), Look.dp(5.5f + 2.5f * size[cell]), paint);
        }
        if (moving) postInvalidateOnAnimation();
    }
}
