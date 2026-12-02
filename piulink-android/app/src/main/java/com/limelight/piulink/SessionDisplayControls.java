package com.limelight.piulink;

import com.limelight.utils.TouchDialog;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.view.Gravity;
import android.view.Window;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.nvstream.jni.AndroidSessionDisplayPolicy;
import com.limelight.nvstream.jni.MoonBridge;
import org.json.JSONArray;
import org.json.JSONObject;

import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Owns one stream's display panel. Commands update the UI only after Windows acknowledges them. */
public final class SessionDisplayControls {
    private static final long REFRESH_INTERVAL_MS = 5000;
    private final Activity activity;
    private final String host, session;
    private final LinearLayout panel, content;
    private final ScrollView scroll;
    private final TextView status;
    private final LinearLayout targets, displayPage;
    private final CaptureOptions captureOptions;
    private final MonitorSelection.StreamMode streamMode;
    private final AlertDialog dialog;
    private final Button refreshButton;
    private AlertDialog picker;
    private boolean closed;
    private final ExecutorService requests = Executors.newSingleThreadExecutor(r ->
            new Thread(r, "PiuLink session displays"));
    private final Runnable poll = this::pollWhileVisible;
    private final Runnable resume = this::resumePolling;
    private boolean requesting;
    private int requestNumber;
    private String renderedState;
    private int inventoryGeneration;
    private DisplayInventoryClient.Inventory inventory;
    private JSONArray liveOutputs;
    private final java.util.Set<String> shownKeys = new java.util.HashSet<>();

    interface CaptureOptions {
        void render(SessionDisplayControls panel, DisplayInventoryClient.Inventory inventory);
    }

    static SessionDisplayControls open(Activity activity, String host, String session,
            DisplayInventoryClient.Inventory initial, MonitorSelection.StreamMode streamMode,
            CaptureOptions captureOptions, LinearLayout parent) {
        SessionDisplayControls controls = new SessionDisplayControls(activity, host, session, streamMode, captureOptions, parent);
        if (controls.dialog != null) controls.dialog.show();
        if (initial != null) controls.renderTargets(initial);
        controls.request("list", null, -1, activity.getString(R.string.monitor_loading));
        if (initial == null) controls.loadTargets();
        return controls;
    }

    private SessionDisplayControls(Activity activity, String host, String session,
            MonitorSelection.StreamMode streamMode, CaptureOptions captureOptions, LinearLayout parent) {
        this.activity = activity;
        this.host = host;
        this.session = session;
        this.captureOptions = captureOptions;
        this.streamMode = streamMode;
        panel = new LinearLayout(activity) {
            @Override protected void onVisibilityChanged(View changedView, int visibility) {
                super.onVisibilityChanged(changedView, visibility);
                if (parent != null) updateInlineVisibility(visibility == View.VISIBLE);
            }

            @Override protected void onAttachedToWindow() {
                super.onAttachedToWindow();
                if (parent != null) updateInlineVisibility(true);
            }

            @Override protected void onDetachedFromWindow() {
                super.onDetachedFromWindow();
                if (parent != null) dispose();
            }
        };
        panel.setOrientation(LinearLayout.VERTICAL);
        if (parent == null) panel.setPadding(dp(20), dp(6), dp(20), dp(6));
        status = new TextView(activity);
        status.setTextColor(activity.getColor(R.color.home_muted));
        status.setTextSize(14);
        status.setPadding(0, dp(6), 0, dp(8));
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        status.setVisibility(View.GONE);
        panel.addView(status);
        displayPage = new LinearLayout(activity);
        displayPage.setOrientation(LinearLayout.VERTICAL);
        targets = new LinearLayout(activity);
        targets.setOrientation(LinearLayout.VERTICAL);
        content = new LinearLayout(activity);
        content.setOrientation(LinearLayout.VERTICAL);
        panel.addView(content);
        panel.addView(displayPage);
        if (parent != null) {
            scroll = null;
            dialog = null;
            heading(displayPage, activity.getString(R.string.session_displays));
            displayPage.addView(targets);
            refreshButton = choice(activity.getString(R.string.monitor_refresh), false);
            refreshButton.setOnClickListener(v -> refresh());
            displayPage.addView(refreshButton, new LinearLayout.LayoutParams(-1, -2));
            parent.addView(panel, new LinearLayout.LayoutParams(-1, -2));
            return;
        }
        displayPage.addView(targets);
        displayPage.setVisibility(View.GONE);
        scroll = new ScrollView(activity);
        scroll.addView(panel);
        TextView title = new TextView(activity);
        title.setText(R.string.monitor_select_title);
        title.setTextSize(22);
        title.setTextColor(activity.getColor(R.color.home_ink));
        title.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        title.setPadding(dp(20), dp(18), dp(20), dp(8));
        if (android.os.Build.VERSION.SDK_INT >= 28) title.setAccessibilityHeading(true);
        LinearLayout header = new LinearLayout(activity);
        header.setOrientation(LinearLayout.VERTICAL);
        header.addView(title);
        LinearLayout tabs = new LinearLayout(activity);
        tabs.setPadding(dp(16), 0, dp(16), dp(8));
        header.addView(tabs);
        Button picture = choice(activity.getString(R.string.session_picture), true);
        Button displays = choice(activity.getString(R.string.session_displays), false);
        tabs.addView(picture, equalCell());
        tabs.addView(displays, equalCell());
        View.OnClickListener switchPage = tab -> {
            boolean showPicture = tab == picture;
            setChosen(picture, showPicture);
            setChosen(displays, !showPicture);
            content.setVisibility(showPicture ? View.VISIBLE : View.GONE);
            displayPage.setVisibility(showPicture ? View.GONE : View.VISIBLE);
            scroll.scrollTo(0, 0);
        };
        picture.setOnClickListener(switchPage);
        displays.setOnClickListener(switchPage);
        dialog = new TouchDialog(activity)
                .setTitle(R.string.monitor_select_title).setCustomTitle(header).setView(scroll)
                .setNeutralButton(R.string.monitor_refresh, null).setNegativeButton(R.string.screen_close_panel, null).create();
        refreshButton = null;
        dialog.setOnShowListener(d -> {
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(v -> refresh());
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setAllCaps(false);
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setTextColor(activity.getColorStateList(R.color.display_action_text));
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE).setAllCaps(false);
            dialog.getButton(AlertDialog.BUTTON_NEGATIVE).setTextColor(activity.getColor(R.color.home_ink));
            TouchDialog.positionOnStreamLeft(dialog, activity);
            Window window = dialog.getWindow();
            if (window != null) window.setBackgroundDrawableResource(R.drawable.bg_display_window);
        });
        dialog.setOnDismissListener(d -> close());
    }

    void close() {
        dispose();
        if (dialog == null && panel.getParent() instanceof ViewGroup)
            ((ViewGroup) panel.getParent()).removeView(panel);
    }

    private void dispose() {
        if (closed) return;
        closed = true;
        panel.removeCallbacks(poll);
        panel.removeCallbacks(resume);
        if (dialog == null && picker != null) picker.dismiss();
        requests.shutdown();
    }

    private void updateInlineVisibility(boolean shown) {
        // An ancestor tab can change visibility without detaching this panel.
        if (panel == null || closed) return;
        panel.removeCallbacks(poll);
        panel.removeCallbacks(resume);
        if (shown) {
            panel.post(resume);
        } else if (picker != null) {
            picker.dismiss();
        }
    }

    private void resumePolling() {
        if (!visible() || requesting) return;
        if (renderedState == null) refresh();
        else request("list", null, -1, null);
    }

    private void runTarget(Runnable select) {
        if (!visible() || requesting || (picker != null && picker.isShowing())) return;
        if (dialog != null) dialog.dismiss();
        select.run();
    }

    void trackConfirmation(AlertDialog confirmation) {
        if (dialog == null) picker = confirmation;
    }

    private int dp(int value) { return Math.round(value * activity.getResources().getDisplayMetrics().density); }

    void styleAction(Button button, int icon) {
        int ink = activity.getColor(R.color.home_ink);
        int muted = activity.getColor(R.color.home_muted);
        ColorStateList colors = new ColorStateList(new int[][] {{-android.R.attr.state_enabled}, {}}, new int[] {muted, ink});
        button.setAllCaps(false);
        button.setStateListAnimator(null);
        button.setMinHeight(dp(48));
        button.setTextSize(15);
        button.setTextColor(colors);
        button.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        button.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        button.setPaddingRelative(dp(14), dp(6), dp(14), dp(6));
        button.setBackgroundResource(R.drawable.bg_home_add);
        Drawable glyph = activity.getDrawable(icon).mutate();
        glyph.setTintList(colors);
        button.setCompoundDrawablesRelativeWithIntrinsicBounds(glyph, null, null, null);
        button.setCompoundDrawablePadding(dp(10));
    }

    void refresh() {
        if (!visible() || requesting) return;
        request("list", null, -1, activity.getString(R.string.monitor_loading));
        loadTargets();
    }

    private void loadTargets() {
        if (host == null || !visible()) return;
        int generation = ++inventoryGeneration;
        requests.execute(() -> {
            DisplayInventoryClient.Inventory inventory = null;
            try { inventory = DisplayInventoryClient.fetch(activity, host); }
            catch (Exception ignored) { }
            final DisplayInventoryClient.Inventory result = inventory;
            activity.runOnUiThread(() -> {
                if (isOpen() && generation == inventoryGeneration) renderTargets(result);
            });
        });
    }

    private void renderTargets(DisplayInventoryClient.Inventory inventory) {
        this.inventory = inventory;
        shownKeys.clear();
        targets.removeAllViews();
        if (inventory != null && !inventory.displays.isEmpty()) {
            captureOptions.render(this, inventory);
            if (liveOutputs != null) {
                for (int i = 0; i < liveOutputs.length(); i++) {
                    JSONObject output = liveOutputs.optJSONObject(i);
                    if (output != null && !output.optBoolean("virtual") && !shownKeys.contains(output.optString("key")))
                        addScreenRow(output.optString("name"), activity.getString(R.string.monitor_physical),
                                output, output.optBoolean("capture"), R.string.screen_switch, null, !inventory.exclusive);
                }
            }
        } else {
            TextView failure = new TextView(activity);
            failure.setText(R.string.screen_targets_retry);
            targets.addView(failure);
        }
    }

    void addSuperScreen(boolean active, boolean available, Runnable select) {
        String title = activity.getString(R.string.stream_super_screen);
        String detail = activity.getString(available ? R.string.stream_super_screen_explained : R.string.super_screen_missing);
        addScreenRow(title, detail, null, active,
                active ? R.string.stream_disable_super_screen : R.string.stream_enable_super_screen, select, false);
    }

    void addSingleDisplayOption(boolean checked, Runnable select) {
        CheckBox only = new CheckBox(activity);
        only.setText(R.string.stream_only_display);
        only.setChecked(checked);
        only.setTextColor(activity.getColor(R.color.home_ink));
        only.setMinHeight(dp(48));
        only.setPaddingRelative(dp(12), 0, dp(12), 0);
        only.setOnClickListener(v -> {
            only.setChecked(checked);
            runTarget(select);
        });
        targets.addView(only, new LinearLayout.LayoutParams(-1, -2));
    }

    void addTarget(DisplayInventoryClient.Display display, boolean current, Runnable select, boolean manageOutputs) {
        JSONObject match = null;
        // Legacy hosts expose separate control and capture IDs. Only join uniquely identified outputs.
        if (liveOutputs != null && inventory.displays.stream().filter(d -> d.name.equals(display.name)
                && d.virtual == display.virtual).count() == 1) {
            for (int i = 0; i < liveOutputs.length(); i++) {
                JSONObject candidate = liveOutputs.optJSONObject(i);
                if (candidate == null || !display.name.equals(candidate.optString("name")) ||
                        candidate.optBoolean("virtual") != display.virtual) continue;
                if (match != null) { match = null; break; }
                match = candidate;
            }
        }
        if (match != null) shownKeys.add(match.optString("key"));
        boolean captured = match != null ? match.optBoolean("capture") : current;
        String detail = activity.getString(R.string.monitor_physical);
        if (display.isActive()) detail += "  ·  " + display.width + " × " + display.height;
        addScreenRow(display.name, detail, match, captured, R.string.screen_switch, captured ? null : select, manageOutputs);
    }

    private void addScreenRow(String name, String detail, JSONObject output, boolean current,
            int actionLabel, Runnable select, boolean manageOutputs) {
        LinearLayout row = new LinearLayout(activity);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPaddingRelative(dp(12), dp(3), dp(12), dp(3));
        row.setBackgroundResource(R.drawable.bg_display_capture);
        LinearLayout.LayoutParams space = new LinearLayout.LayoutParams(-1, -2);
        space.bottomMargin = dp(6);
        targets.addView(row, space);
        LinearLayout text = new LinearLayout(activity);
        text.setOrientation(LinearLayout.VERTICAL);
        text.setGravity(Gravity.CENTER_VERTICAL);
        text.setMinimumHeight(dp(54));
        TextView nameView = new TextView(activity);
        nameView.setText(name);
        nameView.setTextSize(16);
        nameView.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        nameView.setTextColor(activity.getColor(R.color.home_ink));
        TextView caption = new TextView(activity);
        caption.setText(current ? activity.getString(R.string.screen_current_caption, detail) : detail);
        caption.setTextSize(13);
        caption.setTextColor(activity.getColor(current ? R.color.piulink_success : R.color.home_muted));
        text.addView(nameView);
        text.addView(caption);
        row.addView(text, new LinearLayout.LayoutParams(0, -2, 1));
        if (select != null) {
            Button choose = new Button(activity);
            choose.setText(actionLabel);
            choose.setContentDescription(actionLabel == R.string.screen_switch ?
                    activity.getString(R.string.screen_switch_to, name) : activity.getString(actionLabel));
            styleAction(choose, R.drawable.ic_computer);
            choose.setCompoundDrawables(null, null, null, null);
            choose.setGravity(Gravity.CENTER);
            choose.setMinWidth(dp(58));
            View.OnClickListener switchHere = v -> runTarget(select);
            text.setOnClickListener(switchHere);
            choose.setOnClickListener(switchHere);
            row.addView(choose);
        }
        if (!manageOutputs || output == null || output.optBoolean("capture")) return;
        String key = output.optString("key");
        boolean active = output.optBoolean("active");
        Switch toggle = new Switch(activity);
        toggle.setContentDescription(activity.getString(R.string.screen_output_name, name,
                activity.getString(active ? R.string.screen_on : R.string.screen_off)));
        toggle.setMinHeight(dp(48));
        toggle.setPaddingRelative(dp(12), 0, 0, 0);
        toggle.setThumbTintList(activity.getColorStateList(R.color.display_switch_thumb));
        toggle.setTrackTintList(activity.getColorStateList(R.color.display_switch_track));
        toggle.setChecked(active);
        toggle.setEnabled(!key.isEmpty() && canManageOutputs());
        toggle.setOnCheckedChangeListener((button, wanted) -> {
            if (wanted == active) return;
            button.setChecked(active);
            if (requesting) return;
            request(wanted ? "enable" : "disable", key, -1,
                    activity.getString(wanted ? R.string.screen_enabling : R.string.screen_disabling, name));
        });
        row.addView(toggle);
    }

    private boolean canManageOutputs() {
        if (liveOutputs != null) for (int i = 0; i < liveOutputs.length(); i++) {
            JSONObject output = liveOutputs.optJSONObject(i);
            if (output != null && output.optBoolean("capture") && output.optBoolean("active")) return true;
        }
        return false;
    }

    private void schedulePoll() {
        panel.removeCallbacks(poll);
        if (visible()) panel.postDelayed(poll, REFRESH_INTERVAL_MS);
    }

    private void pollWhileVisible() {
        if (!visible() || requesting) return;
        if (panel.hasWindowFocus() && panel.getWindowVisibility() == View.VISIBLE) {
            request("list", null, -1, null);
        } else {
            schedulePoll();
        }
    }

    private void disablePictureActions(ViewGroup group) {
        for (int i = 0; i < group.getChildCount(); i++) {
            View child = group.getChildAt(i);
            if (child instanceof Button) child.setEnabled(false);
            else if (child instanceof ViewGroup) disablePictureActions((ViewGroup) child);
        }
    }

    private void request(String action, String key, int count, String waiting) {
        request(action, key, count, waiting, null);
    }

    private void request(String action, String key, int count, String waiting, DisplayInventoryClient.Mode mode) {
        boolean resizing = "resize-display-stream".equals(action) || "resize-stream".equals(action);
        String revision = resizing
                ? com.limelight.preferences.PreferenceConfiguration.displaySettingsRevision(activity) : null;
        if (requesting || !visible()) return;
        panel.removeCallbacks(poll);
        boolean automatic = waiting == null;
        int number = ++requestNumber;
        if (!automatic) {
            requesting = true;
            status.setText(waiting);
            status.setVisibility(View.VISIBLE);
            disablePictureActions(content);
            setNavigationEnabled(false);
        }
        if (DisplayInventoryClient.lastInventoryWasLegacy(host) || (inventory != null && !inventory.supportsSessionDisplays)) {
            showError("unsupported", automatic);
            return;
        }
        if (session == null || host == null) {
            showError("session_required", automatic);
            return;
        }
        // An explicit tap queues behind an ongoing read. That older reply must not undo the pending action.
        requests.execute(() -> {
            try {
                JSONObject result = DisplayInventoryClient.sessionDisplays(activity, host, session, action, key, count, automatic, mode);
                if ("stream-mode".equals(action)) {
                    JSONObject video = result.optJSONObject("encodedVideo");
                    if (video == null || video.optInt("fps") != mode.fps || video.optInt("width") != mode.width ||
                            video.optInt("height") != mode.height) throw new DisplayInventoryClient.SessionError("display_mode_unavailable");
                    activity.runOnUiThread(() -> {
                        if (!activity.isFinishing() && !activity.isDestroyed()) streamMode.applied(mode.fps);
                    });
                } else if (resizing) {
                    boolean virtual = result.optJSONObject("virtualDesktop") != null;
                    DisplayInventoryClient.Mode desktop = DisplayInventoryClient.confirmedDesktopMode(result, key, mode,
                            "resize-display-stream".equals(action) ? "captureDesktop" : "virtualDesktop");
                    activity.runOnUiThread(() -> {
                        if (!activity.isFinishing() && !activity.isDestroyed())
                            streamMode.resolutionApplied(desktop, virtual, revision);
                    });
                }
                activity.runOnUiThread(() -> { if (isOpen() && number == requestNumber) render(result); });
            } catch (Exception error) {
                String reason = error instanceof DisplayInventoryClient.SessionError
                        ? ((DisplayInventoryClient.SessionError) error).reason : "";
                activity.runOnUiThread(() -> {
                    if (isOpen() && number == requestNumber) {
                        if (automatic && error instanceof java.io.IOException &&
                                !(error instanceof DisplayInventoryClient.SessionError) && content.getChildCount() > 0) {
                            // A failed poll cannot invalidate the last confirmed picture mode.
                            // Keep it readable and renew it before accepting another change.
                            renderedState = null;
                            disablePictureActions(content);
                            status.setText(R.string.screen_refresh_retry);
                            status.setVisibility(View.VISIBLE);
                            schedulePoll();
                        } else {
                            showError(reason, automatic);
                            if (resizing && error instanceof java.io.IOException &&
                                    !(error instanceof DisplayInventoryClient.SessionError)) schedulePoll();
                        }
                    }
                });
            }
        });
    }

    private boolean isOpen() {
        return !closed && !activity.isFinishing() && !activity.isDestroyed();
    }

    private boolean visible() {
        return isOpen() && panel.isShown() && (dialog == null || dialog.isShowing());
    }

    void render(JSONObject state) {
        JSONArray outputs = state.optJSONArray("outputs");
        if (outputs == null) { showError("", false); return; }
        schedulePoll();
        String current = state.toString();
        if (!requesting && current.equals(renderedState)) return;
        boolean topologyChanged = renderedState != null && !renderedState.equals(current);
        renderedState = current;
        if (topologyChanged) {
            DisplayInventoryClient.invalidate(host);
            loadTargets();
        }
        int scrollY = scroll == null ? 0 : scroll.getScrollY();
        requesting = false;
        setNavigationEnabled(true);
        status.setVisibility(View.GONE);
        content.removeAllViews();
        liveOutputs = outputs;
        boolean captured = canManageOutputs();
        if (inventory != null) renderTargets(inventory);
        if (!captured) label(activity.getString(R.string.screen_capture_unknown));
        if (captured) {
            for (int i = 0; i < outputs.length(); i++) {
                JSONObject output = outputs.optJSONObject(i);
                if (output != null && output.optBoolean("capture") && output.optBoolean("active")) {
                    String key = output.optString("key");
                    JSONObject video = state.optJSONObject("encodedVideo");
                    JSONObject desktop = state.optJSONObject("captureDesktop");
                    boolean anyDisplay = desktop != null;
                    if (!anyDisplay && output.optBoolean("virtual")) desktop = state.optJSONObject("virtualDesktop");
                    if (desktop == null) {
                        label(activity.getString(R.string.screen_desktop_resize_unavailable));
                    } else {
                        addResolutionPicker(key, desktop, video, anyDisplay ? "resize-display-stream" : "resize-stream");
                    }
                    addFrameRates(key, video);
                    break;
                }
            }
        }
        if (captured && content.getChildCount() == 0) label(activity.getString(R.string.screen_video_resize_update));
        if (scrollY > 0) scroll.post(() -> scroll.scrollTo(0, scrollY));
    }

    private void addResolutionPicker(String key, JSONObject desktop, JSONObject video, String action) {
        JSONObject current = desktop.optJSONObject("current");
        JSONArray modes = desktop.optJSONArray("modes");
        if (current == null || modes == null || video == null || video.optInt("fps") <= 0 ||
                key.length() != 64 || !key.equals(desktop.optString("key"))) return;

        int displayHz = current.optInt("fps"), videoFps = video.optInt("fps");
        int currentWidth = current.optInt("width"), currentHeight = current.optInt("height");
        if (modes.length() == 0) {
            label(activity.getString(R.string.screen_video_resize_decoder));
            return;
        }
        int[] candidates = new int[4 * modes.length()];
        for (int i = 0; i < modes.length(); i++) {
            JSONObject item = modes.optJSONObject(i);
            if (item == null) continue;
            int width = item.optInt("width"), height = item.optInt("height"), hz = item.optInt("fps");
            int offset = 4 * i;
            candidates[offset] = width;
            candidates[offset + 1] = height;
            candidates[offset + 2] = hz;
            if (width > 0 && height > 0 && hz == displayHz && streamMode.supports(width, height, videoFps)) {
                candidates[offset + 3] = 1;
            }
        }
        int[] choices = AndroidSessionDisplayPolicy.resolutions(currentWidth, currentHeight, displayHz,
                video.optInt("width"), video.optInt("height"), candidates);
        if (choices.length == 1) {
            label(activity.getString(R.string.screen_video_resize_decoder));
            return;
        }
        int checked = choices[0];
        String[] labels = new String[(choices.length - 1) / 2];
        for (int i = 0; i < labels.length; i++) {
            int offset = 2 * i + 1;
            labels[i] = choices[offset] + " × " + choices[offset + 1];
        }
        Button resolution = new Button(activity);
        styleAction(resolution, R.drawable.ic_computer);
        resolution.setText(checked < 0 ? activity.getString(R.string.stream_session_resolution)
                : activity.getString(R.string.stream_session_resolution_value, currentWidth, currentHeight));
        resolution.setOnClickListener(v -> {
            if (!visible() || requesting || (picker != null && picker.isShowing())) return;
            picker = new TouchDialog(activity)
                    .setTitle(R.string.stream_session_resolution)
                    .setSingleChoiceItems(labels, checked, (picker, which) -> {
                        picker.dismiss();
                        if (which != checked) {
                            int offset = 2 * which + 1;
                            request(action, key, -1, activity.getString(R.string.stream_session_resolution_changing),
                                    new DisplayInventoryClient.Mode(choices[offset], choices[offset + 1], displayHz));
                        }
                    }).setNegativeButton(android.R.string.cancel, null).show();
            TouchDialog.positionOnStreamLeft(picker, activity);
        });
        content.addView(resolution);
        label(activity.getString(R.string.stream_session_resolution_explained));
    }

    private void addFrameRates(String key, JSONObject video) {
        if (video == null || key.length() != 64) return;
        int w = video.optInt("width"), h = video.optInt("height"), rate = video.optInt("fps");
        if (w <= 0 || h <= 0 || rate <= 0) return;
        int[] modes = MoonBridge.rustStreamModeChoices(w, h, rate, true);
        if (modes.length == 0) return;
        String title = activity.getString(R.string.session_fps);
        heading(content, title);
        label(activity.getString(R.string.stream_device_frame_rate_explained));
        int columns = 3;
        int shown = 0;
        LinearLayout row = null;
        for (int i = 0; i < modes.length; i += 3) {
            int fps = modes[i + 2];
            if (fps != rate && !streamMode.supports(w, h, fps)) continue;
            if (shown % columns == 0) {
                row = new LinearLayout(activity);
                content.addView(row);
            }
            String value = fps + " FPS";
            Button button = choice(value, fps == rate);
            button.setContentDescription(title + " · " + value);
            button.setOnClickListener(v -> {
                if (fps != rate && !requesting) request("stream-mode", key, -1,
                        activity.getString(R.string.stream_device_frame_rate_changing),
                        new DisplayInventoryClient.Mode(w, h, fps));
            });
            row.addView(button, equalCell());
            shown++;
        }
        for (int i = shown; i % columns != 0; i++) row.addView(new View(activity), equalCell());
    }

    private LinearLayout.LayoutParams equalCell() {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(0, -2, 1);
        params.setMargins(dp(2), dp(2), dp(2), dp(2));
        return params;
    }

    private Button choice(String text, boolean selected) {
        Button button = new Button(activity);
        button.setAllCaps(false);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setMinHeight(dp(48));
        button.setTextSize(14);
        button.setText(text);
        button.setGravity(Gravity.CENTER);
        button.setStateListAnimator(null);
        button.setPadding(dp(4), dp(4), dp(4), dp(4));
        setChosen(button, selected);
        return button;
    }

    private void setChosen(Button button, boolean selected) {
        button.setSelected(selected);
        button.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        button.setTextColor(activity.getColor(selected ? R.color.piulink_on_accent : R.color.home_ink));
        button.setBackgroundResource(selected ? R.drawable.bg_home_desktop : R.drawable.bg_home_add);
    }

    private void showError(String reason, boolean automatic) {
        requesting = false;
        renderedState = null;
        content.removeAllViews();
        liveOutputs = null;
        if (inventory != null) renderTargets(inventory);
        int message;
        switch (reason) {
            case "display_mode_unavailable": message = R.string.screen_resize_unavailable; break;
            case "unsupported": message = R.string.screen_live_unavailable; break;
            case "session_required": message = R.string.screen_session_required; break;
            case "output_protected": message = R.string.screen_capture_unknown; break;
            case "creation_unconfirmed": message = R.string.screen_create_unconfirmed; break;
            case "outputs_changed": message = R.string.screen_changed; break;
            case "output_restore_pending": message = R.string.screen_restore_pending; break;
            default: message = automatic ? R.string.screen_refresh_retry : R.string.screen_failed;
        }
        if (!activity.getString(message).contentEquals(status.getText())) status.setText(message);
        status.setVisibility(View.VISIBLE);
        setNavigationEnabled(true);
        if (!automatic && scroll != null) scroll.smoothScrollTo(0, 0);
        else if (!automatic && visible()) status.post(() -> {
            if (visible() && status.isShown()) status.requestRectangleOnScreen(
                    new android.graphics.Rect(0, 0, status.getWidth(), status.getHeight()), false);
        });
        if (automatic && !"unsupported".equals(reason) && !"session_required".equals(reason)) schedulePoll();
    }

    private void setNavigationEnabled(boolean enabled) {
        for (int i = 0; i < targets.getChildCount(); i++) targets.getChildAt(i).setEnabled(enabled);
        if (refreshButton != null) refreshButton.setEnabled(enabled);
        else dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setEnabled(enabled);
    }

    private void heading(LinearLayout parent, String text) {
        TextView heading = label(parent, text);
        heading.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        heading.setTextColor(activity.getColor(R.color.home_ink));
        if (android.os.Build.VERSION.SDK_INT >= 28) heading.setAccessibilityHeading(true);
    }

    private TextView label(String text) {
        return label(content, text);
    }

    private TextView label(LinearLayout parent, String text) {
        TextView label = new TextView(activity);
        label.setText(text);
        label.setTextColor(activity.getColor(R.color.home_muted));
        label.setTextSize(13);
        label.setPadding(dp(4), dp(6), dp(4), dp(10));
        parent.addView(label);
        return label;
    }
}
