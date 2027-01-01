package com.limelight.piulink;

import androidx.core.content.ContextCompat;

import com.limelight.utils.TouchDialog;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.jni.AndroidSessionDisplayPolicy;
import com.limelight.nvstream.jni.MoonBridge;
import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.function.IntConsumer;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Owns one stream's display panel. Commands update the UI only after Windows acknowledges them. */
public final class SessionDisplayControls {
    private static final long REFRESH_INTERVAL_MS = 5000;
    private final Activity activity;
    private final String host, profileKey, session;
    private final LinearLayout panel, content;
    private final TextView status;
    private final LinearLayout targets, displayPage, modeSegmentHost, secondarySection, secondaryCard;
    private final CaptureOptions captureOptions;
    private final MonitorSelection.StreamMode streamMode;
    private final Button refreshButton;
    private Runnable desktopCoverAction;
    private Boolean singleDisplayChecked;
    private Runnable singleDisplaySelect;
    private boolean modePhysicalActive;
    private Runnable modePhysicalSelect;
    private boolean modeSuperActive;
    private boolean modeSuperAvailable;
    private Runnable modeSuperSelect;
    private boolean modeVirtualActive;
    private boolean modeVirtualAvailable;
    private Runnable modeVirtualSelect;
    private AlertDialog picker;
    private String pickerDisplayKey;
    private int pickerStateGeneration;
    private int stateGeneration;
    private String activeDisplayKey;
    private boolean closed;
    private final ExecutorService requests = Executors.newSingleThreadExecutor(r ->
            new Thread(r, "PiuLink session displays"));
    private final Runnable poll = this::pollWhileVisible;
    private final Runnable resume = this::resumePolling;
    private final Runnable retryInventory = this::retryTargetsIfNeeded;
    private static final int MAX_INVENTORY_AUTO_RETRIES = 3;
    private static final String TAG_LOCAL_ACTION = "piulink_local_action";
    private boolean requesting;
    private int requestNumber;
    private String renderedState;
    private int inventoryGeneration;
    private boolean inventoryLoading;
    private boolean inventoryLoadFailed;
    private boolean inventoryRetryPending;
    private int inventoryRetryCount;
    private DisplayInventoryClient.Inventory inventory;
    private JSONArray liveOutputs;
    private JSONObject virtualExtension;
    private Boolean hostSuperScreenActive;
    private final java.util.Set<String> shownKeys = new java.util.HashSet<>();
    private final List<MonitorEntry> monitorEntries = new ArrayList<>();
    private boolean monitorsExpanded;
    private LinearLayout monitorExpandList;
    private TextView monitorChevronView;

    private static final class MonitorEntry {
        final String name;
        final String resolution;
        final String detail;
        final JSONObject output;
        final boolean current;
        final int actionLabel;
        final Runnable select;
        final boolean manageOutputs;

        MonitorEntry(String name, String resolution, String detail, JSONObject output, boolean current,
                     int actionLabel, Runnable select, boolean manageOutputs) {
            this.name = name;
            this.resolution = resolution;
            this.detail = detail;
            this.output = output;
            this.current = current;
            this.actionLabel = actionLabel;
            this.select = select;
            this.manageOutputs = manageOutputs;
        }
    }

    interface CaptureOptions {
        void render(SessionDisplayControls panel, DisplayInventoryClient.Inventory inventory);
    }

    static SessionDisplayControls open(Activity activity, String host, String session,
            MonitorSelection.StreamMode streamMode, CaptureOptions captureOptions, LinearLayout parent) {
        return open(activity, null, host, session, streamMode, captureOptions, parent);
    }

    static SessionDisplayControls open(Activity activity, String profileKey, String host, String session,
            MonitorSelection.StreamMode streamMode, CaptureOptions captureOptions, LinearLayout parent) {
        SessionDisplayControls controls = new SessionDisplayControls(activity, profileKey, host, session, streamMode, captureOptions, parent);
        controls.refresh();
        return controls;
    }

    private SessionDisplayControls(Activity activity, String profileKey, String host, String session,
            MonitorSelection.StreamMode streamMode, CaptureOptions captureOptions, LinearLayout parent) {
        this.activity = activity;
        this.profileKey = profileKey;
        this.host = host;
        this.session = session;
        this.captureOptions = captureOptions;
        this.streamMode = streamMode;
        panel = new LinearLayout(activity) {
            @Override protected void onVisibilityChanged(View changedView, int visibility) {
                super.onVisibilityChanged(changedView, visibility);
                updateInlineVisibility(visibility == View.VISIBLE);
            }

            @Override protected void onAttachedToWindow() {
                super.onAttachedToWindow();
                updateInlineVisibility(true);
            }

            @Override protected void onDetachedFromWindow() {
                super.onDetachedFromWindow();
                dispose();
            }
        };
        panel.setOrientation(LinearLayout.VERTICAL);
        status = new TextView(activity);
        status.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
        status.setTextSize(14);
        status.setPadding(0, dp(6), 0, dp(8));
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        status.setVisibility(View.GONE);
        panel.addView(status);
        displayPage = new LinearLayout(activity);
        displayPage.setOrientation(LinearLayout.VERTICAL);
        modeSegmentHost = new LinearLayout(activity);
        modeSegmentHost.setOrientation(LinearLayout.VERTICAL);
        modeSegmentHost.setVisibility(View.GONE);
        targets = new LinearLayout(activity);
        targets.setOrientation(LinearLayout.VERTICAL);
        content = new LinearLayout(activity);
        content.setOrientation(LinearLayout.VERTICAL);
        panel.addView(displayPage);

        LinearLayout headerRow = new LinearLayout(activity);
        headerRow.setOrientation(LinearLayout.HORIZONTAL);
        headerRow.setGravity(Gravity.CENTER_VERTICAL);
        headerRow.setPaddingRelative(dp(4), dp(4), dp(2), dp(6));
        TextView sectionLabel = new TextView(activity);
        sectionLabel.setText(activity.getString(R.string.stream_display_mode_label));
        sectionLabel.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
        sectionLabel.setTextSize(12f);
        sectionLabel.setLetterSpacing(0.03f);
        sectionLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        if (android.os.Build.VERSION.SDK_INT >= 28) sectionLabel.setAccessibilityHeading(true);
        headerRow.addView(sectionLabel, new LinearLayout.LayoutParams(-2, -2));

        TextView modeHelp = StreamHelpPopover.createBadge(activity, StreamHelpPopover.DISPLAY_MODE);
        LinearLayout.LayoutParams modeHelpLp = new LinearLayout.LayoutParams(dp(19), dp(19));
        modeHelpLp.setMarginStart(dp(6));
        headerRow.addView(modeHelp, modeHelpLp);

        View headerSpacer = new View(activity);
        headerRow.addView(headerSpacer, new LinearLayout.LayoutParams(0, 1, 1f));

        refreshButton = new Button(activity);
        refreshButton.setText(activity.getString(R.string.monitor_refresh));
        refreshButton.setAllCaps(false);
        refreshButton.setTextSize(11.5f);
        refreshButton.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        refreshButton.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
        refreshButton.setMinHeight(dp(26));
        refreshButton.setMinimumHeight(dp(26));
        refreshButton.setMinWidth(0);
        refreshButton.setMinimumWidth(0);
        refreshButton.setPaddingRelative(dp(10), dp(2), dp(10), dp(2));
        refreshButton.setStateListAnimator(null);
        android.graphics.drawable.GradientDrawable refreshBg = new android.graphics.drawable.GradientDrawable();
        refreshBg.setColor(ContextCompat.getColor(activity, R.color.plan_b_stream_quick_tile));
        refreshBg.setCornerRadius(dp(999));
        refreshBg.setStroke(Math.max(1, dp(1)), ContextCompat.getColor(activity, R.color.plan_b_stream_quick_tile_rim));
        refreshButton.setBackground(refreshBg);
        com.limelight.utils.FluidMotion.installPressSpring(refreshButton);
        refreshButton.setOnClickListener(v -> refresh());
        headerRow.addView(refreshButton, new LinearLayout.LayoutParams(-2, -2));

        displayPage.addView(headerRow, new LinearLayout.LayoutParams(-1, -2));
        displayPage.addView(modeSegmentHost, new LinearLayout.LayoutParams(-1, -2));
        displayPage.addView(content, new LinearLayout.LayoutParams(-1, -2));
        displayPage.addView(targets, new LinearLayout.LayoutParams(-1, -2));

        secondarySection = new LinearLayout(activity);
        secondarySection.setOrientation(LinearLayout.VERTICAL);
        secondarySection.setVisibility(View.GONE);

        secondaryCard = new LinearLayout(activity);
        secondaryCard.setOrientation(LinearLayout.VERTICAL);
        secondaryCard.setBackgroundResource(R.drawable.bg_stream_bento_card);
        secondaryCard.setClipToOutline(true);
        secondarySection.addView(secondaryCard, new LinearLayout.LayoutParams(-1, -2));

        LinearLayout.LayoutParams secondaryLp = new LinearLayout.LayoutParams(-1, -2);
        secondaryLp.bottomMargin = dp(6);
        displayPage.addView(secondarySection, secondaryLp);
        parent.addView(panel, new LinearLayout.LayoutParams(-1, -2));
    }

    void close() {
        dispose();
        if (panel.getParent() instanceof ViewGroup) ((ViewGroup) panel.getParent()).removeView(panel);
    }

    private void dispose() {
        if (closed) return;
        closed = true;
        panel.removeCallbacks(poll);
        panel.removeCallbacks(resume);
        panel.removeCallbacks(retryInventory);
        if (picker != null) picker.dismiss();
        requests.shutdown();
    }

    private void updateInlineVisibility(boolean shown) {
        // An ancestor tab can change visibility without detaching this panel.
        if (panel == null || closed) return;
        panel.removeCallbacks(poll);
        panel.removeCallbacks(resume);
        panel.removeCallbacks(retryInventory);
        if (shown) {
            panel.post(resume);
        } else {
            // Preserve pending retry intent across tab/panel hide so resuming retries cleanly (B468-03).
            if (inventoryLoadFailed && inventoryRetryCount < MAX_INVENTORY_AUTO_RETRIES) {
                inventoryRetryPending = true;
            }
            if (picker != null) {
                picker.dismiss();
            }
        }
    }

    private void resumePolling() {
        if (!visible() || requesting) return;
        if (renderedState == null) refresh();
        else request("list", null, -1, null);
    }

    private void runTarget(Runnable select) {
        if (!visible() || requesting || inventoryLoadFailed || inventoryLoading || (picker != null && picker.isShowing())) return;
        select.run();
    }

    private void runLocalAction(Runnable action) {
        if (!visible() || requesting || (picker != null && picker.isShowing())) return;
        action.run();
    }

    void trackConfirmation(AlertDialog confirmation) {
        picker = confirmation;
    }

    void revealMonitors() {
        monitorsExpanded = true;
        if (monitorExpandList != null) {
            monitorExpandList.setVisibility(View.VISIBLE);
        }
        if (monitorChevronView != null) {
            monitorChevronView.setText("▴");
        }
        if (displayPage.isLaidOut() && !displayPage.isLayoutRequested()) {
            scrollToMonitors();
        } else {
            displayPage.addOnLayoutChangeListener(new View.OnLayoutChangeListener() {
                @Override public void onLayoutChange(View view, int left, int top, int right, int bottom,
                        int oldLeft, int oldTop, int oldRight, int oldBottom) {
                    view.removeOnLayoutChangeListener(this);
                    view.post(SessionDisplayControls.this::scrollToMonitors);
                }
            });
        }
    }

    private void scrollToMonitors() {
        if (!visible()) return;
        if (!displayPage.isInTouchMode()) {
            java.util.ArrayList<View> actions = targets.getFocusables(View.FOCUS_FORWARD);
            if (!actions.isEmpty()) actions.get(0).requestFocus();
            else if (refreshButton.isEnabled()) refreshButton.requestFocus();
        }
        // Include the heading and first available row in the parent sidebar's scroll target.
        View heading = displayPage.getChildAt(0);
        displayPage.requestRectangleOnScreen(new android.graphics.Rect(0, 0, displayPage.getWidth(),
                Math.min(displayPage.getHeight(), heading.getHeight() + dp(64))), false);
    }

    private int dp(int value) { return Math.round(value * activity.getResources().getDisplayMetrics().density); }

    void styleAction(Button button, int icon) {
        int ink = ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary);
        int muted = ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary);
        ColorStateList colors = new ColorStateList(new int[][] {{-android.R.attr.state_enabled}, {}}, new int[] {muted, ink});
        button.setAllCaps(false);
        button.setStateListAnimator(null);
        button.setMinHeight(dp(46));
        button.setTextSize(14.5f);
        button.setTextColor(colors);
        button.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        button.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        button.setPaddingRelative(dp(14), dp(6), dp(14), dp(6));
        button.setBackgroundResource(R.drawable.bg_stream_action);
        Drawable glyph = activity.getDrawable(icon).mutate();
        glyph.setTint(ContextCompat.getColor(activity, R.color.plan_b_stream_accent));
        button.setCompoundDrawablesRelativeWithIntrinsicBounds(glyph, null, null, null);
        button.setCompoundDrawablePadding(dp(10));
    }

    void refresh() {
        if (!visible() || requesting) return;
        // Keep inventoryLoadFailed intact until loadTargets() succeeds so stale cached targets
        // cannot be acted upon while inventory is still refreshing (B468-01).
        inventoryRetryPending = false;
        inventoryRetryCount = 0;
        panel.removeCallbacks(retryInventory);
        request("list", null, -1, activity.getString(R.string.monitor_loading));
        loadTargets(false);
    }

    private void retryTargetsIfNeeded() {
        if (!visible() || !inventoryLoadFailed) return;
        if (requesting) {
            inventoryRetryPending = true;
            return;
        }
        if (inventoryLoading || inventoryRetryCount >= MAX_INVENTORY_AUTO_RETRIES) return;
        inventoryRetryPending = false;
        loadTargets(true);
    }

    private void loadTargets() {
        loadTargets(false);
    }

    private void loadTargets(boolean isAutoRetry) {
        if (host == null || !visible()) return;
        panel.removeCallbacks(retryInventory);
        inventoryRetryPending = false;
        if (isAutoRetry) {
            inventoryRetryCount++;
        }
        inventoryLoading = true;
        int generation = ++inventoryGeneration;
        requests.execute(() -> {
            DisplayInventoryClient.Inventory inventory = null;
            String errorMessage = null;
            try { inventory = DisplayInventoryClient.fetch(activity, host); }
            catch (Exception e) {
                LimeLog.warning("SessionDisplayControls.loadTargets failed: "
                        + e.getClass().getSimpleName() + ": " + e.getMessage());
                errorMessage = e.getMessage() != null && !e.getMessage().trim().isEmpty()
                        ? e.getMessage()
                        : e.getClass().getSimpleName();
            }
            final DisplayInventoryClient.Inventory result = inventory;
            final String loadError = errorMessage;
            activity.runOnUiThread(() -> {
                if (isOpen() && generation == inventoryGeneration) {
                    inventoryLoading = false;
                    if (result != null) {
                        inventoryLoadFailed = false;
                        inventoryRetryPending = false;
                        inventoryRetryCount = 0;
                        renderTargets(result, false);
                    } else {
                        inventoryLoadFailed = true;
                        // Invalidate any open display picker when inventory refresh fails (B468-02).
                        stateGeneration++;
                        if (picker != null && picker.isShowing()) {
                            picker.dismiss();
                        }
                        if (loadError != null && !activity.isFinishing() && !activity.isDestroyed()) {
                            android.widget.Toast.makeText(activity,
                                    activity.getString(R.string.display_targets_load_failed, loadError),
                                    android.widget.Toast.LENGTH_SHORT).show();
                        }
                        renderTargets(this.inventory, true);
                        if (inventoryRetryCount < MAX_INVENTORY_AUTO_RETRIES) {
                            if (visible()) {
                                panel.postDelayed(retryInventory, REFRESH_INTERVAL_MS * (inventoryRetryCount + 1));
                            } else {
                                inventoryRetryPending = true;
                            }
                        }
                    }
                }
            });
        });
    }

    private void renderTargets(DisplayInventoryClient.Inventory inventory) {
        renderTargets(inventory, inventoryLoadFailed);
    }

    private void renderTargets(DisplayInventoryClient.Inventory inventory, boolean stale) {
        if (!stale || inventory != null) {
            this.inventory = inventory;
        }
        shownKeys.clear();
        monitorEntries.clear();
        monitorExpandList = null;
        monitorChevronView = null;
        targets.removeAllViews();
        singleDisplayChecked = null;
        singleDisplaySelect = null;
        modePhysicalActive = false;
        modePhysicalSelect = null;
        modeSuperActive = false;
        modeSuperAvailable = false;
        modeSuperSelect = null;
        modeVirtualActive = false;
        modeVirtualAvailable = false;
        modeVirtualSelect = null;
        if (this.inventory != null && !this.inventory.displays.isEmpty()) {
            captureOptions.render(this, this.inventory);
            if (liveOutputs != null) {
                for (int i = 0; i < liveOutputs.length(); i++) {
                    JSONObject output = liveOutputs.optJSONObject(i);
                    if (output != null && !output.optBoolean("virtual") && !shownKeys.contains(output.optString("key"))) {
                        if (output.optBoolean("capture")) modePhysicalActive = true;
                        monitorEntries.add(new MonitorEntry(
                                output.optString("name"),
                                "",
                                activity.getString(R.string.monitor_physical),
                                output,
                                output.optBoolean("capture"),
                                R.string.screen_switch,
                                null,
                                !this.inventory.exclusive));
                    }
                }
            }
            buildCollapsibleMonitorCard();
            if (stale) {
                disablePictureActions(targets);
                TextView staleNote = new TextView(activity);
                staleNote.setText(R.string.screen_targets_retry);
                staleNote.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
                staleNote.setTextSize(12.5f);
                staleNote.setPaddingRelative(dp(4), dp(4), dp(4), dp(6));
                targets.addView(staleNote);
            }
        } else {
            TextView failure = new TextView(activity);
            failure.setText(R.string.screen_targets_retry);
            failure.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
            failure.setTextSize(13f);
            failure.setPaddingRelative(dp(4), dp(6), dp(4), dp(8));
            targets.addView(failure);
        }
        rebuildDisplayModeSegment();
        rebuildSecondaryOptionsCard();
        if (stale) {
            disablePictureActions(modeSegmentHost);
            disablePictureActions(secondaryCard);
        }
    }

    private void buildCollapsibleMonitorCard() {
        if (monitorEntries.isEmpty()) return;

        MonitorEntry activeEntry = monitorEntries.get(0);
        for (MonitorEntry entry : monitorEntries) {
            if (entry.current) {
                activeEntry = entry;
                break;
            }
        }

        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackgroundResource(R.drawable.bg_stream_bento_card);
        card.setClipToOutline(true);

        // Compact single header row: ● ActiveName  2560×1440  [N 台屏幕 ▾]
        LinearLayout header = new LinearLayout(activity);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);
        header.setPaddingRelative(dp(12), dp(10), dp(12), dp(10));
        header.setBackgroundResource(R.drawable.bg_stream_bento_row);
        header.setClickable(true);
        header.setFocusable(true);
        header.setFocusableInTouchMode(false);
        com.limelight.utils.FluidMotion.installPressSpring(header, 0.99f);

        View greenDot = new View(activity);
        android.graphics.drawable.GradientDrawable dotBg = new android.graphics.drawable.GradientDrawable();
        dotBg.setShape(android.graphics.drawable.GradientDrawable.OVAL);
        dotBg.setColor(ContextCompat.getColor(activity, R.color.plan_b_stream_ok));
        greenDot.setBackground(dotBg);
        LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(dp(8), dp(8));
        dotLp.setMarginEnd(dp(8));
        header.addView(greenDot, dotLp);

        LinearLayout infoCol = new LinearLayout(activity);
        infoCol.setOrientation(LinearLayout.HORIZONTAL);
        infoCol.setGravity(Gravity.CENTER_VERTICAL);

        TextView nameView = new TextView(activity);
        nameView.setText(activeEntry.name);
        nameView.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
        nameView.setTextSize(13.5f);
        nameView.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        nameView.setSingleLine(true);
        nameView.setEllipsize(android.text.TextUtils.TruncateAt.END);
        infoCol.addView(nameView, new LinearLayout.LayoutParams(-2, -2));

        if (activeEntry.resolution != null && !activeEntry.resolution.isEmpty()) {
            TextView resView = new TextView(activity);
            resView.setText(activeEntry.resolution);
            resView.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
            resView.setTextSize(12f);
            resView.setSingleLine(true);
            LinearLayout.LayoutParams resLp = new LinearLayout.LayoutParams(-2, -2);
            resLp.setMarginStart(dp(6));
            infoCol.addView(resView, resLp);
        }
        LinearLayout.LayoutParams infoLp = new LinearLayout.LayoutParams(0, -2, 1f);
        infoLp.setMarginEnd(dp(8));
        header.addView(infoCol, infoLp);

        // Right pill: [N 台屏幕 ▾]
        LinearLayout countPill = new LinearLayout(activity);
        countPill.setOrientation(LinearLayout.HORIZONTAL);
        countPill.setGravity(Gravity.CENTER_VERTICAL);
        countPill.setPaddingRelative(dp(9), dp(3), dp(8), dp(3));
        android.graphics.drawable.GradientDrawable pillBg = new android.graphics.drawable.GradientDrawable();
        pillBg.setColor(0x10FFFFFF);
        pillBg.setCornerRadius(dp(999));
        countPill.setBackground(pillBg);

        TextView countLabel = new TextView(activity);
        countLabel.setText(monitorEntries.size() + " 台屏幕");
        countLabel.setTextColor(0xFF9AD8CA);
        countLabel.setTextSize(11.5f);
        countLabel.setSingleLine(true);
        countLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        countPill.addView(countLabel, new LinearLayout.LayoutParams(-2, -2));

        monitorChevronView = new TextView(activity);
        monitorChevronView.setText(monitorsExpanded ? "▴" : "▾");
        monitorChevronView.setTextColor(0xFF9AD8CA);
        monitorChevronView.setTextSize(11.5f);
        LinearLayout.LayoutParams chevLp = new LinearLayout.LayoutParams(-2, -2);
        chevLp.setMarginStart(dp(4));
        countPill.addView(monitorChevronView, chevLp);

        header.addView(countPill, new LinearLayout.LayoutParams(-2, -2));
        card.addView(header, new LinearLayout.LayoutParams(-1, -2));

        // Expandable monitor list
        monitorExpandList = new LinearLayout(activity);
        monitorExpandList.setOrientation(LinearLayout.VERTICAL);
        monitorExpandList.setBackgroundColor(0x33000000);
        monitorExpandList.setVisibility(monitorsExpanded ? View.VISIBLE : View.GONE);

        for (int i = 0; i < monitorEntries.size(); i++) {
            MonitorEntry entry = monitorEntries.get(i);
            View divider = new View(activity);
            divider.setBackgroundColor(ContextCompat.getColor(activity, R.color.plan_b_stream_bento_divider));
            monitorExpandList.addView(divider, new LinearLayout.LayoutParams(-1, Math.max(1, dp(1))));
            addCollapsibleMonitorRow(monitorExpandList, entry);
        }

        card.addView(monitorExpandList, new LinearLayout.LayoutParams(-1, -2));

        header.setOnClickListener(v -> {
            monitorsExpanded = !monitorsExpanded;
            monitorExpandList.setVisibility(monitorsExpanded ? View.VISIBLE : View.GONE);
            monitorChevronView.setText(monitorsExpanded ? "▴" : "▾");
        });

        LinearLayout.LayoutParams cardLp = new LinearLayout.LayoutParams(-1, -2);
        cardLp.bottomMargin = dp(6);
        targets.addView(card, cardLp);
    }

    private void addCollapsibleMonitorRow(LinearLayout parent, MonitorEntry entry) {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPaddingRelative(dp(12), dp(9), dp(12), dp(9));
        if (entry.current) {
            row.setBackgroundColor(0x1A8EC5D0);
        } else {
            row.setBackgroundResource(R.drawable.bg_stream_bento_row);
        }

        LinearLayout textCol = new LinearLayout(activity);
        textCol.setOrientation(LinearLayout.VERTICAL);

        LinearLayout titleRow = new LinearLayout(activity);
        titleRow.setOrientation(LinearLayout.HORIZONTAL);
        titleRow.setGravity(Gravity.CENTER_VERTICAL);

        TextView nameView = new TextView(activity);
        nameView.setText(entry.name);
        nameView.setTextSize(13f);
        nameView.setSingleLine(true);
        nameView.setEllipsize(android.text.TextUtils.TruncateAt.END);
        nameView.setTypeface(Typeface.create("sans-serif-medium", entry.current ? Typeface.BOLD : Typeface.NORMAL));
        nameView.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
        titleRow.addView(nameView, new LinearLayout.LayoutParams(-2, -2));

        if (entry.current) {
            TextView liveTag = new TextView(activity);
            liveTag.setText("● 当前");
            liveTag.setTextSize(11f);
            liveTag.setSingleLine(true);
            liveTag.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_ok));
            LinearLayout.LayoutParams tagLp = new LinearLayout.LayoutParams(-2, -2);
            tagLp.setMarginStart(dp(6));
            titleRow.addView(liveTag, tagLp);
        }

        TextView detailView = new TextView(activity);
        detailView.setText(entry.detail);
        detailView.setTextSize(11.5f);
        detailView.setPadding(0, dp(2), 0, 0);
        detailView.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));

        textCol.addView(titleRow);
        textCol.addView(detailView);
        LinearLayout.LayoutParams textLp = new LinearLayout.LayoutParams(0, -2, 1f);
        textLp.setMarginEnd(dp(8));
        row.addView(textCol, textLp);

        if (entry.current) {
            TextView selectedLabel = new TextView(activity);
            selectedLabel.setText("已选");
            selectedLabel.setTextSize(12f);
            selectedLabel.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_accent));
            selectedLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            row.addView(selectedLabel, new LinearLayout.LayoutParams(-2, -2));
        } else if (entry.select != null) {
            TextView switchLabel = new TextView(activity);
            switchLabel.setText(entry.actionLabel);
            switchLabel.setTextSize(12f);
            switchLabel.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_accent));
            switchLabel.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            switchLabel.setPaddingRelative(dp(10), dp(4), dp(10), dp(4));
            android.graphics.drawable.GradientDrawable switchBg = new android.graphics.drawable.GradientDrawable();
            switchBg.setCornerRadius(dp(999));
            switchBg.setColor(0x228EC5D0);
            switchBg.setStroke(Math.max(1, dp(1)), 0x4D8EC5D0);
            switchLabel.setBackground(switchBg);
            View.OnClickListener switchAction = v -> runTarget(entry.select);
            row.setClickable(true);
            row.setFocusable(true);
            row.setOnClickListener(switchAction);
            switchLabel.setOnClickListener(switchAction);
            row.addView(switchLabel, new LinearLayout.LayoutParams(-2, -2));
        }

        if (entry.manageOutputs && canToggleOutput(entry.output)) {
            String key = entry.output.optString("key");
            boolean active = entry.output.optBoolean("active");
            Switch toggle = new Switch(activity);
            toggle.setContentDescription(activity.getString(R.string.screen_output_name, entry.name,
                    activity.getString(active ? R.string.screen_on : R.string.screen_off)));
            toggle.setShowText(false);
            toggle.setThumbDrawable(new android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT));
            toggle.setTrackDrawable(new android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT));
            toggle.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.bg_stream_capsule_switch, 0);
            toggle.setMinHeight(dp(34));
            toggle.setMinWidth(0);
            toggle.setPaddingRelative(dp(8), 0, 0, 0);
            toggle.setChecked(active);
            toggle.setEnabled(!key.isEmpty() && canManageOutputs());
            toggle.setOnCheckedChangeListener((button, wanted) -> {
                if (wanted == active) return;
                button.setChecked(active);
                if (requesting) return;
                request(wanted ? "enable" : "disable", key, -1,
                        activity.getString(wanted ? R.string.screen_enabling : R.string.screen_disabling, entry.name));
            });
            row.addView(toggle, new LinearLayout.LayoutParams(-2, -2));
        }

        parent.addView(row, new LinearLayout.LayoutParams(-1, -2));
    }

    private void rebuildDisplayModeSegment() {
        modeSegmentHost.removeAllViews();
        boolean hasAnyMode = modePhysicalActive || modePhysicalSelect != null
                || modeSuperAvailable || modeSuperActive
                || modeVirtualAvailable || modeVirtualActive;
        if (!hasAnyMode) {
            modeSegmentHost.setVisibility(View.GONE);
            return;
        }
        modeSegmentHost.setVisibility(View.VISIBLE);
        LinearLayout track = new LinearLayout(activity);
        track.setOrientation(LinearLayout.HORIZONTAL);
        track.setPadding(dp(3), dp(3), dp(3), dp(3));
        android.graphics.drawable.GradientDrawable trackBg = new android.graphics.drawable.GradientDrawable();
        trackBg.setColor(0x8F081013);
        trackBg.setCornerRadius(dp(12));
        trackBg.setStroke(Math.max(1, dp(1)), 0x12FFFFFF);
        track.setBackground(trackBg);

        boolean superActive = hostSuperScreenActive != null ? hostSuperScreenActive : modeSuperActive;
        boolean superSelected = superActive;
        boolean virtualSelected = !superActive && modeVirtualActive;
        boolean physicalSelected = !superActive && !modeVirtualActive && modePhysicalActive;

        Runnable physicalClick = physicalSelected ? null : (modePhysicalSelect != null ? modePhysicalSelect : (superActive ? modeSuperSelect : null));
        Runnable superClick = superSelected ? null : (modeSuperAvailable ? modeSuperSelect : null);
        Runnable virtualClick = virtualSelected ? null : (modeVirtualAvailable ? modeVirtualSelect : null);

        track.addView(buildDisplayModeSegmentPill(R.string.stream_display_mode_physical, physicalSelected,
                physicalSelected || physicalClick != null, physicalClick),
                new LinearLayout.LayoutParams(0, dp(34), 1f));
        track.addView(buildDisplayModeSegmentPill(R.string.stream_display_mode_super, superSelected,
                superSelected || superClick != null, superClick),
                new LinearLayout.LayoutParams(0, dp(34), 1f));
        track.addView(buildDisplayModeSegmentPill(R.string.stream_display_mode_virtual, virtualSelected,
                virtualSelected || virtualClick != null, virtualClick),
                new LinearLayout.LayoutParams(0, dp(34), 1f));

        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, -2);
        lp.bottomMargin = dp(6);
        modeSegmentHost.addView(track, lp);
    }

    private TextView buildDisplayModeSegmentPill(int labelRes, boolean selected, boolean enabled, Runnable action) {
        TextView pill = new TextView(activity);
        pill.setText(labelRes);
        pill.setTextSize(12.5f);
        pill.setSingleLine(true);
        pill.setEllipsize(android.text.TextUtils.TruncateAt.END);
        pill.setGravity(Gravity.CENTER);
        pill.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        pill.setPaddingRelative(dp(4), 0, dp(4), 0);
        pill.setSelected(selected);
        pill.setEnabled(enabled && !requesting);
        if (selected) {
            pill.setTextColor(0xFF0D2024);
            pill.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
            android.graphics.drawable.GradientDrawable bg = new android.graphics.drawable.GradientDrawable(
                    android.graphics.drawable.GradientDrawable.Orientation.TL_BR,
                    new int[]{0xFF9AD8CA, 0xFF8EC5D0});
            bg.setCornerRadius(dp(9));
            pill.setBackground(bg);
        } else {
            pill.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
            pill.setAlpha(enabled ? 1f : 0.45f);
            pill.setBackgroundColor(android.graphics.Color.TRANSPARENT);
        }
        if (action != null && enabled) {
            pill.setClickable(true);
            pill.setFocusable(true);
            com.limelight.utils.FluidMotion.installPressSpring(pill, 0.96f);
            pill.setOnClickListener(v -> runTarget(action));
        }
        return pill;
    }

    void setDesktopCoverAction(Runnable action) {
        this.desktopCoverAction = action;
        rebuildSecondaryOptionsCard();
    }

    private void rebuildSecondaryOptionsCard() {
        secondaryCard.removeAllViews();
        boolean hasSingle = singleDisplayChecked != null && singleDisplaySelect != null;
        boolean hasCover = desktopCoverAction != null;
        if (!hasSingle && !hasCover) {
            secondarySection.setVisibility(View.GONE);
            return;
        }
        secondarySection.setVisibility(View.VISIBLE);
        if (hasSingle) {
            final boolean checked = singleDisplayChecked;
            final Runnable select = singleDisplaySelect;
            LinearLayout soloRow = new LinearLayout(activity);
            soloRow.setOrientation(LinearLayout.HORIZONTAL);
            soloRow.setGravity(Gravity.CENTER_VERTICAL);
            soloRow.setBackgroundResource(R.drawable.bg_stream_bento_row);
            soloRow.setPaddingRelative(dp(12), dp(6), dp(12), dp(6));
            soloRow.setMinimumHeight(dp(42));

            CheckBox only = new CheckBox(activity);
            only.setText("仅用此屏并集中窗口");
            only.setChecked(checked);
            only.setButtonDrawable(null);
            only.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.bg_stream_capsule_switch, 0);
            only.setCompoundDrawablePadding(dp(10));
            only.setBackgroundColor(android.graphics.Color.TRANSPARENT);
            only.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
            only.setTextSize(13.5f);
            only.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            only.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
            only.setFocusable(true);
            only.setFocusableInTouchMode(false);
            only.setEnabled(!requesting);
            only.setOnClickListener(v -> {
                only.setChecked(checked);
                runTarget(select);
            });
            soloRow.addView(only, new LinearLayout.LayoutParams(0, -2, 1f));

            TextView soloHelp = StreamHelpPopover.createBadge(activity, StreamHelpPopover.SOLO_DISPLAY);
            LinearLayout.LayoutParams helpLp = new LinearLayout.LayoutParams(dp(19), dp(19));
            helpLp.setMarginStart(dp(8));
            soloRow.addView(soloHelp, helpLp);

            secondaryCard.addView(soloRow, new LinearLayout.LayoutParams(-1, -2));
        }
        if (hasSingle && hasCover) {
            View divider = new View(activity);
            divider.setBackgroundColor(ContextCompat.getColor(activity, R.color.plan_b_stream_bento_divider));
            LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(-1, Math.max(1, dp(1)));
            dlp.setMarginStart(dp(14));
            dlp.setMarginEnd(dp(14));
            secondaryCard.addView(divider, dlp);
        }
        if (hasCover) {
            TextView cover = new TextView(activity);
            cover.setText(R.string.save_desktop_cover);
            cover.setContentDescription(activity.getString(R.string.save_desktop_cover));
            cover.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
            cover.setTextSize(13.5f);
            cover.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            cover.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
            cover.setMinHeight(dp(42));
            cover.setPaddingRelative(dp(12), dp(8), dp(12), dp(8));
            cover.setBackgroundResource(R.drawable.bg_stream_bento_row);
            Drawable startIcon = activity.getDrawable(R.drawable.ic_computer).mutate();
            startIcon.setTint(ContextCompat.getColor(activity, R.color.plan_b_stream_accent));
            Drawable chevron = activity.getDrawable(R.drawable.ic_section_next).mutate();
            chevron.setTint(0x80B8CBD9);
            cover.setCompoundDrawablesRelativeWithIntrinsicBounds(startIcon, null, chevron, null);
            cover.setCompoundDrawablePadding(dp(10));
            cover.setTag(TAG_LOCAL_ACTION);
            cover.setClickable(true);
            cover.setFocusable(true);
            cover.setFocusableInTouchMode(false);
            cover.setOnClickListener(v -> runLocalAction(desktopCoverAction));
            secondaryCard.addView(cover, new LinearLayout.LayoutParams(-1, -2));
        }
    }

    void addSuperScreen(boolean active, boolean available, Runnable select) {
        modeSuperActive = active;
        modeSuperAvailable = available;
        modeSuperSelect = select;
        // Controlled via the compact 3-state Display Mode segmented pill; "?" explains all 3 modes.
    }

    void addVirtualExtension(DisplayInventoryClient.Inventory inventory,
            java.util.function.Consumer<DisplayInventoryClient.Display> onCapture) {
        if (virtualExtension == null) return;
        boolean active = virtualExtension.optBoolean("active");
        if (!active && !virtualExtension.optBoolean("available")) return;

        boolean superActive = hostSuperScreenActive != null ? hostSuperScreenActive : modeSuperActive;
        boolean capture = !superActive && virtualExtension.optBoolean("capture");
        boolean isClosing = !superActive && (active || capture);
        Runnable toggle = () -> request(isClosing ? "close-virtual-extension" : "extend-virtual", null, -1,
                activity.getString(isClosing ? R.string.stream_virtual_extension_closing
                        : R.string.stream_virtual_extension_opening));
        modeVirtualActive = capture;
        modeVirtualAvailable = true;
        modeVirtualSelect = active && !capture ? null : toggle;

        if (!active || capture) return;
        String deviceId = virtualExtension.optString("deviceId");
        if (deviceId.isEmpty()) return;
        for (DisplayInventoryClient.Display display : inventory.displays) {
            if (!display.virtual || !display.isActive() || !display.deviceId.equalsIgnoreCase(deviceId)) continue;
            if (!canCapture(inventory, display, DisplayInventoryClient.findSessionOutput(inventory, display, liveOutputs), liveOutputs)) break;
            Runnable switchCapture = () -> onCapture.accept(display);
            modeVirtualSelect = switchCapture;
            break;
        }
    }

    void addSingleDisplayOption(boolean checked, Runnable select) {
        this.singleDisplayChecked = checked;
        this.singleDisplaySelect = select;
    }

    void addTarget(DisplayInventoryClient.Display display, boolean current, Runnable select, boolean manageOutputs) {
        JSONObject match = DisplayInventoryClient.findSessionOutput(inventory, display, liveOutputs);
        if (match != null) shownKeys.add(match.optString("key"));
        boolean captured = match != null ? match.optBoolean("capture") : current;
        Runnable action = captured || !canCapture(inventory, display, match, liveOutputs) ? null : select;
        if (!display.virtual) {
            if (captured) modePhysicalActive = true;
            else if (modePhysicalSelect == null && action != null) modePhysicalSelect = action;
        }
        String res = display.isActive() ? (display.width + "×" + display.height) : "";
        String detail = activity.getString(display.virtual ? R.string.monitor_virtual : R.string.monitor_physical);
        if (display.isActive()) detail += "  ·  " + display.width + " × " + display.height;
        monitorEntries.add(new MonitorEntry(display.name, res, detail, match, captured,
                R.string.screen_switch, action, manageOutputs));
    }

    static boolean canCapture(DisplayInventoryClient.Inventory inventory, DisplayInventoryClient.Display display, JSONObject output, JSONArray outputs) {
        if (output != null) return output.optBoolean("captureAllowed", true);
        if (inventory.supportsSessionOutputKeys || !display.sessionOutputKey.isEmpty()) return false;
        // Some older hosts have no stable session key. An ambiguous name cannot grant a denied action.
        if (outputs != null) for (int i = 0; i < outputs.length(); i++) {
            JSONObject candidate = outputs.optJSONObject(i);
            if (candidate != null && display.name.equals(candidate.optString("name"))
                    && display.virtual == candidate.optBoolean("virtual") && !candidate.optBoolean("captureAllowed", true)) return false;
        }
        return true;
    }

    static boolean canToggleOutput(JSONObject output) {
        if (output == null || output.optBoolean("capture")) return false;
        if (!output.has("removeAllowed")) return true;
        return output.optBoolean("active") && output.optBoolean("removeAllowed");
    }

    private void addScreenRow(String name, String detail, JSONObject output, boolean current,
            int actionLabel, Runnable select, boolean manageOutputs) {
        LinearLayout row = new LinearLayout(activity);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPaddingRelative(dp(14), dp(11), dp(12), dp(11));
        android.graphics.drawable.GradientDrawable card = new android.graphics.drawable.GradientDrawable();
        card.setCornerRadius(dp(16));
        card.setColor(ContextCompat.getColor(activity, current
                ? R.color.plan_b_stream_display_card_active
                : R.color.plan_b_stream_display_card));
        card.setStroke(Math.max(1, dp(1)), ContextCompat.getColor(activity, current
                ? R.color.plan_b_stream_display_rim_active
                : R.color.plan_b_stream_bento_rim));
        row.setBackground(card);
        LinearLayout.LayoutParams space = new LinearLayout.LayoutParams(-1, -2);
        space.bottomMargin = dp(7);
        targets.addView(row, space);
        LinearLayout text = new LinearLayout(activity);
        text.setOrientation(LinearLayout.VERTICAL);
        text.setGravity(Gravity.CENTER_VERTICAL);

        LinearLayout titleRow = new LinearLayout(activity);
        titleRow.setOrientation(LinearLayout.HORIZONTAL);
        titleRow.setGravity(Gravity.CENTER_VERTICAL);
        TextView nameView = new TextView(activity);
        nameView.setText(name);
        nameView.setTextSize(15f);
        nameView.setSingleLine(true);
        nameView.setEllipsize(android.text.TextUtils.TruncateAt.END);
        nameView.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        nameView.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
        titleRow.addView(nameView, new LinearLayout.LayoutParams(-2, -2));

        if (current) {
            TextView liveBadge = new TextView(activity);
            liveBadge.setText(R.string.stream_badge_live_streaming);
            liveBadge.setTextSize(10.5f);
            liveBadge.setSingleLine(true);
            liveBadge.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            liveBadge.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_ok));
            android.graphics.drawable.GradientDrawable liveBg = new android.graphics.drawable.GradientDrawable();
            liveBg.setCornerRadius(dp(999));
            liveBg.setColor(ContextCompat.getColor(activity, R.color.plan_b_stream_ok_bg));
            liveBg.setStroke(Math.max(1, dp(1)), 0x454ADE80);
            liveBadge.setBackground(liveBg);
            liveBadge.setPaddingRelative(dp(7), dp(1), dp(7), dp(2));
            LinearLayout.LayoutParams badgeLp = new LinearLayout.LayoutParams(-2, -2);
            badgeLp.setMarginStart(dp(7));
            titleRow.addView(liveBadge, badgeLp);
        }

        TextView caption = new TextView(activity);
        caption.setText(detail);
        caption.setTextSize(12f);
        caption.setPadding(0, dp(3), 0, 0);
        caption.setTextColor(current ? 0xFFCFE2EC : ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
        text.addView(titleRow);
        text.addView(caption);
        LinearLayout.LayoutParams textLp = new LinearLayout.LayoutParams(0, -2, 1);
        textLp.setMarginEnd(dp(10));
        row.addView(text, textLp);
        if (select != null) {
            boolean primaryAction = actionLabel == R.string.stream_enable_super_screen;
            Button choose = new Button(activity);
            choose.setText(actionLabel);
            choose.setAllCaps(false);
            choose.setTextSize(12.5f);
            choose.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            choose.setContentDescription(actionLabel == R.string.screen_switch ?
                    activity.getString(R.string.screen_switch_to, name) : activity.getString(actionLabel));
            choose.setTextColor(primaryAction
                    ? android.graphics.Color.WHITE
                    : ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
            android.graphics.drawable.GradientDrawable pill = new android.graphics.drawable.GradientDrawable();
            pill.setCornerRadius(dp(999));
            if (primaryAction) {
                pill.setColor(0xFF8EC5D0);
            } else {
                pill.setColor(0x228EC5D0);
                pill.setStroke(Math.max(1, dp(1)), 0x4D8EC5D0);
            }
            choose.setBackground(pill);
            choose.setStateListAnimator(null);
            choose.setGravity(Gravity.CENTER);
            choose.setMinHeight(dp(34));
            choose.setMinimumHeight(dp(34));
            choose.setMinWidth(dp(64));
            choose.setMinimumWidth(dp(64));
            choose.setPaddingRelative(dp(14), dp(2), dp(14), dp(2));
            com.limelight.utils.FluidMotion.installPressSpring(choose, 0.96f);
            View.OnClickListener switchHere = v -> runTarget(select);
            text.setOnClickListener(switchHere);
            choose.setOnClickListener(switchHere);
            row.addView(choose, new LinearLayout.LayoutParams(-2, -2));
        }
        if (!manageOutputs || !canToggleOutput(output)) return;
        String key = output.optString("key");
        boolean active = output.optBoolean("active");
        Switch toggle = new Switch(activity);
        toggle.setContentDescription(activity.getString(R.string.screen_output_name, name,
                activity.getString(active ? R.string.screen_on : R.string.screen_off)));
        toggle.setShowText(false);
        toggle.setThumbDrawable(new android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT));
        toggle.setTrackDrawable(new android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT));
        toggle.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.bg_stream_capsule_switch, 0);
        toggle.setMinHeight(dp(36));
        toggle.setMinWidth(0);
        toggle.setPaddingRelative(dp(8), 0, 0, 0);
        toggle.setChecked(active);
        toggle.setEnabled(!key.isEmpty() && canManageOutputs());
        toggle.setOnCheckedChangeListener((button, wanted) -> {
            if (wanted == active) return;
            button.setChecked(active);
            if (requesting) return;
            request(wanted ? "enable" : "disable", key, -1,
                    activity.getString(wanted ? R.string.screen_enabling : R.string.screen_disabling, name));
        });
        row.addView(toggle, new LinearLayout.LayoutParams(-2, -2));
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
            if (TAG_LOCAL_ACTION.equals(child.getTag())) {
                continue;
            }
            if (child instanceof Button
                    || child instanceof android.widget.CompoundButton
                    || child.isClickable()) {
                child.setEnabled(false);
                child.setAlpha(0.55f);
            }
            if (child instanceof ViewGroup) {
                disablePictureActions((ViewGroup) child);
            }
        }
    }

    void switchSuperScreen(boolean enable, String targetDeviceId, DisplayInventoryClient.Mode preferredMode,
            Runnable fallbackTopology) {
        String action = enable ? "enter-super-screen" : "exit-super-screen";
        String waiting = activity.getString(enable
                ? R.string.stream_super_screen_enabling_live
                : R.string.stream_super_screen_disabling_live);
        requestInternal(action, targetDeviceId, -1, waiting, preferredMode, fallbackTopology);
    }

    private void request(String action, String key, int count, String waiting) {
        request(action, key, count, waiting, null);
    }

    private void request(String action, String key, int count, String waiting, DisplayInventoryClient.Mode mode) {
        requestInternal(action, key, count, waiting, mode, null);
    }

    private void requestInternal(String action, String key, int count, String waiting,
            DisplayInventoryClient.Mode mode, Runnable fallbackUnsupported) {
        boolean resizing = "resize-display-stream".equals(action) || "resize-stream".equals(action);
        boolean switchingSuper = "enter-super-screen".equals(action) || "exit-super-screen".equals(action);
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
            if (fallbackUnsupported != null) {
                requesting = false;
                status.setVisibility(View.GONE);
                setNavigationEnabled(true);
                fallbackUnsupported.run();
                return;
            }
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
                JSONObject renderedResult = result;
                if ("stream-mode".equals(action)) {
                    JSONObject video = result.optJSONObject("encodedVideo");
                    if (video == null || video.optInt("fps") != mode.fps || video.optInt("width") != mode.width ||
                            video.optInt("height") != mode.height) throw new DisplayInventoryClient.SessionError("display_mode_unavailable");
                    activity.runOnUiThread(() -> {
                        if (!activity.isFinishing() && !activity.isDestroyed()) streamMode.applied(mode.fps);
                    });
                } else if (switchingSuper) {
                    boolean enabledSuper = "enter-super-screen".equals(action);
                    if (profileKey != null && !profileKey.isEmpty()) {
                        MonitorSelection.setSuperScreenPreferred(activity, profileKey, enabledSuper);
                    }
                    DisplayInventoryClient.Mode switched = DisplayInventoryClient.confirmedSessionSwitchMode(result, enabledSuper);
                    activity.runOnUiThread(() -> {
                        if (!activity.isFinishing() && !activity.isDestroyed()) {
                            streamMode.superScreenSwitched(enabledSuper, switched.width, switched.height, switched.fps);
                        }
                    });
                } else if ("extend-virtual".equals(action) || "close-virtual-extension".equals(action)) {
                    if (profileKey != null && !profileKey.isEmpty()) {
                        MonitorSelection.setPreferredDisplayMode(activity, profileKey,
                                "extend-virtual".equals(action)
                                        ? MonitorSelection.DISPLAY_MODE_VIRTUAL_EXT
                                        : MonitorSelection.DISPLAY_MODE_PHYSICAL);
                    }
                    if ("extend-virtual".equals(action)) {
                        JSONObject ext = result.optJSONObject("virtualExtension");
                        if (ext != null && ext.optBoolean("active") && !ext.optBoolean("capture")) {
                            String vKey = findVirtualCaptureKey(result);
                            if (vKey != null && !vKey.isEmpty()) {
                                renderedResult = DisplayInventoryClient.sessionDisplays(
                                        activity, host, session, "capture", vKey, -1, false, null);
                            }
                        }
                    }
                } else if (resizing) {
                    boolean virtual = isVirtualDesktopResult(result, key);
                    DisplayInventoryClient.Mode desktop = DisplayInventoryClient.confirmedDesktopMode(result, key, mode,
                            "resize-display-stream".equals(action) ? "captureDesktop" : "virtualDesktop");
                    activity.runOnUiThread(() -> {
                        if (!activity.isFinishing() && !activity.isDestroyed())
                            streamMode.resolutionApplied(desktop.width, desktop.height, desktop.fps, virtual, revision);
                    });
                }
                final JSONObject uiResult = renderedResult;
                activity.runOnUiThread(() -> { if (isOpen() && number == requestNumber) render(uiResult); });
            } catch (Exception error) {
                String reason = error instanceof DisplayInventoryClient.SessionError
                        ? ((DisplayInventoryClient.SessionError) error).reason : "";
                activity.runOnUiThread(() -> {
                    if (isOpen() && number == requestNumber) {
                        if (switchingSuper && fallbackUnsupported != null
                                && ("invalid_request".equals(reason) || "unsupported".equals(reason))) {
                            requesting = false;
                            status.setVisibility(View.GONE);
                            setNavigationEnabled(true);
                            fallbackUnsupported.run();
                            return;
                        }
                        if (automatic && error instanceof java.io.IOException &&
                                !(error instanceof DisplayInventoryClient.SessionError) && content.getChildCount() > 0) {
                            // A failed poll cannot invalidate the last confirmed picture mode.
                            // Keep it readable, invalidate any open picker, and renew before accepting changes.
                            renderedState = null;
                            stateGeneration++;
                            activeDisplayKey = null;
                            dismissStalePicker();
                            disablePictureActions(content);
                            status.setText(R.string.screen_refresh_retry);
                            status.setVisibility(View.VISIBLE);
                            schedulePoll();
                        } else {
                            showError(reason, automatic);
                            if ((resizing || switchingSuper) && error instanceof java.io.IOException &&
                                    !(error instanceof DisplayInventoryClient.SessionError)) schedulePoll();
                        }
                    }
                });
            }
        });
    }

    static String findVirtualCaptureKey(JSONObject result) {
        if (result == null) return null;
        JSONArray outputs = result.optJSONArray("outputs");
        if (outputs == null) return null;
        for (int i = 0; i < outputs.length(); i++) {
            JSONObject output = outputs.optJSONObject(i);
            if (output != null && output.optBoolean("virtual") && output.optBoolean("active")
                    && output.optBoolean("captureAllowed", true)) {
                String k = output.optString("key");
                if (k != null && !k.isEmpty()) return k;
            }
        }
        return null;
    }

    static boolean isVirtualDesktopResult(JSONObject result, String key) {
        if (result == null) return false;
        JSONArray outputs = result.optJSONArray("outputs");
        if (outputs != null) {
            if (key != null && !key.isEmpty()) {
                for (int i = 0; i < outputs.length(); i++) {
                    JSONObject output = outputs.optJSONObject(i);
                    if (output != null && key.equalsIgnoreCase(output.optString("key"))) {
                        return output.optBoolean("virtual");
                    }
                }
            }
            for (int i = 0; i < outputs.length(); i++) {
                JSONObject output = outputs.optJSONObject(i);
                if (output != null && output.optBoolean("capture")) {
                    return output.optBoolean("virtual");
                }
            }
        }
        return result.optJSONObject("virtualDesktop") != null
                && result.optJSONObject("captureDesktop") == null;
    }

    private boolean isOpen() {
        return !closed && !activity.isFinishing() && !activity.isDestroyed();
    }

    private boolean visible() {
        return isOpen() && panel.isShown();
    }

    void render(JSONObject state) {
        JSONArray outputs = state.optJSONArray("outputs");
        if (outputs == null) { showError("", false); return; }
        schedulePoll();
        String current = state.toString();
        if (!requesting && current.equals(renderedState)) {
            if (visible() && inventoryLoadFailed && inventoryRetryPending && !inventoryLoading
                    && inventoryRetryCount < MAX_INVENTORY_AUTO_RETRIES) {
                inventoryRetryPending = false;
                loadTargets(true);
            }
            return;
        }
        boolean topologyChanged = renderedState != null && !renderedState.equals(current);
        renderedState = current;
        stateGeneration++;
        String nextActiveKey = null;
        for (int i = 0; i < outputs.length(); i++) {
            JSONObject output = outputs.optJSONObject(i);
            if (output != null && output.optBoolean("capture") && output.optBoolean("active")) {
                nextActiveKey = output.optString("key");
                break;
            }
        }
        activeDisplayKey = nextActiveKey;
        dismissStalePicker();
        if (topologyChanged) {
            DisplayInventoryClient.invalidate(host);
            if (visible()) {
                inventoryRetryCount = 0;
                inventoryRetryPending = false;
                loadTargets(false);
            } else {
                inventoryLoadFailed = true;
                inventoryRetryPending = true;
            }
        } else if (visible() && inventoryLoadFailed && inventoryRetryPending && !inventoryLoading
                && inventoryRetryCount < MAX_INVENTORY_AUTO_RETRIES) {
            DisplayInventoryClient.invalidate(host);
            inventoryRetryPending = false;
            loadTargets(true);
        }
        requesting = false;
        setNavigationEnabled(true);
        status.setVisibility(View.GONE);
        content.removeAllViews();
        liveOutputs = outputs;
        virtualExtension = state.optJSONObject("virtualExtension");
        hostSuperScreenActive = state.has("superScreenActive")
                ? state.optBoolean("superScreenActive")
                : null;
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
                    LinearLayout modeCard = new LinearLayout(activity);
                    modeCard.setOrientation(LinearLayout.HORIZONTAL);
                    modeCard.setGravity(Gravity.CENTER_VERTICAL);
                    modeCard.setBackgroundResource(R.drawable.bg_stream_bento_card);
                    modeCard.setClipToOutline(true);
                    View resRow = null;
                    if (desktop == null) {
                        label(activity.getString(R.string.screen_desktop_resize_unavailable));
                    } else {
                        resRow = buildResolutionPickerTile(key, desktop, video, anyDisplay ? "resize-display-stream" : "resize-stream");
                    }
                    View fpsRow = buildFrameRatesTile(key, video);
                    if (resRow != null) {
                        modeCard.addView(resRow, new LinearLayout.LayoutParams(0, -2, fpsRow != null ? 1.25f : 1f));
                    }
                    if (resRow != null && fpsRow != null) {
                        View divider = new View(activity);
                        divider.setBackgroundColor(ContextCompat.getColor(activity, R.color.plan_b_stream_bento_divider));
                        LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(Math.max(1, dp(1)), dp(32));
                        dlp.topMargin = dp(8);
                        dlp.bottomMargin = dp(8);
                        modeCard.addView(divider, dlp);
                    }
                    if (fpsRow != null) {
                        modeCard.addView(fpsRow, new LinearLayout.LayoutParams(0, -2, resRow != null ? 0.85f : 1f));
                    }
                    if (modeCard.getChildCount() > 0) {
                        LinearLayout.LayoutParams cardLp = new LinearLayout.LayoutParams(-1, -2);
                        cardLp.bottomMargin = dp(6);
                        content.addView(modeCard, cardLp);
                    }
                    break;
                }
            }
        }
        if (captured && content.getChildCount() == 0) label(activity.getString(R.string.screen_video_resize_update));
    }

    private View buildResolutionPickerTile(String key, JSONObject desktop, JSONObject video, String action) {
        JSONObject current = desktop.optJSONObject("current");
        JSONArray modes = desktop.optJSONArray("modes");
        if (current == null || modes == null || video == null || video.optInt("fps") <= 0 ||
                key.length() != 64 || !key.equals(desktop.optString("key"))) return null;

        int displayHz = current.optInt("fps"), videoFps = video.optInt("fps");
        int currentWidth = current.optInt("width"), currentHeight = current.optInt("height");
        if (modes.length() == 0) {
            label(activity.getString(R.string.screen_desktop_resize_unavailable));
            return null;
        }
        // Keep one entry per resolution in Host order. The old filter required an exact
        // current-refresh match, which hid every other mode when the monitor used different
        // refresh rates per resolution and surfaced a misleading "decoder" message.
        java.util.Map<String, int[]> sizes = new java.util.LinkedHashMap<>();
        for (int i = 0; i < modes.length(); i++) {
            JSONObject item = modes.optJSONObject(i);
            if (item == null) continue;
            int width = item.optInt("width"), height = item.optInt("height"), hz = item.optInt("fps");
            if (width <= 0 || height <= 0 || hz <= 0) continue;
            String sizeKey = width + "x" + height;
            if (!sizes.containsKey(sizeKey)) sizes.put(sizeKey, new int[]{width, height});
        }
        if (sizes.size() <= 1) {
            label(activity.getString(R.string.screen_desktop_resize_unavailable));
            return null;
        }
        int videoW = video.optInt("width"), videoH = video.optInt("height");
        boolean probeReliable = streamMode.supports(videoW, videoH, videoFps)
                || streamMode.supports(currentWidth, currentHeight, videoFps);
        int[] candidates = new int[4 * sizes.size()];
        int index = 0;
        for (int[] size : sizes.values()) {
            int width = size[0], height = size[1];
            boolean decoderSupports = probeReliable
                    ? (width == currentWidth && height == currentHeight)
                            || streamMode.supports(width, height, videoFps)
                    : true;
            int offset = 4 * index++;
            candidates[offset] = width;
            candidates[offset + 1] = height;
            // AndroidSessionDisplayPolicy expects the current display refresh marker so it
            // keeps all unique resolutions; resizing below preserves the encoded FPS instead
            // of forcing the desktop refresh rate onto the stream.
            candidates[offset + 2] = displayHz;
            candidates[offset + 3] = decoderSupports ? 1 : 0;
        }
        int[] choices = AndroidSessionDisplayPolicy.resolutions(currentWidth, currentHeight, displayHz,
                videoW, videoH, candidates);
        if ((choices.length - 1) / 2 <= 1) {
            // Match the settings page: when live decoder probing only confirms the current
            // size (or adaptive-playback metadata is incomplete), keep all Host display modes
            // selectable instead of hiding the whole resolution row.
            for (int offset = 3; offset < candidates.length; offset += 4) {
                candidates[offset] = 1;
            }
            choices = AndroidSessionDisplayPolicy.resolutions(currentWidth, currentHeight, displayHz,
                    videoW, videoH, candidates);
        }
        if ((choices.length - 1) / 2 <= 1) {
            label(activity.getString(R.string.screen_desktop_resize_unavailable));
            return null;
        }
        int checked = choices[0];
        List<String> labels = new ArrayList<>();
        for (int offset = choices.length - 2; offset > 0; offset -= 2) {
            labels.add(formatResolutionSpec(choices[offset], choices[offset + 1]));
        }
        String readout = (currentWidth > 0 && currentHeight > 0)
                ? (currentWidth + " × " + currentHeight)
                : (videoW > 0 && videoH > 0 ? (videoW + " × " + videoH) : "—");
        final int targetFps = videoFps;
        final int[] visibleChoices = choices;
        return buildBentoModeTile(key, R.string.stream_session_resolution, readout, R.string.stream_session_resolution_explained,
                R.drawable.ic_computer, labels, checked < 0 ? -1 : labels.size() - 1 - checked, which -> {
                    int offset = visibleChoices.length - 2 - 2 * which;
                    int nextW = visibleChoices[offset], nextH = visibleChoices[offset + 1];
                    request(action, key, -1, activity.getString(R.string.stream_session_resolution_changing),
                            new DisplayInventoryClient.Mode(nextW, nextH, targetFps));
                });
    }

    static String formatResolutionSpec(int width, int height) {
        String base = width + " × " + height;
        String aspect = describeAspectRatio(width, height);
        return aspect.isEmpty() ? base : base + "  ·  " + aspect;
    }

    private static String describeAspectRatio(int w, int h) {
        if (w <= 0 || h <= 0) return "";
        double r = w / (double) h;
        if (Math.abs(r - 16.0 / 9.0) < 0.025) {
            if (w == 3840 && h == 2160) return "4K · 16:9";
            if (w == 2560 && h == 1440) return "2K · 16:9";
            if (w == 1920 && h == 1080) return "1080p · 16:9";
            if (w == 1280 && h == 720) return "720p · 16:9";
            return "16:9";
        }
        if (Math.abs(r - 16.0 / 10.0) < 0.025) return "16:10";
        if (Math.abs(r - 3.0 / 2.0) < 0.025) return "3:2";
        if (Math.abs(r - 4.0 / 3.0) < 0.025) return "4:3";
        if (Math.abs(r - 2388.0 / 1668.0) < 0.02) return "10:7";
        if (Math.abs(r - 21.0 / 9.0) < 0.06 || Math.abs(r - 43.0 / 18.0) < 0.04) return "21:9";
        if (Math.abs(r - 20.0 / 9.0) < 0.04) return "20:9";
        return "";
    }

    private View buildFrameRatesTile(String key, JSONObject video) {
        if (video == null || key.length() != 64) return null;
        int width = video.optInt("width"), height = video.optInt("height"), current = video.optInt("fps");
        if (width <= 0 || height <= 0 || current <= 0) return null;
        List<Integer> rates = StreamFrameRateChoices.forStream(activity, width, height, current,
                (w, h, fps) -> streamMode.supports(w, h, fps));
        List<String> labels = new ArrayList<>();
        for (int fps : rates) {
            labels.add(activity.getString(R.string.stream_mode_fps, fps));
        }
        if (rates.isEmpty()) return null;
        return buildBentoModeTile(key, R.string.session_fps, current + " FPS",
                R.string.stream_device_frame_rate_explained, R.drawable.ic_stream_clock, labels, rates.indexOf(current),
                which -> request("stream-mode", key, -1, activity.getString(R.string.stream_device_frame_rate_changing),
                        new DisplayInventoryClient.Mode(width, height, rates.get(which))));
    }

    private void dismissStalePicker() {
        if (picker != null && picker.isShowing()) {
            boolean keyChanged = pickerDisplayKey != null && !pickerDisplayKey.equals(activeDisplayKey);
            if (pickerStateGeneration != stateGeneration || keyChanged) {
                picker.dismiss();
            }
        }
    }

    private View buildBentoModeTile(String displayKey, int title, String readout, int description, int icon, List<String> labels,
                                    int selected, IntConsumer apply) {
        LinearLayout cell = new LinearLayout(activity);
        cell.setOrientation(LinearLayout.VERTICAL);
        cell.setGravity(Gravity.CENTER_VERTICAL);
        cell.setMinimumHeight(dp(48));
        cell.setPaddingRelative(dp(12), dp(8), dp(10), dp(8));
        cell.setBackgroundResource(R.drawable.bg_stream_bento_row);
        cell.setClickable(true);
        cell.setFocusable(true);
        cell.setContentDescription(activity.getString(title) + " · " + readout);
        com.limelight.utils.FluidMotion.installPressSpring(cell, 0.98f);
        cell.setOnClickListener(v -> runTarget(() -> showModePicker(displayKey, title, description, labels, selected, apply)));

        LinearLayout topRow = new LinearLayout(activity);
        topRow.setOrientation(LinearLayout.HORIZONTAL);
        topRow.setGravity(Gravity.CENTER_VERTICAL);

        TextView cap = new TextView(activity);
        cap.setText(title);
        cap.setTextSize(11f);
        cap.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        cap.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
        cap.setSingleLine(true);
        topRow.addView(cap, new LinearLayout.LayoutParams(0, -2, 1f));

        TextView chev = new TextView(activity);
        chev.setText("▾");
        chev.setTextSize(10.5f);
        chev.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_accent));
        topRow.addView(chev, new LinearLayout.LayoutParams(-2, -2));
        cell.addView(topRow, new LinearLayout.LayoutParams(-1, -2));

        TextView val = new TextView(activity);
        val.setText(readout);
        val.setTextSize(13.5f);
        val.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        val.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
        val.setSingleLine(true);
        val.setEllipsize(android.text.TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams valLp = new LinearLayout.LayoutParams(-1, -2);
        valLp.topMargin = dp(2);
        cell.addView(val, valLp);
        return cell;
    }

    private void showModePicker(String displayKey, int title, int description, List<String> labels, int selected, IntConsumer apply) {
        if (picker != null && picker.isShowing()) {
            picker.dismiss();
        }
        final int capturedGeneration = stateGeneration;
        final String capturedDisplayKey = displayKey;
        LinearLayout body = new LinearLayout(activity);
        body.setOrientation(LinearLayout.VERTICAL);
        body.setPaddingRelative(dp(16), 0, dp(16), dp(14));

        TextView explanation = new TextView(activity);
        explanation.setText(description);
        explanation.setTextColor(ContextCompat.getColor(activity, R.color.home_muted));
        explanation.setTextSize(14);
        explanation.setPaddingRelative(dp(4), 0, dp(4), dp(10));
        body.addView(explanation, new LinearLayout.LayoutParams(-1, -2));

        ScrollView scroll = new ScrollView(activity);
        LinearLayout options = new LinearLayout(activity);
        options.setOrientation(LinearLayout.VERTICAL);
        scroll.addView(options, new ScrollView.LayoutParams(-1, -2));
        int availableHeight = activity.getWindow().getDecorView().getHeight();
        if (availableHeight <= 0) availableHeight = activity.getResources().getDisplayMetrics().heightPixels;
        int listHeight = Math.min(dp(Math.min(labels.size(), 6) * 48),
                Math.max(dp(96), availableHeight - dp(160)));
        body.addView(scroll, new LinearLayout.LayoutParams(-1, listHeight));

        TouchDialog builder = new TouchDialog(activity).setTitle(title);
        builder.setView(body);
        if (!com.limelight.utils.UiHelper.isTouchscreenClient(activity)) {
            builder.setNegativeButton(android.R.string.cancel, null);
        }
        AlertDialog dialog = builder.create();
        for (int position = 0; position < labels.size(); position++) {
            final int index = position;
            boolean current = index == selected;
            Button option = new Button(activity);
            option.setAllCaps(false);
            option.setText(labels.get(index));
            option.setTextSize(16);
            option.setTextColor(ContextCompat.getColor(activity, R.color.home_ink));
            option.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
            option.setMinHeight(dp(48));
            option.setPaddingRelative(dp(14), dp(6), dp(14), dp(6));
            option.setStateListAnimator(null);
            option.setBackgroundResource(R.drawable.bg_stream_mode_choice);
            option.setBackgroundTintList(null);
            option.setSelected(current);
            if (current) {
                option.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.detail_checked_mark, 0);
            }
            option.setOnClickListener(view -> {
                dialog.dismiss();
                if (capturedGeneration != stateGeneration
                        || (capturedDisplayKey != null && !capturedDisplayKey.equals(activeDisplayKey))) {
                    return;
                }
                if (!current) apply.accept(index);
            });
            options.addView(option, new LinearLayout.LayoutParams(-1, -2));
        }
        dialog.setOnDismissListener(dismissed -> {
            if (picker == dialog) {
                picker = null;
                pickerDisplayKey = null;
            }
        });
        picker = dialog;
        pickerDisplayKey = capturedDisplayKey;
        pickerStateGeneration = capturedGeneration;
        dialog.show();
        dialog.getWindow().setBackgroundDrawableResource(R.drawable.bg_detail_sheet);
        TouchDialog.positionOnStreamLeft(dialog, activity);
        View initial = options.getChildAt(Math.max(selected, 0));
        if (initial != null) {
            if (!initial.isInTouchMode()) initial.requestFocus();
            else if (selected >= 0) initial.post(() -> {
                if (initial.getBottom() > scroll.getHeight())
                    scroll.scrollTo(0, initial.getBottom() - scroll.getHeight());
            });
        }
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
        button.setTextColor(ContextCompat.getColor(activity, selected ? R.color.plan_b_stream_on_accent : R.color.plan_b_stream_text_primary));
        button.setBackgroundResource(selected ? R.drawable.bg_home_desktop : R.drawable.bg_home_add);
    }

    private static boolean isRecoverableDisplayError(String reason) {
        return !"unsupported".equals(reason) && !"session_required".equals(reason);
    }

    private void showError(String reason, boolean automatic) {
        requesting = false;
        renderedState = null;
        stateGeneration++;
        activeDisplayKey = null;
        dismissStalePicker();
        content.removeAllViews();
        liveOutputs = null;
        virtualExtension = null;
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
        if (!automatic && visible()) status.post(() -> {
            if (visible() && status.isShown()) status.requestRectangleOnScreen(
                    new android.graphics.Rect(0, 0, status.getWidth(), status.getHeight()), false);
        });
        if (isRecoverableDisplayError(reason)) schedulePoll();
    }

    private void setNavigationEnabled(boolean enabled) {
        if (enabled && inventoryLoadFailed) {
            disablePictureActions(targets);
            disablePictureActions(modeSegmentHost);
            disablePictureActions(secondaryCard);
            for (int i = 0; i < secondaryCard.getChildCount(); i++) {
                View child = secondaryCard.getChildAt(i);
                if (TAG_LOCAL_ACTION.equals(child.getTag())) {
                    child.setEnabled(true);
                    child.setAlpha(1.0f);
                }
            }
        } else {
            for (int i = 0; i < targets.getChildCount(); i++) targets.getChildAt(i).setEnabled(enabled);
            setInteractiveChildrenEnabled(modeSegmentHost, enabled);
            setInteractiveChildrenEnabled(secondaryCard, enabled);
        }
        refreshButton.setEnabled(enabled);
    }

    private static void setInteractiveChildrenEnabled(ViewGroup parent, boolean enabled) {
        for (int i = 0; i < parent.getChildCount(); i++) {
            View child = parent.getChildAt(i);
            if (child instanceof ViewGroup) {
                setInteractiveChildrenEnabled((ViewGroup) child, enabled);
            }
            if (child.isClickable() || child instanceof android.widget.CompoundButton) {
                child.setEnabled(enabled);
                child.setAlpha(enabled ? 1.0f : 0.55f);
            }
        }
    }

    private void heading(LinearLayout parent, String text) {
        TextView heading = label(parent, text);
        heading.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        heading.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_primary));
        if (android.os.Build.VERSION.SDK_INT >= 28) heading.setAccessibilityHeading(true);
    }

    private TextView label(String text) {
        return label(content, text);
    }

    private TextView label(LinearLayout parent, String text) {
        TextView label = new TextView(activity);
        label.setText(text);
        label.setTextColor(ContextCompat.getColor(activity, R.color.plan_b_stream_text_secondary));
        label.setTextSize(13);
        label.setPadding(dp(4), dp(6), dp(4), dp(10));
        parent.addView(label);
        return label;
    }
}
