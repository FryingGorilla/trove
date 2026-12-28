package app.trove.client;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.RadioGroup;
import android.widget.Toast;

import org.json.JSONException;
import org.json.JSONObject;

import java.time.LocalDate;

/** A small sheet to jot down a task or a note, also from "Share". */
public class QuickAddActivity extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        setContentView(R.layout.quick_add);
        // A dialog is only as wide as it is told to be.
        getWindow().setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        EditText text = findViewById(R.id.text);
        RadioGroup when = findViewById(R.id.when);
        boolean shared = Intent.ACTION_SEND.equals(getIntent().getAction());
        if (shared && state == null) {
            String subject = getIntent().getStringExtra(Intent.EXTRA_SUBJECT);
            String body = getIntent().getStringExtra(Intent.EXTRA_TEXT);
            text.setText(subject == null || body == null || body.startsWith(subject)
                    ? (body == null ? "" : body) : subject + "\n" + body);
            when.check(R.id.note);
        }
        text.setOnEditorActionListener((view, action, event) -> {
            if (action != EditorInfo.IME_ACTION_DONE) return false;
            add(text, when);
            return true;
        });
        findViewById(R.id.add).setOnClickListener((View v) -> add(text, when));
        findViewById(R.id.cancel).setOnClickListener((View v) -> finish());
        text.requestFocus();
    }

    private void add(EditText text, RadioGroup when) {
        String typed = text.getText().toString().trim();
        if (typed.isEmpty()) return;
        if (Store.token(this).isEmpty()) {
            startActivity(new Intent(this, MainActivity.class));
            finish();
            return;
        }
        try {
            int chosen = when.getCheckedRadioButtonId();
            if (chosen == R.id.note) {
                String[] lines = typed.split("\n", 2);
                boolean titled = lines.length > 1 && lines[0].length() <= 100;
                Store.queue(this, "POST", "notes", new JSONObject()
                        .put("title", titled ? lines[0] : "")
                        .put("body", titled ? lines[1] : typed));
            } else {
                LocalDate due = chosen == R.id.today ? LocalDate.now()
                        : chosen == R.id.tomorrow ? LocalDate.now().plusDays(1) : null;
                String line = typed.replace('\n', ' ');
                Store.queue(this, "POST", "todos", new JSONObject()
                        .put("title", line.length() > 500 ? line.substring(0, 500) : line)
                        .put("due", due == null ? "" : due.toString()));
            }
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        Sync.now(this);
        Toast.makeText(this, "Added to Trove", Toast.LENGTH_SHORT).show();
        finish();
    }
}
