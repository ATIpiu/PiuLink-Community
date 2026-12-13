package com.limelight.piulink.virtualkeys;

import android.app.Activity;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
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
    private TextView opacityButton;
    private TextView biggerButton;
    private TextView smallerButton;
    private TextView deleteButton;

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
            if (view instanceof VirtualWheelView) {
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
            if (view instanceof VirtualWheelView) {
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
            if (item.isWheel()) {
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
            if (view instanceof VirtualWheelView) {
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
        boolean hasSelection = findSelectedItem() != null;
        float alpha = hasSelection ? 1.0f : 0.45f;
        if (biggerButton != null) biggerButton.setAlpha(alpha);
        if (smallerButton != null) smallerButton.setAlpha(alpha);
        if (deleteButton != null) deleteButton.setAlpha(alpha);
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

    private void showAddCategoryDialog() {
        List<VirtualKeyLayoutStore.PresetCategory> categories = VirtualKeyLayoutStore.catalogCategories();
        String[] names = new String[categories.size()];
        for (int i = 0; i < categories.size(); i++) {
            names[i] = categories.get(i).name;
        }
        new TouchDialog(activity)
                .setTitle(R.string.vk_add_category_title)
                .setItems(names, (d, idx) -> showAddPresetDialog(categories.get(idx)))
                .show();
    }

    private void showAddPresetDialog(VirtualKeyLayoutStore.PresetCategory category) {
        String[] titles = new String[category.entries.size()];
        for (int i = 0; i < category.entries.size(); i++) {
            titles[i] = category.entries.get(i).title;
        }
        new TouchDialog(activity)
                .setTitle(category.name)
                .setItems(titles, (d, idx) -> {
                    VirtualKeyLayoutStore.PresetEntry entry = category.entries.get(idx);
                    float offset = (items.size() % 5 - 2) * 0.03f;
                    VirtualKeyItem created = entry.instantiate(0.50f + offset, 0.50f + offset);
                    items.add(created);
                    selectedId = created.id;
                    VirtualKeyLayoutStore.saveLayout(activity, items);
                    rebuildViews();
                })
                .show();
    }

    private int dp(float value) {
        return Math.round(value * activity.getResources().getDisplayMetrics().density);
    }
}
