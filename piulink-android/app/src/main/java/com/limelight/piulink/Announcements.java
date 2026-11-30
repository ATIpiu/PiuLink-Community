package com.limelight.piulink;

import android.content.Context;
import android.graphics.Typeface;
import android.os.Build;
import android.os.SystemClock;
import android.text.TextUtils;
import android.util.AttributeSet;
import android.util.TypedValue;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import com.limelight.R;
import com.limelight.utils.TouchDialog;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;
import okhttp3.Call;
import okhttp3.Callback;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.Response;
import okhttp3.ResponseBody;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

public final class Announcements extends LinearLayout {
    private static final int BYTE_LIMIT = 16_384;
    private static final OkHttpClient HTTP = new OkHttpClient.Builder()
            .followRedirects(false).followSslRedirects(false).callTimeout(5, TimeUnit.SECONDS).build();
    private static final Request FEED = new Request.Builder()
            .url("https://atipiu.github.io/PiuLink-Community/announcements.json")
            .header("Cache-Control", "no-cache").build();
    private long lastAttempt = -60_000;

    public Announcements(Context context, AttributeSet attrs) {
        super(context, attrs);
        setOrientation(VERTICAL);
        setVisibility(GONE);
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        refresh();
    }

    public void refresh() {
        long now = SystemClock.elapsedRealtime();
        if (!isAttachedToWindow() || now - lastAttempt < 60_000) return;
        lastAttempt = now;
        HTTP.newCall(FEED).enqueue(new Callback() {
            @Override public void onFailure(Call call, IOException error) { }

            @Override public void onResponse(Call call, Response response) {
                try (Response closed = response) {
                    ResponseBody body = closed.body();
                    if (!closed.isSuccessful() || body == null || body.source().request(BYTE_LIMIT + 1)) return;
                    List<Item> items = readItems(new JSONObject(body.source().readUtf8()));
                    if (items != null) post(() -> { if (isAttachedToWindow()) showItems(items); });
                } catch (IOException | JSONException ignored) {
                }
            }
        });
    }

    private static List<Item> readItems(JSONObject root) {
        JSONArray entries = root.optJSONArray("items");
        if (!(root.opt("version") instanceof Number) || root.optInt("version") != 1 || entries == null) return null;
        List<Item> items = new ArrayList<>();
        for (int index = 0; index < Math.min(entries.length(), 3); index++) {
            JSONObject entry = entries.optJSONObject(index);
            if (entry == null || !(entry.opt("title") instanceof String) || !(entry.opt("body") instanceof String)) continue;
            String title = entry.optString("title");
            String body = entry.optString("body");
            if (!title.trim().isEmpty() && !body.trim().isEmpty() && title.length() <= 100 && body.length() <= 600)
                items.add(new Item(title, body));
        }
        return items;
    }

    private void showItems(List<Item> items) {
        removeAllViews();
        if (items.isEmpty()) {
            setVisibility(View.GONE);
            return;
        }
        int inset = Math.round(14 * getResources().getDisplayMetrics().density);
        setPadding(inset, inset, inset, inset / 2);
        setBackgroundResource(R.drawable.bg_empty_state);
        TextView label = new TextView(getContext());
        label.setText(R.string.official_announcements);
        label.setTextSize(14);
        label.setTypeface(null, Typeface.BOLD);
        label.setTextColor(getContext().getColor(R.color.piulink_text_secondary));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) label.setAccessibilityHeading(true);
        addView(label);
        for (Item item : items) {
            LinearLayout row = new LinearLayout(getContext());
            row.setOrientation(VERTICAL);
            row.setPadding(0, inset / 2, 0, inset / 2);
            TypedValue highlight = new TypedValue();
            if (getContext().getTheme().resolveAttribute(android.R.attr.selectableItemBackground, highlight, true)) {
                row.setBackgroundResource(highlight.resourceId);
            }
            LayoutParams params = new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
            TextView title = new TextView(getContext());
            title.setText(item.title);
            title.setTextSize(16);
            title.setTextColor(getContext().getColor(R.color.piulink_text_primary));
            title.setTypeface(null, Typeface.BOLD);
            title.setMaxLines(1);
            title.setEllipsize(TextUtils.TruncateAt.END);
            TextView body = new TextView(getContext());
            body.setText(item.body);
            body.setTextSize(14);
            body.setTextColor(getContext().getColor(R.color.piulink_text_secondary));
            body.setMaxLines(2);
            body.setEllipsize(TextUtils.TruncateAt.END);
            row.addView(title);
            row.addView(body);
            row.setOnClickListener(view -> new TouchDialog(getContext()).setTitle(item.title).setMessage(item.body)
                    .setPositiveButton(android.R.string.ok, null).show());
            row.setFocusable(true);
            addView(row, params);
        }
        setVisibility(View.VISIBLE);
    }

    private static final class Item {
        final String title;
        final String body;
        Item(String title, String body) { this.title = title; this.body = body; }
    }
}
