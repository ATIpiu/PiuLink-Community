package com.limelight.piulink;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.SystemClock;
import android.util.AttributeSet;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import com.limelight.R;
import com.limelight.utils.TouchDialog;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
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
    private static final String DISMISSED = "dismissed_items";
    private static final OkHttpClient HTTP = new OkHttpClient.Builder()
            .followRedirects(false).followSslRedirects(false).callTimeout(5, TimeUnit.SECONDS).build();
    private static final Request FEED = new Request.Builder()
            .url("https://atipiu.github.io/PiuLink-Community/announcements.json")
            .header("Cache-Control", "no-cache").build();
    private final SharedPreferences preferences;
    private long lastAttempt = -60_000;

    public Announcements(Context context, AttributeSet attrs) {
        super(context, attrs);
        preferences = context.getSharedPreferences("official_announcements", Context.MODE_PRIVATE);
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
        Set<String> dismissed = preferences.getStringSet(DISMISSED, Collections.emptySet());
        List<Item> visible = new ArrayList<>(items.size());
        for (Item item : items) {
            if (!dismissed.contains(item.key)) visible.add(item);
        }

        LinearLayout rows = findViewById(R.id.announcementItems);
        rows.removeAllViews();
        if (visible.isEmpty()) {
            setVisibility(View.GONE);
            return;
        }
        findViewById(R.id.announcementDismiss).setOnClickListener(view -> {
            Set<String> updated = new HashSet<>(preferences.getStringSet(DISMISSED, Collections.emptySet()));
            for (Item item : visible) updated.add(item.key);
            preferences.edit().putStringSet(DISMISSED, updated).apply();
            setVisibility(View.GONE);
        });

        LayoutInflater inflater = LayoutInflater.from(getContext());
        for (Item item : visible) {
            View row = inflater.inflate(R.layout.view_announcement_item, rows, false);
            row.<TextView>findViewById(R.id.announcementTitle).setText(item.title);
            row.<TextView>findViewById(R.id.announcementPreview).setText(item.body);
            row.setOnClickListener(view -> new TouchDialog(getContext()).setTitle(item.title).setMessage(item.body)
                    .setPositiveButton(android.R.string.ok, null).show());
            rows.addView(row);
        }
        setVisibility(View.VISIBLE);
    }

    private static final class Item {
        final String title;
        final String body;
        final String key;

        Item(String title, String body) {
            this.title = title;
            this.body = body;
            try {
                // The feed has no item IDs. An edited announcement should be visible again.
                String content = title.length() + ":" + title + body;
                byte[] digest = MessageDigest.getInstance("SHA-256").digest(content.getBytes(StandardCharsets.UTF_8));
                key = Base64.getEncoder().encodeToString(digest);
            } catch (NoSuchAlgorithmException unavailable) {
                throw new AssertionError(unavailable);
            }
        }
    }
}
