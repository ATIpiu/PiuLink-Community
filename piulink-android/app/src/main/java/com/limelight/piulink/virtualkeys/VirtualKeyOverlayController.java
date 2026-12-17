package com.limelight.piulink.virtualkeys;

import android.app.Activity;
import android.app.AlertDialog;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.text.InputFilter;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.R;
import com.limelight.utils.TouchDialog;

import java.util.ArrayList;
import java.util.List;

/**
 * Owns the UU-style on-screen virtual keys overlay, edit toolbar, add/resize/opacity/reset
 * controls, and clean input release across Android lifecycle transitions.
 */
public final class VirtualKeyOverlayController {
    private static final int[] OPACITY_STEPS = {100, 85, 70, 55, 40, 25};

    private final Activity activity;
    private final FrameLayout container;
    private final VirtualKeyInputDispatcher dispatcher;
    private final List<VirtualKeyItem> items = new ArrayList<>();
    private final List<View> controlViews = new ArrayList<>();

    private boolean enabled;
    private boolean hiddenForSystem;
    private boolean editMode;
    private int opacity;
    private String selectedId;

    private HorizontalScrollView editToolbarWrapper;
    private AlertDialog activeWheelDialog;
    private TextView opacityButton;
    private TextView biggerButton;
    private TextView smallerButton;
    private TextView deleteButton;
    private TextView renameButton;
    private TextView configButton;

    public VirtualKeyOverlayController(Activity activity, FrameLayout container, VirtualKeyInputDispatcher.Sink sink) {
        this.activity = activity;
        this.container = container;
        this.dispatcher = new VirtualKeyInputDispatcher(sink);
        this.enabled = VirtualKeyLayoutStore.isEnabled(activity);
        this.opacity = VirtualKeyLayoutStore.getOpacity(activity);
        this.items.addAll(VirtualKeyLayoutStore.loadLayout(activity));

        container.addOnLayoutChangeListener((v, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if ((right - left) != (oldRight - oldLeft) || (bottom - top) != (oldBottom - oldTop)) {
                repositionAll();
            }
        });

        rebuildViews();
        syncVisibility();
    }

    public boolean isEnabled() {
        return enabled;
    }

    public boolean isEditMode() {
        return editMode;
    }

    public void setEnabled(boolean enabled) {
        if (this.enabled == enabled) {
            return;
        }
        this.enabled = enabled;
        VirtualKeyLayoutStore.setEnabled(activity, enabled);
        if (!enabled) {
            if (editMode) {
                setEditMode(false);
            }
            releaseAllInputs();
        }
        syncVisibility();
    }

    public void setHiddenForSystem(boolean hidden) {
        if (this.hiddenForSystem == hidden) {
            return;
        }
        this.hiddenForSystem = hidden;
        if (hidden) {
            releaseAllInputs();
        }
        syncVisibility();
    }

    public void setEditMode(boolean editMode) {
        if (this.editMode == editMode) {
            return;
        }
        if (editMode && !enabled) {
            enabled = true;
            VirtualKeyLayoutStore.setEnabled(activity, true);
        }
        this.editMode = editMode;
        releaseAllInputs();
        if (!editMode) {
            selectedId = null;
            VirtualKeyLayoutStore.saveLayout(activity, items);
        } else if (selectedId == null && !items.isEmpty()) {
            selectedId = items.get(0).id;
        }
        for (View view : controlViews) {
            if (view instanceof VirtualCustomWheelView) {
                VirtualCustomWheelView wheel = (VirtualCustomWheelView) view;
                wheel.setEditMode(editMode);
                wheel.setSelectedInEdit(editMode && wheel.getItem().id.equals(selectedId));
            } else if (view instanceof VirtualWheelView) {
                VirtualWheelView wheel = (VirtualWheelView) view;
                wheel.setEditMode(editMode);
                wheel.setSelectedInEdit(editMode && wheel.getItem().id.equals(selectedId));
            } else if (view instanceof VirtualKeyButtonView) {
                VirtualKeyButtonView btn = (VirtualKeyButtonView) view;
                btn.setEditMode(editMode);
                btn.setSelectedInEdit(editMode && btn.getItem().id.equals(selectedId));
            }
        }
        ensureEditToolbar();
        if (editToolbarWrapper != null) {
            editToolbarWrapper.setVisibility(editMode ? View.VISIBLE : View.GONE);
        }
        updateToolbarButtons();
        syncVisibility();
        if (editMode) {
            Toast.makeText(activity, R.string.vk_edit_hint, Toast.LENGTH_SHORT).show();
        }
    }

    public void releaseAllInputs() {
        for (View view : controlViews) {
            if (view instanceof VirtualCustomWheelView) {
                ((VirtualCustomWheelView) view).releaseActiveInput();
            } else if (view instanceof VirtualWheelView) {
                ((VirtualWheelView) view).releaseActiveDirections();
            } else if (view instanceof VirtualKeyButtonView) {
                ((VirtualKeyButtonView) view).releaseActiveInput();
            }
        }
        dispatcher.releaseAll();
    }

    private void syncVisibility() {
        boolean visible = enabled && !hiddenForSystem;
        container.setVisibility(visible ? View.VISIBLE : View.GONE);
    }

    private void rebuildViews() {
        releaseAllInputs();
        for (View view : controlViews) {
            container.removeView(view);
        }
        controlViews.clear();

        float alpha = opacity / 100f;
        for (VirtualKeyItem item : items) {
            View child;
            if (item.isCustomWheel()) {
                VirtualCustomWheelView wheel = new VirtualCustomWheelView(activity, item, dispatcher);
                wheel.setEditMode(editMode);
                wheel.setSelectedInEdit(editMode && item.id.equals(selectedId));
                wheel.setEditListener(new VirtualCustomWheelView.EditListener() {
                    @Override public void onSelected(VirtualKeyItem target) { selectItem(target); }
                    @Override public void onDragged(VirtualKeyItem target, float nx, float ny) { moveItem(target, nx, ny); }
                });
                child = wheel;
            } else if (item.isWheel()) {
                VirtualWheelView wheel = new VirtualWheelView(activity, item, dispatcher);
                wheel.setEditMode(editMode);
                wheel.setSelectedInEdit(editMode && item.id.equals(selectedId));
                wheel.setEditListener(new VirtualWheelView.EditListener() {
                    @Override public void onSelected(VirtualKeyItem target) { selectItem(target); }
                    @Override public void onDragged(VirtualKeyItem target, float nx, float ny) { moveItem(target, nx, ny); }
                });
                child = wheel;
            } else {
                VirtualKeyButtonView btn = new VirtualKeyButtonView(activity, item, dispatcher);
                btn.setEditMode(editMode);
                btn.setSelectedInEdit(editMode && item.id.equals(selectedId));
                btn.setEditListener(new VirtualKeyButtonView.EditListener() {
                    @Override public void onSelected(VirtualKeyItem target) { selectItem(target); }
                    @Override public void onDragged(VirtualKeyItem target, float nx, float ny) { moveItem(target, nx, ny); }
                });
                child = btn;
            }
            child.setAlpha(alpha);
            int sizePx = dp(item.sizeDp);
            FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(sizePx, sizePx);
            lp.gravity = Gravity.TOP | Gravity.START;
            controlViews.add(child);
            container.addView(child, lp);
        }

        if (editToolbarWrapper != null) {
            editToolbarWrapper.bringToFront();
        }
        repositionAll();
        updateToolbarButtons();
    }

    private void repositionAll() {
        int cw = container.getWidth();
        int ch = container.getHeight();
        if (cw <= 0 || ch <= 0) {
            return;
        }
        for (View view : controlViews) {
            VirtualKeyItem item = itemOf(view);
            if (item == null) continue;
            int sizePx = dp(item.sizeDp);
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) view.getLayoutParams();
            lp.width = sizePx;
            lp.height = sizePx;
            int left = Math.round(item.xPercent * cw - sizePx * 0.5f);
            int top = Math.round(item.yPercent * ch - sizePx * 0.5f);
            lp.leftMargin = Math.max(0, Math.min(Math.max(0, cw - sizePx), left));
            lp.topMargin = Math.max(0, Math.min(Math.max(0, ch - sizePx), top));
            view.setLayoutParams(lp);
        }
    }

    private void selectItem(VirtualKeyItem item) {
        selectedId = item.id;
        for (View view : controlViews) {
            VirtualKeyItem vItem = itemOf(view);
            boolean isSelected = vItem != null && vItem.id.equals(selectedId);
            if (view instanceof VirtualCustomWheelView) {
                ((VirtualCustomWheelView) view).setSelectedInEdit(isSelected);
            } else if (view instanceof VirtualWheelView) {
                ((VirtualWheelView) view).setSelectedInEdit(isSelected);
            } else if (view instanceof VirtualKeyButtonView) {
                ((VirtualKeyButtonView) view).setSelectedInEdit(isSelected);
            }
        }
        updateToolbarButtons();
    }

    private void moveItem(VirtualKeyItem item, float nextXPercent, float nextYPercent) {
        item.setPositionPercent(nextXPercent, nextYPercent);
        View view = viewFor(item.id);
        if (view != null) {
            int cw = container.getWidth();
            int ch = container.getHeight();
            if (cw > 0 && ch > 0) {
                int sizePx = dp(item.sizeDp);
                FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) view.getLayoutParams();
                int left = Math.round(item.xPercent * cw - sizePx * 0.5f);
                int top = Math.round(item.yPercent * ch - sizePx * 0.5f);
                lp.leftMargin = Math.max(0, Math.min(Math.max(0, cw - sizePx), left));
                lp.topMargin = Math.max(0, Math.min(Math.max(0, ch - sizePx), top));
                view.setLayoutParams(lp);
            }
        }
    }

    private VirtualKeyItem findSelectedItem() {
        if (selectedId == null) return null;
        for (VirtualKeyItem item : items) {
            if (item.id.equals(selectedId)) {
                return item;
            }
        }
        return null;
    }

    private View viewFor(String id) {
        for (View view : controlViews) {
            VirtualKeyItem item = itemOf(view);
            if (item != null && item.id.equals(id)) {
                return view;
            }
        }
        return null;
    }

    private static VirtualKeyItem itemOf(View view) {
        if (view instanceof VirtualCustomWheelView) return ((VirtualCustomWheelView) view).getItem();
        if (view instanceof VirtualWheelView) return ((VirtualWheelView) view).getItem();
        if (view instanceof VirtualKeyButtonView) return ((VirtualKeyButtonView) view).getItem();
        return null;
    }

    private void ensureEditToolbar() {
        if (editToolbarWrapper != null) return;

        editToolbarWrapper = new HorizontalScrollView(activity);
        editToolbarWrapper.setHorizontalScrollBarEnabled(false);
        editToolbarWrapper.setOverScrollMode(View.OVER_SCROLL_NEVER);
        editToolbarWrapper.setElevation(dp(12));

        LinearLayout bar = new LinearLayout(activity);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setPadding(dp(8), dp(6), dp(8), dp(6));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xE0181B22);
        bg.setCornerRadius(dp(22));
        bg.setStroke(dp(1), 0x44FFFFFF);
        bar.setBackground(bg);

        bar.addView(toolbarBtn(activity.getString(R.string.vk_toolbar_add), false, v -> showAddCategoryDialog()));
        biggerButton = toolbarBtn(activity.getString(R.string.vk_toolbar_bigger), false, v -> adjustSelectedSize(8f));
        bar.addView(biggerButton);
        smallerButton = toolbarBtn(activity.getString(R.string.vk_toolbar_smaller), false, v -> adjustSelectedSize(-8f));
        bar.addView(smallerButton);
        renameButton = toolbarBtn(activity.getString(R.string.vk_toolbar_rename), false, v -> renameSelected());
        bar.addView(renameButton);
        configButton = toolbarBtn(activity.getString(R.string.vk_toolbar_config), false, v -> configureSelectedWheel());
        bar.addView(configButton);
        opacityButton = toolbarBtn(activity.getString(R.string.vk_toolbar_opacity, opacity), false, v -> cycleOpacity());
        bar.addView(opacityButton);
        deleteButton = toolbarBtn(activity.getString(R.string.vk_toolbar_delete), false, v -> deleteSelected());
        bar.addView(deleteButton);
        bar.addView(toolbarBtn(activity.getString(R.string.vk_toolbar_reset), false, v -> confirmReset()));
        bar.addView(toolbarBtn(activity.getString(R.string.vk_toolbar_done), true, v -> setEditMode(false)));

        editToolbarWrapper.addView(bar, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        lp.topMargin = dp(10);
        lp.leftMargin = dp(12);
        lp.rightMargin = dp(12);
        editToolbarWrapper.setVisibility(View.GONE);
        container.addView(editToolbarWrapper, lp);
    }

    private TextView toolbarBtn(String label, boolean primary, View.OnClickListener click) {
        TextView btn = new TextView(activity);
        btn.setText(label);
        btn.setTextSize(13f);
        btn.setTypeface(Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD));
        btn.setTextColor(primary ? 0xFF14161B : Color.WHITE);
        btn.setPadding(dp(12), dp(7), dp(12), dp(7));
        btn.setGravity(Gravity.CENTER);
        btn.setClickable(true);
        btn.setFocusable(false);

        GradientDrawable chip = new GradientDrawable();
        chip.setColor(primary ? 0xFFEBE8E2 : 0x26FFFFFF);
        chip.setCornerRadius(dp(16));
        btn.setBackground(chip);

        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.leftMargin = dp(4);
        lp.rightMargin = dp(4);
        btn.setLayoutParams(lp);
        btn.setOnClickListener(click);
        return btn;
    }

    private void updateToolbarButtons() {
        VirtualKeyItem selected = findSelectedItem();
        boolean hasSelection = selected != null;
        float alpha = hasSelection ? 1.0f : 0.45f;
        if (biggerButton != null) biggerButton.setAlpha(alpha);
        if (smallerButton != null) smallerButton.setAlpha(alpha);
        if (deleteButton != null) deleteButton.setAlpha(alpha);
        if (renameButton != null) renameButton.setAlpha(alpha);
        if (configButton != null) {
            configButton.setVisibility(selected != null && selected.isCustomWheel() ? View.VISIBLE : View.GONE);
        }
        if (opacityButton != null) {
            opacityButton.setText(activity.getString(R.string.vk_toolbar_opacity, opacity));
        }
    }

    private void adjustSelectedSize(float deltaDp) {
        VirtualKeyItem item = findSelectedItem();
        if (item == null) {
            Toast.makeText(activity, R.string.vk_select_key_first, Toast.LENGTH_SHORT).show();
            return;
        }
        item.setSizeDp(item.sizeDp + deltaDp);
        repositionAll();
        VirtualKeyLayoutStore.saveLayout(activity, items);
    }

    private void cycleOpacity() {
        int next = OPACITY_STEPS[0];
        for (int i = 0; i < OPACITY_STEPS.length; i++) {
            if (opacity >= OPACITY_STEPS[i]) {
                next = OPACITY_STEPS[(i + 1) % OPACITY_STEPS.length];
                break;
            }
        }
        opacity = VirtualKeyLayoutStore.clampOpacity(next);
        VirtualKeyLayoutStore.setOpacity(activity, opacity);
        float alpha = opacity / 100f;
        for (View view : controlViews) {
            view.setAlpha(alpha);
        }
        updateToolbarButtons();
    }

    private void deleteSelected() {
        VirtualKeyItem item = findSelectedItem();
        if (item == null) {
            Toast.makeText(activity, R.string.vk_select_key_first, Toast.LENGTH_SHORT).show();
            return;
        }
        items.remove(item);
        selectedId = items.isEmpty() ? null : items.get(0).id;
        VirtualKeyLayoutStore.saveLayout(activity, items);
        rebuildViews();
    }

    private void confirmReset() {
        new TouchDialog(activity)
                .setTitle(R.string.vk_reset_confirm_title)
                .setMessage(R.string.vk_reset_confirm_message)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.vk_reset_confirm_positive, (d, which) -> {
                    items.clear();
                    items.addAll(VirtualKeyLayoutStore.resetLayout(activity));
                    selectedId = items.isEmpty() ? null : items.get(0).id;
                    rebuildViews();
                })
                .show();
    }

    private void renameSelected() {
        VirtualKeyItem item = findSelectedItem();
        if (item == null) {
            Toast.makeText(activity, R.string.vk_select_key_first, Toast.LENGTH_SHORT).show();
            return;
        }
        EditText input = createNameInput(item.label);
        AlertDialog.Builder builder = new TouchDialog(activity).setTitle(R.string.vk_rename_title);
        builder.setView(wrapDialogInput(input));
        builder.setNegativeButton(android.R.string.cancel, null);
        builder.setPositiveButton(android.R.string.ok, (d, which) -> {
            item.label = input.getText().toString().trim();
            VirtualKeyLayoutStore.saveLayout(activity, items);
            rebuildViews();
        });
        builder.show();
    }

    private void configureSelectedWheel() {
        VirtualKeyItem item = findSelectedItem();
        if (item == null) {
            Toast.makeText(activity, R.string.vk_select_key_first, Toast.LENGTH_SHORT).show();
            return;
        }
        if (!item.isCustomWheel()) {
            return;
        }
        configureWheelDialog(item);
    }

    private void configureWheelDialog(VirtualKeyItem item) {
        if (item == null || !item.isCustomWheel()) return;
        if (activeWheelDialog != null) {
            activeWheelDialog.dismiss();
            activeWheelDialog = null;
        }
        String[] dirNames = activity.getResources().getStringArray(R.array.vk_direction_names);
        String notSet = activity.getString(R.string.vk_config_not_set);
        int textColor = resolveThemeColor(android.R.attr.textColorPrimary, 0xFFF0F4FA);

        LinearLayout content = new LinearLayout(activity);
        content.setOrientation(LinearLayout.VERTICAL);
        content.setPadding(dp(8), 0, dp(8), dp(4));

        for (int i = 0; i < VirtualKeyItem.WHEEL_SLOT_COUNT; i++) {
            final int direction = i;
            VirtualKeySlot slot = item.getWheelSlot(i);
            String value = (slot != null && !slot.isEmpty() && slot.label != null && !slot.label.trim().isEmpty())
                    ? slot.label : notSet;
            TextView row = new TextView(activity);
            row.setText(dirNames[i] + "：" + value);
            row.setTextSize(16f);
            row.setTextColor(textColor);
            row.setGravity(Gravity.CENTER_VERTICAL);
            row.setPadding(dp(12), dp(12), dp(12), dp(12));
            android.graphics.drawable.Drawable rowBg = resolveThemeDrawable(android.R.attr.selectableItemBackground);
            if (rowBg != null) {
                android.graphics.drawable.Drawable.ConstantState state = rowBg.getConstantState();
                row.setBackground(state != null ? state.newDrawable(activity.getResources()) : rowBg);
            }
            row.setClickable(true);
            row.setOnClickListener(v -> {
                if (activeWheelDialog != null) {
                    activeWheelDialog.dismiss();
                    activeWheelDialog = null;
                }
                showWheelDirectionDialog(item, direction, dirNames[direction]);
            });
            content.addView(row, new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }

        View divider = new View(activity);
        divider.setBackgroundColor(0x33FFFFFF);
        LinearLayout.LayoutParams dividerLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, dp(1)));
        dividerLp.setMargins(dp(12), dp(4), dp(12), dp(4));
        content.addView(divider, dividerLp);

        LinearLayout footer = new LinearLayout(activity);
        footer.setOrientation(LinearLayout.HORIZONTAL);
        footer.setGravity(Gravity.CENTER_VERTICAL);
        footer.setPadding(dp(12), dp(2), dp(12), dp(2));

        android.widget.Switch toggle = new android.widget.Switch(activity);
        toggle.setText(R.string.vk_config_hold_release);
        toggle.setTextSize(14f);
        toggle.setTextColor(textColor);
        toggle.setChecked(item.holdUntilRelease);
        toggle.setOnCheckedChangeListener((buttonView, isChecked) -> {
            item.holdUntilRelease = isChecked;
            VirtualKeyLayoutStore.saveLayout(activity, items);
        });
        footer.addView(toggle, new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        content.addView(footer, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        android.widget.ScrollView scroll = new android.widget.ScrollView(activity);
        scroll.setFillViewport(true);
        scroll.addView(content, new android.widget.ScrollView.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        AlertDialog.Builder builder = new TouchDialog(activity).setTitle(R.string.vk_config_wheel_title);
        builder.setView(scroll);
        AlertDialog dialog = builder.create();
        activeWheelDialog = dialog;
        dialog.setOnDismissListener(d -> {
            if (activeWheelDialog == dialog) activeWheelDialog = null;
        });
        dialog.show();
    }

    private int resolveThemeColor(int attr, int fallback) {
        android.util.TypedValue tv = new android.util.TypedValue();
        if (activity.getTheme().resolveAttribute(attr, tv, true)) {
            if (tv.type >= android.util.TypedValue.TYPE_FIRST_COLOR_INT
                    && tv.type <= android.util.TypedValue.TYPE_LAST_COLOR_INT) {
                return tv.data;
            }
            if (tv.resourceId != 0) {
                return androidx.core.content.ContextCompat.getColor(activity, tv.resourceId);
            }
        }
        return fallback;
    }

    private android.graphics.drawable.Drawable resolveThemeDrawable(int attr) {
        android.util.TypedValue tv = new android.util.TypedValue();
        if (activity.getTheme().resolveAttribute(attr, tv, true) && tv.resourceId != 0) {
            return androidx.core.content.ContextCompat.getDrawable(activity, tv.resourceId);
        }
        return null;
    }

    private void showWheelDirectionDialog(VirtualKeyItem item, int direction, String dirName) {
        VirtualKeySlot slot = item.getWheelSlot(direction);
        boolean configured = slot != null && !slot.isEmpty();
        List<String> actions = new ArrayList<>();
        actions.add(activity.getString(R.string.vk_config_single_key));
        actions.add(activity.getString(R.string.vk_config_combo_key));
        if (configured) {
            actions.add(activity.getString(R.string.vk_config_rename));
            actions.add(activity.getString(R.string.vk_config_clear));
        }
        String[] actionLabels = actions.toArray(new String[0]);
        AlertDialog.Builder builder = new TouchDialog(activity).setTitle(dirName);
        builder.setItems(actionLabels, (d, idx) -> {
            if (idx == 0) {
                showWheelSlotKeyCategoryDialog(item, direction, dirName, (byte) 0);
            } else if (idx == 1) {
                showWheelSlotModifiersDialog(item, direction, dirName, slot);
            } else if (idx == 2) {
                showWheelSlotNameDialog(item, direction, dirName, slot.copy(), slot.label);
            } else {
                item.wheelSlots[direction] = new VirtualKeySlot(0, (byte) 0, "");
                VirtualKeyLayoutStore.saveLayout(activity, items);
                rebuildViews();
                configureWheelDialog(item);
            }
        });
        builder.setNegativeButton(android.R.string.cancel, null);
        builder.show();
    }

    private void showWheelSlotModifiersDialog(VirtualKeyItem item, int direction, String dirName,
                                              VirtualKeySlot existingSlot) {
        final String[] modNames = {"Ctrl", "Alt", "Shift", "Win"};
        final byte[] modFlags = {
                com.limelight.nvstream.input.KeyboardPacket.MODIFIER_CTRL,
                com.limelight.nvstream.input.KeyboardPacket.MODIFIER_ALT,
                com.limelight.nvstream.input.KeyboardPacket.MODIFIER_SHIFT,
                com.limelight.nvstream.input.KeyboardPacket.MODIFIER_META
        };
        final boolean[] checked = new boolean[modNames.length];
        byte existingMods = existingSlot != null ? existingSlot.modifiers : 0;
        for (int i = 0; i < modFlags.length; i++) {
            checked[i] = (existingMods & modFlags[i]) != 0;
        }
        new TouchDialog(activity)
                .setTitle(dirName + " · 选择组合修饰键")
                .setMultiChoiceItems(modNames, checked, (dialog, which, isChecked) -> checked[which] = isChecked)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton("下一步：选主按键", (dialog, which) -> {
                    byte mods = 0;
                    for (int i = 0; i < modFlags.length; i++) {
                        if (checked[i]) mods |= modFlags[i];
                    }
                    showWheelSlotKeyCategoryDialog(item, direction, dirName, mods);
                })
                .show();
    }

    private List<VirtualKeyLayoutStore.PresetCategory> keyOnlyCategories(byte modifiers) {
        List<VirtualKeyLayoutStore.PresetCategory> result = new ArrayList<>();
        for (VirtualKeyLayoutStore.PresetCategory cat : VirtualKeyLayoutStore.catalogCategories()) {
            boolean hasKey = false;
            for (VirtualKeyLayoutStore.PresetEntry entry : cat.entries) {
                if (VirtualKeyItem.TYPE_KEY.equals(entry.type)
                        && !VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(entry.vk, modifiers)) {
                    hasKey = true;
                    break;
                }
            }
            if (hasKey) {
                result.add(cat);
            }
        }
        return result;
    }

    private void showWheelSlotKeyCategoryDialog(VirtualKeyItem item, int direction, String dirName, byte modifiers) {
        List<VirtualKeyLayoutStore.PresetCategory> keyCategories = keyOnlyCategories(modifiers);
        String[] names = new String[keyCategories.size()];
        for (int i = 0; i < keyCategories.size(); i++) {
            names[i] = keyCategories.get(i).name;
        }
        AlertDialog.Builder builder = new TouchDialog(activity).setTitle(R.string.vk_config_key_title);
        builder.setItems(names, (d, idx) -> showWheelSlotKeyEntryDialog(item, direction, dirName, modifiers, keyCategories.get(idx)));
        builder.setNegativeButton(android.R.string.cancel, null);
        builder.show();
    }

    private void showWheelSlotKeyEntryDialog(VirtualKeyItem item, int direction, String dirName,
                                             byte modifiers, VirtualKeyLayoutStore.PresetCategory category) {
        List<VirtualKeyLayoutStore.PresetEntry> entries = new ArrayList<>();
        for (VirtualKeyLayoutStore.PresetEntry entry : category.entries) {
            if (VirtualKeyItem.TYPE_KEY.equals(entry.type)
                    && !VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(entry.vk, modifiers)) {
                entries.add(entry);
            }
        }
        String[] titles = new String[entries.size()];
        for (int i = 0; i < entries.size(); i++) {
            titles[i] = entries.get(i).title;
        }
        AlertDialog.Builder builder = new TouchDialog(activity).setTitle(category.name);
        builder.setItems(titles, (d, idx) -> {
            VirtualKeyLayoutStore.PresetEntry entry = entries.get(idx);
            String defaultLabel = formatComboLabel(modifiers, entry.label);
            VirtualKeySlot slot = new VirtualKeySlot(entry.vk, modifiers, defaultLabel);
            showWheelSlotNameDialog(item, direction, dirName, slot, defaultLabel);
        });
        builder.setNegativeButton(android.R.string.cancel, null);
        builder.show();
    }

    private void showWheelSlotNameDialog(VirtualKeyItem item, int direction, String dirName,
                                         VirtualKeySlot slot, String fallbackLabel) {
        EditText input = createNameInput(slot.label);
        AlertDialog.Builder builder = new TouchDialog(activity)
                .setTitle(dirName + " · " + activity.getString(R.string.vk_config_name_title));
        builder.setView(wrapDialogInput(input));
        builder.setNegativeButton(android.R.string.cancel, null);
        builder.setPositiveButton(android.R.string.ok, (d, which) -> {
            String name = input.getText().toString().trim();
            if (name.isEmpty()) {
                name = fallbackLabel != null ? fallbackLabel : "";
            }
            slot.label = name;
            item.wheelSlots[direction] = slot;
            VirtualKeyLayoutStore.saveLayout(activity, items);
            rebuildViews();
            configureWheelDialog(item);
        });
        builder.show();
    }

    private EditText createNameInput(String initial) {
        EditText input = new EditText(activity);
        input.setSingleLine(true);
        input.setFilters(new InputFilter[]{new InputFilter.LengthFilter(12)});
        input.setHint(R.string.vk_rename_hint);
        input.setText(initial != null ? initial : "");
        input.setSelection(input.getText().length());
        return input;
    }

    private View wrapDialogInput(EditText input) {
        FrameLayout wrapper = new FrameLayout(activity);
        int padH = dp(20);
        wrapper.setPadding(padH, dp(8), padH, 0);
        wrapper.addView(input, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        return wrapper;
    }

    private void showAddCategoryDialog() {
        List<VirtualKeyLayoutStore.PresetCategory> categories = VirtualKeyLayoutStore.catalogCategories();
        String[] names = new String[categories.size() + 2];
        names[0] = "自定义组合键…";
        names[1] = "自定义按键轮盘";
        for (int i = 0; i < categories.size(); i++) {
            names[i + 2] = categories.get(i).name;
        }
        new TouchDialog(activity)
                .setTitle(R.string.vk_add_category_title)
                .setItems(names, (d, idx) -> {
                    if (idx == 0) {
                        showCustomComboModifiersDialog();
                    } else if (idx == 1) {
                        addPresetEntry(VirtualKeyLayoutStore.customWheelPresetEntry());
                    } else {
                        showAddPresetDialog(categories.get(idx - 2));
                    }
                })
                .show();
    }

    private void showCustomComboModifiersDialog() {
        final String[] modNames = {"Ctrl", "Alt", "Shift", "Win"};
        final byte[] modFlags = {
                com.limelight.nvstream.input.KeyboardPacket.MODIFIER_CTRL,
                com.limelight.nvstream.input.KeyboardPacket.MODIFIER_ALT,
                com.limelight.nvstream.input.KeyboardPacket.MODIFIER_SHIFT,
                com.limelight.nvstream.input.KeyboardPacket.MODIFIER_META
        };
        final boolean[] checked = new boolean[modNames.length];
        new TouchDialog(activity)
                .setTitle("选择组合修饰键")
                .setMultiChoiceItems(modNames, checked, (dialog, which, isChecked) -> checked[which] = isChecked)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton("下一步：选主按键", (dialog, which) -> {
                    byte mods = 0;
                    for (int i = 0; i < modFlags.length; i++) {
                        if (checked[i]) mods |= modFlags[i];
                    }
                    showCustomComboKeyCategoryDialog(mods);
                })
                .show();
    }

    private void showCustomComboKeyCategoryDialog(byte modifiers) {
        List<VirtualKeyLayoutStore.PresetCategory> keyCategories = new ArrayList<>();
        for (VirtualKeyLayoutStore.PresetCategory cat : VirtualKeyLayoutStore.catalogCategories()) {
            boolean hasKey = false;
            for (VirtualKeyLayoutStore.PresetEntry entry : cat.entries) {
                if (VirtualKeyItem.TYPE_KEY.equals(entry.type)
                        && !VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(entry.vk, modifiers)) {
                    hasKey = true;
                    break;
                }
            }
            if (hasKey) keyCategories.add(cat);
        }
        String[] names = new String[keyCategories.size()];
        for (int i = 0; i < keyCategories.size(); i++) {
            names[i] = keyCategories.get(i).name;
        }
        new TouchDialog(activity)
                .setTitle("选择主按键分类")
                .setItems(names, (d, idx) -> showCustomComboKeyEntryDialog(modifiers, keyCategories.get(idx)))
                .show();
    }

    private void showCustomComboKeyEntryDialog(byte modifiers, VirtualKeyLayoutStore.PresetCategory category) {
        List<VirtualKeyLayoutStore.PresetEntry> keyEntries = new ArrayList<>();
        for (VirtualKeyLayoutStore.PresetEntry entry : category.entries) {
            if (VirtualKeyItem.TYPE_KEY.equals(entry.type)
                    && !VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(entry.vk, modifiers)) {
                keyEntries.add(entry);
            }
        }
        String[] titles = new String[keyEntries.size()];
        for (int i = 0; i < keyEntries.size(); i++) {
            titles[i] = keyEntries.get(i).title;
        }
        new TouchDialog(activity)
                .setTitle(category.name)
                .setItems(titles, (d, idx) -> {
                    VirtualKeyLayoutStore.PresetEntry entry = keyEntries.get(idx);
                    String label = formatComboLabel(modifiers, entry.label);
                    float offset = (items.size() % 5 - 2) * 0.03f;
                    float sizeDp = Math.max(entry.sizeDp, label.length() >= 4 ? 66f : 56f);
                    VirtualKeyItem created = new VirtualKeyItem(
                            "vk_combo_" + java.util.UUID.randomUUID().toString().replace("-", "").substring(0, 8),
                            VirtualKeyItem.TYPE_KEY,
                            label,
                            entry.vk,
                            modifiers,
                            (byte) 0,
                            (byte) 0,
                            0.50f + offset,
                            0.50f + offset,
                            sizeDp,
                            false);
                    items.add(created);
                    selectedId = created.id;
                    VirtualKeyLayoutStore.saveLayout(activity, items);
                    rebuildViews();
                })
                .show();
    }

    private static String formatComboLabel(byte modifiers, String keyLabel) {
        if (modifiers == 0) return keyLabel;
        StringBuilder sb = new StringBuilder();
        if ((modifiers & com.limelight.nvstream.input.KeyboardPacket.MODIFIER_CTRL) != 0) sb.append("C+");
        if ((modifiers & com.limelight.nvstream.input.KeyboardPacket.MODIFIER_ALT) != 0) sb.append("A+");
        if ((modifiers & com.limelight.nvstream.input.KeyboardPacket.MODIFIER_SHIFT) != 0) sb.append("S+");
        if ((modifiers & com.limelight.nvstream.input.KeyboardPacket.MODIFIER_META) != 0) sb.append("W+");
        sb.append(keyLabel);
        return sb.toString();
    }

    private void showAddPresetDialog(VirtualKeyLayoutStore.PresetCategory category) {
        String[] titles = new String[category.entries.size()];
        for (int i = 0; i < category.entries.size(); i++) {
            titles[i] = category.entries.get(i).title;
        }
        new TouchDialog(activity)
                .setTitle(category.name)
                .setItems(titles, (d, idx) -> addPresetEntry(category.entries.get(idx)))
                .show();
    }

    private void addPresetEntry(VirtualKeyLayoutStore.PresetEntry entry) {
        float offset = (items.size() % 5 - 2) * 0.03f;
        VirtualKeyItem created = entry.instantiate(0.50f + offset, 0.50f + offset);
        items.add(created);
        selectedId = created.id;
        VirtualKeyLayoutStore.saveLayout(activity, items);
        rebuildViews();
        if (created.isCustomWheel()) {
            configureWheelDialog(created);
        }
    }

    private int dp(float value) {
        return Math.round(value * activity.getResources().getDisplayMetrics().density);
    }
}
