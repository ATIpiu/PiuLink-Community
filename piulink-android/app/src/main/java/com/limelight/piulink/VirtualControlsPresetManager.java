package com.limelight.piulink;

import android.app.Activity;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.text.InputFilter;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.GridLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Space;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.R;
import com.limelight.piulink.virtualkeys.VirtualKeyItem;
import com.limelight.piulink.virtualkeys.VirtualKeyLayoutStore;
import com.limelight.utils.TouchDialog;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.List;

/**
 * Full-screen manager for virtual gamepad and virtual keys presets.
 */
public final class VirtualControlsPresetManager {
    public interface Host {
        boolean onPresetSelected(VirtualControlPresetStore.Kind kind,
                                 VirtualControlPresetStore.Preset preset);

        String captureCurrentLayoutData(VirtualControlPresetStore.Kind kind);

        void onEditLayoutRequested(VirtualControlPresetStore.Kind kind,
                                   VirtualControlPresetStore.Preset preset);

        void onImportRequested(VirtualControlPresetStore.Kind kind);

        void onExportRequested(VirtualControlPresetStore.Kind kind,
                               VirtualControlPresetStore.Preset preset);

        void onPresetChanged(VirtualControlPresetStore.Kind kind);

        void onDismissed();
    }

    private final Activity activity;
    private final VirtualControlPresetStore.Kind kind;
    private final Host host;
    private final int density;
    private FrameLayout overlay;
    private GridLayout grid;
    private ScrollView scrollView;
    private TextView currentNameView;
    private TextView deleteButton;
    private TextView exportButton;
    private View activeCard;
    private boolean showing;

    public VirtualControlsPresetManager(Activity activity,
                                        VirtualControlPresetStore.Kind kind,
                                        Host host) {
        this.activity = activity;
        this.kind = kind;
        this.host = host;
        this.density = activity.getResources().getDisplayMetrics().densityDpi;
    }

    public boolean isShowing() {
        return showing && overlay != null && overlay.getParent() != null;
    }

    public void show() {
        if (isShowing()) return;
        VirtualControlPresetStore.ensureSeeded(activity, kind);
        overlay = new FrameLayout(activity);
        overlay.setClickable(true);
        overlay.setOnClickListener(v -> { });
        GradientDrawable background = new GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                new int[]{color(R.color.plan_b_stream_l0_start), color(R.color.plan_b_stream_l0_end)});
        overlay.setBackground(background);
        overlay.setFitsSystemWindows(true);

        LinearLayout root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(20), dp(14), dp(20), dp(12));
        overlay.addView(root, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        root.addView(buildHeader(), new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        scrollView = new ScrollView(activity);
        scrollView.setFillViewport(true);
        scrollView.setClipToPadding(false);
        scrollView.setPadding(0, dp(10), 0, dp(6));
        scrollView.setVerticalScrollBarEnabled(false);

        FrameLayout scrollContent = new FrameLayout(activity);
        grid = new GridLayout(activity);
        grid.setAlignmentMode(GridLayout.ALIGN_BOUNDS);
        grid.setUseDefaultMargins(false);
        grid.setColumnCount(columnCount());
        grid.setPadding(0, dp(2), 0, dp(8));
        scrollContent.addView(grid, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        scrollView.addView(scrollContent, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        root.addView(scrollView, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
        root.addView(buildBottomBar(), new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        ViewGroup content = activity.findViewById(android.R.id.content);
        content.addView(overlay, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        showing = true;
        try {
            refresh(true);
        } catch (RuntimeException e) {
            // Never leave a half-built overlay covering the stream if preset data
            // cannot be read. The caller reports the failure.
            showing = false;
            content.removeView(overlay);
            overlay = null;
            throw e;
        }
        overlay.setAlpha(0f);
        overlay.animate().alpha(1f).setDuration(160).start();
        overlay.post(() -> {
            if (isShowing()) {
                if (activeCard != null && activeCard.getParent() != null) {
                    activeCard.requestFocus();
                } else if (overlay != null) {
                    overlay.requestFocus();
                }
            }
        });
    }

    public void dismiss() {
        if (!showing) return;
        showing = false;
        if (overlay != null) {
            overlay.animate().cancel();
            if (overlay.getParent() instanceof ViewGroup) {
                ((ViewGroup) overlay.getParent()).removeView(overlay);
            }
            overlay = null;
        }
        host.onDismissed();
    }

    /**
     * Called after an import completes so the new active preset is shown and scrolled into view.
     */
    public void onContainerChanged() {
        if (isShowing()) grid.post(() -> {
            if (isShowing()) refresh(false);
        });
    }

    public void refreshAfterImport() {
        if (isShowing()) refresh(true);
    }

    private int columnCount() {
        return 2;
    }

    private View buildHeader() {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        TextView title = new TextView(activity);
        title.setText(kind == VirtualControlPresetStore.Kind.GAMEPAD
                ? "预设方案 · 虚拟手柄" : "预设方案 · 虚拟按键");
        title.setTextColor(color(R.color.plan_b_stream_text_primary));
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 20f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        row.addView(title, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        currentNameView = new TextView(activity);
        currentNameView.setTextColor(color(R.color.plan_b_stream_text_secondary));
        currentNameView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f);
        currentNameView.setSingleLine(true);
        currentNameView.setEllipsize(android.text.TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams nameLp = new LinearLayout.LayoutParams(0,
                ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        nameLp.leftMargin = dp(10);
        row.addView(currentNameView, nameLp);

        TextView close = new TextView(activity);
        close.setText("✕");
        close.setTextColor(color(R.color.plan_b_stream_text_secondary));
        close.setTextSize(TypedValue.COMPLEX_UNIT_SP, 22f);
        close.setGravity(Gravity.CENTER);
        close.setContentDescription("关闭");
        close.setPadding(dp(10), dp(4), dp(10), dp(4));
        close.setOnClickListener(v -> dismiss());
        row.addView(close, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        return row;
    }

    private View buildBottomBar() {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(0, dp(8), 0, 0);

        TextView addButton = makeButton("＋新建预设", true, false);
        addButton.setOnClickListener(v -> showAddDialog());
        row.addView(addButton, new LinearLayout.LayoutParams(0,
                ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        deleteButton = makeButton("删除预设", false, true);
        deleteButton.setOnClickListener(v -> confirmDelete());
        LinearLayout.LayoutParams deleteLp = new LinearLayout.LayoutParams(0,
                ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        deleteLp.leftMargin = dp(8);
        row.addView(deleteButton, deleteLp);

        View divider = new View(activity);
        divider.setBackgroundColor(color(R.color.plan_b_stream_hairline));
        LinearLayout.LayoutParams dividerLp = new LinearLayout.LayoutParams(dp(1), dp(22));
        dividerLp.leftMargin = dp(10);
        dividerLp.rightMargin = dp(10);
        row.addView(divider, dividerLp);

        TextView importButton = makeButton("导入预设", false, false);
        importButton.setOnClickListener(v -> host.onImportRequested(kind));
        row.addView(importButton, new LinearLayout.LayoutParams(0,
                ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        exportButton = makeButton("导出预设", false, false);
        exportButton.setOnClickListener(v -> {
            VirtualControlPresetStore.Preset active = VirtualControlPresetStore.getActivePreset(activity, kind);
            if (active != null) host.onExportRequested(kind, active);
        });
        LinearLayout.LayoutParams exportLp = new LinearLayout.LayoutParams(0,
                ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        exportLp.leftMargin = dp(8);
        row.addView(exportButton, exportLp);
        return row;
    }

    private TextView makeButton(String text, boolean accent, boolean danger) {
        TextView button = new TextView(activity);
        button.setText(text);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        button.setGravity(Gravity.CENTER);
        button.setSingleLine(true);
        button.setPadding(dp(2), dp(9), dp(2), dp(9));
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(11));
        if (accent) {
            bg.setColor(color(R.color.plan_b_stream_accent));
            bg.setStroke(dp(1), color(R.color.plan_b_stream_accent));
            button.setTextColor(color(R.color.plan_b_stream_on_accent));
            button.setTypeface(Typeface.DEFAULT_BOLD);
        } else if (danger) {
            bg.setColor(color(R.color.plan_b_stream_danger_bg));
            bg.setStroke(dp(1), color(R.color.plan_b_stream_danger_pill_rim));
            button.setTextColor(color(R.color.plan_b_stream_danger_pill_text));
        } else {
            bg.setColor(color(R.color.plan_b_stream_control));
            bg.setStroke(dp(1), color(R.color.plan_b_stream_hairline));
            button.setTextColor(color(R.color.plan_b_stream_text_primary));
        }
        button.setBackground(bg);
        button.setClickable(true);
        button.setFocusable(true);
        return button;
    }

    private void refresh(boolean scrollToActive) {
        List<VirtualControlPresetStore.Preset> presets = VirtualControlPresetStore.getPresets(activity, kind);
        String activeId = VirtualControlPresetStore.getActivePresetId(activity, kind);
        VirtualControlPresetStore.Preset active = null;
        for (VirtualControlPresetStore.Preset preset : presets) {
            if (preset.id.equals(activeId)) {
                active = preset;
                break;
            }
        }
        currentNameView.setText(active == null ? "未选择预设" : "· " + active.name);
        boolean hasActive = active != null;
        exportButton.setEnabled(hasActive);
        exportButton.setAlpha(hasActive ? 1f : 0.4f);
        deleteButton.setEnabled(presets.size() > 1);
        deleteButton.setAlpha(presets.size() > 1 ? 1f : 0.4f);

        int columns = columnCount();
        grid.setColumnCount(columns);
        grid.removeAllViews();
        activeCard = null;
        int measuredGridWidth = grid.getWidth();
        int availableWidth = measuredGridWidth > 0
                ? measuredGridWidth
                : activity.getResources().getDisplayMetrics().widthPixels - dp(40);
        int gap = dp(10);
        int cardWidth = Math.max(dp(108), (availableWidth - gap * (columns - 1)) / columns);
        int previewHeight = previewHeightFor(cardWidth - dp(18));
        for (int i = 0; i < presets.size(); i++) {
            VirtualControlPresetStore.Preset preset = presets.get(i);
            boolean selected = preset.id.equals(activeId);
            View card = buildCard(preset, selected, cardWidth, previewHeight);
            GridLayout.LayoutParams lp = new GridLayout.LayoutParams();
            lp.width = 0;
            lp.height = ViewGroup.LayoutParams.WRAP_CONTENT;
            lp.columnSpec = GridLayout.spec(i % columns, 1, 1f);
            lp.rowSpec = GridLayout.spec(i / columns);
            lp.setMargins(i % columns == 0 ? 0 : gap, 0, 0, gap);
            grid.addView(card, lp);
            if (selected) activeCard = card;
        }
        int remainder = presets.size() % columns;
        if (remainder != 0) {
            // Keep trailing cards at the normal column width instead of letting
            // GridLayout's weight stretch them across the rest of the row.
            int lastRow = (presets.size() - 1) / columns;
            for (int col = remainder; col < columns; col++) {
                Space spacer = new Space(activity);
                GridLayout.LayoutParams spacerLp = new GridLayout.LayoutParams();
                spacerLp.width = 0;
                spacerLp.height = 1;
                spacerLp.columnSpec = GridLayout.spec(col, 1, 1f);
                spacerLp.rowSpec = GridLayout.spec(lastRow);
                grid.addView(spacer, spacerLp);
            }
        }
        if (measuredGridWidth <= 0) {
            grid.post(() -> {
                if (isShowing() && grid.getWidth() > 0 && grid.getWidth() != availableWidth) {
                    refresh(scrollToActive);
                }
            });
        }
        if (scrollToActive && activeCard != null) {
            final View target = activeCard;
            scrollView.post(() -> {
                if (isShowing() && target.getParent() != null) {
                    scrollView.smoothScrollTo(0, Math.max(0, target.getTop() - dp(6)));
                }
            });
        }
    }

    private int previewHeightFor(int previewWidth) {
        float aspectRatio = screenAspectRatio();
        int naturalHeight = Math.round(previewWidth / aspectRatio);
        return Math.max(dp(84), Math.min(dp(190), naturalHeight));
    }

    private float screenAspectRatio() {
        View stage = activity.findViewById(R.id.streamVideoStage);
        if (stage != null && stage.getWidth() > 0 && stage.getHeight() > 0) {
            return (float) stage.getWidth() / stage.getHeight();
        }
        DisplayMetrics metrics = activity.getResources().getDisplayMetrics();
        return (float) metrics.widthPixels / metrics.heightPixels;
    }

    private View buildCard(VirtualControlPresetStore.Preset preset, boolean selected,
                           int cardWidth, int previewHeight) {
        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(9), dp(9), dp(9), dp(8));
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(16));
        if (selected) {
            bg.setColor(color(R.color.plan_b_stream_display_card_active));
            bg.setStroke(Math.max(1, dp(1)), color(R.color.plan_b_stream_accent));
        } else {
            bg.setColor(color(R.color.plan_b_stream_bento_card));
            bg.setStroke(Math.max(1, dp(1)), color(R.color.plan_b_stream_bento_rim));
        }
        card.setBackground(bg);
        card.setClickable(true);
        card.setFocusable(true);
        card.setContentDescription(preset.name + (selected ? "，使用中" : "，点击使用"));

        LayoutPreviewView preview = new LayoutPreviewView(activity, kind, preset.data);
        preview.setSelected(selected);
        card.addView(preview, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, previewHeight));

        LinearLayout nameRow = new LinearLayout(activity);
        nameRow.setOrientation(LinearLayout.HORIZONTAL);
        nameRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams nameRowLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        nameRowLp.topMargin = dp(8);
        card.addView(nameRow, nameRowLp);

        TextView name = new TextView(activity);
        name.setText(preset.name);
        name.setTextColor(color(R.color.plan_b_stream_text_primary));
        name.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        name.setTypeface(Typeface.DEFAULT_BOLD);
        name.setSingleLine(true);
        name.setEllipsize(android.text.TextUtils.TruncateAt.END);
        nameRow.addView(name, new LinearLayout.LayoutParams(0,
                ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView rename = makeCardActionButton("重命名", false);
        rename.setOnClickListener(v -> showRenameDialog(preset));
        LinearLayout.LayoutParams renameLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        renameLp.leftMargin = dp(3);
        nameRow.addView(rename, renameLp);

        TextView edit = makeCardActionButton("编辑布局", true);
        edit.setOnClickListener(v -> requestEditLayout(preset));
        LinearLayout.LayoutParams editLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        editLp.leftMargin = dp(3);
        nameRow.addView(edit, editLp);

        card.setOnClickListener(v -> {
            boolean applied = host.onPresetSelected(kind, preset);
            if (applied) {
                Toast.makeText(activity, "已应用预设「" + preset.name + "」", Toast.LENGTH_SHORT).show();
                refresh(false);
            }
        });
        return card;
    }

    private TextView makeCardActionButton(String text, boolean accent) {
        TextView button = makeButton(text, accent, false);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f);
        button.setPadding(dp(4), dp(5), dp(4), dp(5));
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setIncludeFontPadding(false);
        return button;
    }

    private void requestEditLayout(VirtualControlPresetStore.Preset preset) {
        if (preset == null) return;
        String activeId = VirtualControlPresetStore.getActivePresetId(activity, kind);
        if (!preset.id.equals(activeId)) {
            if (!host.onPresetSelected(kind, preset)) {
                Toast.makeText(activity, "无法切换预设", Toast.LENGTH_SHORT).show();
                return;
            }
        }
        dismiss();
        host.onEditLayoutRequested(kind, preset);
    }

    private void showAddDialog() {
        final String snapshot = host.captureCurrentLayoutData(kind);
        if (snapshot == null) {
            Toast.makeText(activity, kind == VirtualControlPresetStore.Kind.GAMEPAD
                    ? "虚拟手柄尚未初始化" : "虚拟按键尚未初始化", Toast.LENGTH_SHORT).show();
            return;
        }
        final EditText input = createPresetNameInput("预设名称", null);
        final android.app.AlertDialog dialog = new TouchDialog(activity)
                .setTitle("新建预设")
                .setView(wrapPresetNameInput(input))
                .setPositiveButton("保存", null)
                .setNegativeButton(android.R.string.cancel, null)
                .show();
        dialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            String error = VirtualControlPresetStore.validateName(activity, kind,
                    input.getText().toString());
            if (error != null) {
                input.setError(error);
                return;
            }
            try {
                VirtualControlPresetStore.Preset preset = VirtualControlPresetStore.addPreset(
                        activity, kind, input.getText().toString(), snapshot);
                host.onPresetChanged(kind);
                Toast.makeText(activity, "已新增预设「" + preset.name + "」", Toast.LENGTH_SHORT).show();
                dialog.dismiss();
                refresh(true);
            } catch (JSONException e) {
                String message = e.getMessage();
                input.setError((message == null || message.isEmpty()) ? "保存预设失败" : message);
            }
        });
    }

    private void showRenameDialog(VirtualControlPresetStore.Preset preset) {
        if (preset == null) return;
        final String presetId = preset.id;
        final EditText input = createPresetNameInput(null, preset.name);
        final android.app.AlertDialog dialog = new TouchDialog(activity)
                .setTitle("重命名预设")
                .setView(wrapPresetNameInput(input))
                .setPositiveButton("保存", null)
                .setNegativeButton(android.R.string.cancel, null)
                .show();
        dialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            String error = VirtualControlPresetStore.validateName(activity, kind,
                    input.getText().toString(), presetId);
            if (error != null) {
                input.setError(error);
                return;
            }
            try {
                if (VirtualControlPresetStore.renamePreset(activity, kind, presetId,
                        input.getText().toString())) {
                    host.onPresetChanged(kind);
                    dialog.dismiss();
                    refresh(false);
                }
            } catch (JSONException e) {
                String message = e.getMessage();
                input.setError((message == null || message.isEmpty()) ? "重命名失败" : message);
            }
        });
    }

    private void confirmDelete() {
        final VirtualControlPresetStore.Preset active =
                VirtualControlPresetStore.getActivePreset(activity, kind);
        if (active == null) return;
        if (VirtualControlPresetStore.getPresets(activity, kind).size() <= 1) {
            Toast.makeText(activity, "至少保留一个预设", Toast.LENGTH_SHORT).show();
            return;
        }
        new TouchDialog(activity)
                .setTitle("删除预设")
                .setMessage("确定删除预设「" + active.name + "」吗？")
                .setPositiveButton("删除", (dialog, which) -> {
                    if (!VirtualControlPresetStore.deletePreset(activity, kind, active.id)) return;
                    VirtualControlPresetStore.Preset next =
                            VirtualControlPresetStore.getActivePreset(activity, kind);
                    if (next != null) {
                        host.onPresetSelected(kind, next);
                    }
                    host.onPresetChanged(kind);
                    Toast.makeText(activity, "已删除预设「" + active.name + "」", Toast.LENGTH_SHORT).show();
                    refresh(true);
                })
                .setNegativeButton(android.R.string.cancel, null)
                .show();
    }

    private EditText createPresetNameInput(String hint, String initial) {
        EditText input = new EditText(activity);
        input.setSingleLine(true);
        input.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        input.setPadding(dp(14), dp(10), dp(14), dp(10));
        if (hint != null) input.setHint(hint);
        input.setText(initial != null ? initial : "");
        input.setSelection(input.getText().length());
        input.setFilters(new InputFilter[]{
                new InputFilter.LengthFilter(VirtualControlPresetStore.MAX_NAME_LENGTH)});
        return input;
    }

    private View wrapPresetNameInput(EditText input) {
        FrameLayout wrapper = new FrameLayout(activity);
        int padH = dp(22);
        wrapper.setPadding(padH, dp(8), padH, 0);
        wrapper.addView(input, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        return wrapper;
    }

    private int dp(int value) {
        return Math.round(value * activity.getResources().getDisplayMetrics().density);
    }

    private int color(int resourceId) {
        return activity.getColor(resourceId);
    }

    /**
     * Compact schematic preview: key positions are percentages; gamepad boxes are
     * normalized against their own bounding extent.
     */
    private final class LayoutPreviewView extends View {
        private final VirtualControlPresetStore.Kind previewKind;
        private final String data;
        private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint textPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF rect = new RectF();
        private final RectF screenRect = new RectF();
        private float screenWidthPx;
        private float screenHeightPx;

        LayoutPreviewView(android.content.Context context,
                          VirtualControlPresetStore.Kind kind, String data) {
            super(context);
            this.previewKind = kind;
            this.data = data;
            setBackground(previewBackground());
            fillPaint.setStyle(Paint.Style.FILL);
            strokePaint.setStyle(Paint.Style.STROKE);
            strokePaint.setStrokeWidth(Math.max(1f, dpFloat(0.8f)));
            textPaint.setTextAlign(Paint.Align.CENTER);
            textPaint.setTypeface(Typeface.DEFAULT_BOLD);
        }

        private GradientDrawable previewBackground() {
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(dp(11));
            bg.setColor(Color.parseColor("#0A1216"));
            bg.setStroke(Math.max(1, dp(1)), color(R.color.plan_b_stream_hairline));
            return bg;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            int width = getWidth();
            int height = getHeight();
            if (width <= 0 || height <= 0) return;
            int accent = color(R.color.plan_b_stream_accent);
            int fill = isSelected() ? (accent & 0x00FFFFFF) | 0x55000000 : (accent & 0x00FFFFFF) | 0x3D000000;
            fillPaint.setColor(fill);
            strokePaint.setColor((accent & 0x00FFFFFF) | 0x99000000);
            textPaint.setColor(color(R.color.plan_b_stream_text_primary));
            if (previewKind == VirtualControlPresetStore.Kind.GAMEPAD) {
                drawGamepad(canvas, width, height);
            } else {
                drawKeys(canvas, width, height);
            }
        }

        private void drawGamepad(Canvas canvas, int width, int height) {
            if (!computeScreenRect(width, height)) return;
            try {
                JSONArray array = new JSONArray(data);
                float scale = screenRect.width() / screenWidthPx;
                for (int i = 0; i < array.length(); i++) {
                    JSONObject entry = array.optJSONObject(i);
                    if (entry == null) continue;
                    int id = entry.optInt("id");
                    int[] box = com.limelight.binding.input.virtual_controller.VirtualControllerLayoutSnapshot
                            .restoreBox(entry, Math.round(screenWidthPx), Math.round(screenHeightPx));
                    float left = screenRect.left + box[0] * scale;
                    float top = screenRect.top + box[1] * scale;
                    float w = box[2] * scale;
                    float h = box[3] * scale;
                    rect.set(left, top, left + w, top + h);
                    float radius = Math.min(w, h) * 0.36f;
                    canvas.drawRoundRect(rect, radius, radius, fillPaint);
                    canvas.drawRoundRect(rect, radius, radius, strokePaint);
                    drawCenteredLabel(canvas, gamepadLabel(id), rect, dpFloat(9f));
                }
            } catch (JSONException ignored) {
            }
        }

        private String gamepadLabel(int id) {
            switch (id) {
                case 1: return "D";
                case 2: return "LT";
                case 3: return "RT";
                case 4: return "LB";
                case 5: return "RB";
                case 6: return "A";
                case 7: return "B";
                case 8: return "X";
                case 9: return "Y";
                case 10: return "Bk";
                case 11: return "St";
                case 12: return "L";
                case 13: return "R";
                case 14: return "L3";
                case 15: return "R3";
                case 16: return "G";
                default: return "";
            }
        }

        private void drawKeys(Canvas canvas, int width, int height) {
            if (!computeScreenRect(width, height)) return;
            try {
                List<VirtualKeyItem> items = VirtualKeyLayoutStore.parseLayoutSnapshot(data);
                float density = activity.getResources().getDisplayMetrics().density;
                float scale = screenRect.width() / screenWidthPx;
                int savedFill = fillPaint.getColor();
                int savedStroke = strokePaint.getColor();
                // Draw camera look pads first so right-side buttons render cleanly on top in previews.
                for (VirtualKeyItem item : items) {
                    if (item == null || !item.isCameraPad()) continue;
                    float w = item.widthPercent * screenRect.width();
                    float h = item.heightPercent * screenRect.height();
                    float cx = screenRect.left + item.xPercent * screenRect.width();
                    float cy = screenRect.top + item.yPercent * screenRect.height();
                    float left = Math.max(screenRect.left, Math.min(screenRect.right - w, cx - w * 0.5f));
                    float top = Math.max(screenRect.top, Math.min(screenRect.bottom - h, cy - h * 0.5f));
                    rect.set(left, top, left + w, top + h);
                    fillPaint.setColor(0x2838BDF8);
                    strokePaint.setColor(0xAA38BDF8);
                    float corner = dpFloat(6f);
                    canvas.drawRoundRect(rect, corner, corner, fillPaint);
                    canvas.drawRoundRect(rect, corner, corner, strokePaint);
                    RectF labelBox = new RectF(rect.left, rect.top + dpFloat(4f), rect.right, rect.top + dpFloat(18f));
                    drawCenteredLabel(canvas, item.label == null || item.label.isEmpty() ? "视角区" : item.label,
                            labelBox, dpFloat(8f));
                }
                fillPaint.setColor(savedFill);
                strokePaint.setColor(savedStroke);
                for (VirtualKeyItem item : items) {
                    if (item == null || item.isCameraPad()) continue;
                    float centerX = screenRect.left + item.xPercent * screenRect.width();
                    float centerY = screenRect.top + item.yPercent * screenRect.height();
                    float radius = item.sizeDp * density * 0.5f * scale;
                    rect.set(centerX - radius, centerY - radius, centerX + radius, centerY + radius);
                    canvas.drawRoundRect(rect, radius, radius, fillPaint);
                    canvas.drawRoundRect(rect, radius, radius, strokePaint);
                    drawCenteredLabel(canvas, item.label == null ? "" : item.label,
                            rect, dpFloat(8f));
                }
            } catch (JSONException ignored) {
            }
        }

        private boolean computeScreenRect(int width, int height) {
            View stage = activity.findViewById(R.id.streamVideoStage);
            if (stage != null && stage.getWidth() > 0 && stage.getHeight() > 0) {
                screenWidthPx = stage.getWidth();
                screenHeightPx = stage.getHeight();
            } else {
                DisplayMetrics metrics = activity.getResources().getDisplayMetrics();
                screenWidthPx = metrics.widthPixels;
                screenHeightPx = metrics.heightPixels;
            }
            if (screenWidthPx <= 0 || screenHeightPx <= 0) return false;
            float scale = Math.min(width / screenWidthPx, height / screenHeightPx);
            float shownWidth = screenWidthPx * scale;
            float shownHeight = screenHeightPx * scale;
            float left = (width - shownWidth) / 2f;
            float top = (height - shownHeight) / 2f;
            screenRect.set(left, top, left + shownWidth, top + shownHeight);
            return true;
        }

        private void drawCenteredLabel(Canvas canvas, String label, RectF box, float baseSize) {
            if (label == null || label.isEmpty()) return;
            float maxWidth = Math.max(1f, box.width() - dpFloat(2f));
            float textSize = Math.min(baseSize, box.height() * 0.52f);
            textPaint.setTextSize(textSize);
            String shown = label;
            while (shown.length() > 1 && textPaint.measureText(shown) > maxWidth) {
                if (textSize > dpFloat(5.5f)) {
                    textSize = Math.max(dpFloat(5.5f), textSize * 0.9f);
                    textPaint.setTextSize(textSize);
                } else {
                    shown = shown.substring(0, shown.length() - 1);
                }
            }
            float baseline = box.centerY() - (textPaint.descent() + textPaint.ascent()) / 2f;
            canvas.drawText(shown, box.centerX(), baseline, textPaint);
        }

        private float dpFloat(float value) {
            return value * activity.getResources().getDisplayMetrics().density;
        }
    }
}
