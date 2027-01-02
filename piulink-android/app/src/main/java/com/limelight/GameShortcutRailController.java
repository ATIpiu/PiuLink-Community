package com.limelight;

import android.graphics.Rect;
import android.os.Build;
import android.view.FocusFinder;
import android.view.HapticFeedbackConstants;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.animation.DecelerateInterpolator;
import android.widget.GridLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.piulink.ShortcutChord;
import com.limelight.piulink.ShortcutRailConfiguration;
import com.limelight.piulink.StreamLayout;

import java.util.ArrayList;
import java.util.List;

/**
 * Right quick dock, transient shortcut rail, chord dispatch, and D-pad/HAT
 * overlay focus navigation extracted from {@link Game}.
 */
final class GameShortcutRailController {
    private final Game game;
    private Runnable pendingRightDockRelease;
    private Runnable pendingRailRelease;
    private long rightDockChordSeq;
    private long railChordSeq;

    GameShortcutRailController(Game game) {
        this.game = game;
    }

    void cancelPendingActions() {
        rightDockChordSeq++;
        railChordSeq++;
        if (game.streamView != null) {
            if (pendingRightDockRelease != null) {
                game.streamView.removeCallbacks(pendingRightDockRelease);
            }
            if (pendingRailRelease != null) {
                game.streamView.removeCallbacks(pendingRailRelease);
            }
        }
        pendingRightDockRelease = null;
        pendingRailRelease = null;
    }

    void populateRightDock(LinearLayout dock) {
        dock.removeAllViews();
        List<com.limelight.piulink.StreamRightDockConfig.Item> items =
                com.limelight.piulink.StreamRightDockConfig.load(game.layoutPrefs);
        int tint = androidx.core.content.ContextCompat.getColor(game, R.color.piulink_text_primary);
        int activeTint = androidx.core.content.ContextCompat.getColor(game, R.color.piulink_blue);
        int buttonHeight = StreamLayout.RIGHT_HEIGHT.read(game.layoutPrefs);
        int buttonWidth = StreamLayout.RIGHT_WIDTH.read(game.layoutPrefs);
        int pad = game.dpToPixels(Math.max(6, Math.min(buttonHeight, buttonWidth) / 4));
        for (com.limelight.piulink.StreamRightDockConfig.Item item : items) {
            android.widget.ImageButton btn = new android.widget.ImageButton(game);
            btn.setBackgroundResource(android.R.color.transparent);
            android.util.TypedValue outValue = new android.util.TypedValue();
            if (game.getTheme().resolveAttribute(android.R.attr.selectableItemBackground, outValue, true)) {
                btn.setBackgroundResource(outValue.resourceId);
            }
            btn.setScaleType(android.widget.ImageView.ScaleType.FIT_CENTER);
            btn.setPadding(pad, pad, pad, pad);
            btn.setFocusable(true);
            boolean isActive = !item.isShortcut() && (
                    (com.limelight.piulink.StreamRightDockConfig.FN_GAME_LOOK.equals(item.action) && game.gameLookMode)
                            || (com.limelight.piulink.StreamRightDockConfig.FN_ZOOM_LOCK.equals(item.action) && game.zoomLocked)
                            || (com.limelight.piulink.StreamRightDockConfig.FN_STATS.equals(item.action)
                            && game.hudMode != Game.HUD_MODE_OFF)
                            || (com.limelight.piulink.StreamRightDockConfig.FN_VIRTUAL_WASD.equals(item.action)
                            && game.virtualKeyOverlay != null && game.virtualKeyOverlay.isEnabled())
                            || (com.limelight.piulink.StreamRightDockConfig.FN_EDIT_CONTROLS.equals(item.action)
                            && game.virtualKeyOverlay != null && game.virtualKeyOverlay.isEditMode())
            );
            btn.setImageDrawable(com.limelight.piulink.StreamRightDockConfig.createIconDrawable(
                    game, item.icon, isActive ? activeTint : tint));
            String desc = item.displayLabel(game);
            btn.setContentDescription(desc);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                btn.setTooltipText(desc);
            }
            if (com.limelight.piulink.StreamRightDockConfig.FN_KEYBOARD.equals(item.action) && !item.isShortcut()) {
                btn.setId(R.id.quickStreamKeyboard);
            }
            btn.setOnClickListener(v -> {
                v.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                executeRightDockItem(item);
            });
            dock.addView(btn, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, game.dpToPixels(buttonHeight)));
        }
        if (!game.usesBottomShortcuts() && game.shortcutRailTrigger != null) {
            dock.addView(game.shortcutRailTrigger, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, game.dpToPixels(buttonHeight)));
        }
    }

    void executeRightDockItem(com.limelight.piulink.StreamRightDockConfig.Item item) {
        if (!game.connected || game.leavingStream || item == null) return;
        if (game.streamMenuOpen && (item.isShortcut() ||
                !com.limelight.piulink.StreamRightDockConfig.FN_MENU.equals(item.action))) {
            game.setStreamMenuOpen(false, false);
        }
        if (item.isShortcut()) {
            sendRightDockChord(item.keyCode, item.modifiers);
            return;
        }
        switch (item.action) {
            case com.limelight.piulink.StreamRightDockConfig.FN_KEYBOARD:
                game.toggleKeyboard();
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_SHOW_DESKTOP:
                sendRightDockChord(KeyEvent.KEYCODE_D, KeyboardPacket.MODIFIER_META);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_SCREENSHOT:
                sendRightDockChord(KeyEvent.KEYCODE_S,
                        (byte) (KeyboardPacket.MODIFIER_META | KeyboardPacket.MODIFIER_SHIFT));
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_PRINT_SCREEN:
                sendRightDockChord(KeyEvent.KEYCODE_SYSRQ, (byte) 0);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_TASK_VIEW:
                sendRightDockChord(KeyEvent.KEYCODE_TAB, KeyboardPacket.MODIFIER_META);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_WINDOW_NEXT:
                sendRightDockChord(KeyEvent.KEYCODE_TAB, KeyboardPacket.MODIFIER_ALT);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_WINDOW_PREV:
                sendRightDockChord(KeyEvent.KEYCODE_TAB,
                        (byte) (KeyboardPacket.MODIFIER_ALT | KeyboardPacket.MODIFIER_SHIFT));
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_CLOSE_WINDOW:
                sendRightDockChord(KeyEvent.KEYCODE_F4, KeyboardPacket.MODIFIER_ALT);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_TASK_MANAGER:
                sendRightDockChord(KeyEvent.KEYCODE_ESCAPE,
                        (byte) (KeyboardPacket.MODIFIER_CTRL | KeyboardPacket.MODIFIER_SHIFT));
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_STATS:
                game.cyclePerformanceOverlayMode();
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_MIC:
                game.clickMicrophone();
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_MOUSE_MODE:
                game.setTouchMode(!game.prefConfig.touchscreenTrackpad);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_GAME_LOOK:
                game.setGameLookMode(!game.gameLookMode);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_ZOOM_LOCK:
                game.setZoomLocked(!game.zoomLocked);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_VIRTUAL_WASD:
                if (game.virtualKeyOverlay != null) {
                    boolean next = !game.virtualKeyOverlay.isEnabled();
                    game.setVirtualKeysEnabled(next);
                }
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_EDIT_CONTROLS:
                if (game.virtualKeyOverlay != null) {
                    game.setVirtualKeysEditMode(!game.virtualKeyOverlay.isEditMode());
                }
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_MENU:
                game.setStreamMenuOpen(!game.streamMenuOpen, true);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_PIP:
                game.enterBackgroundFromMenu();
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_SHORTCUT_RAIL:
                setShortcutRailOpen(!game.shortcutRailOpen, true);
                break;
            case com.limelight.piulink.StreamRightDockConfig.FN_DISCONNECT:
                game.disconnectFromStreamMenu();
                break;
            default:
                break;
        }
    }

    void sendRightDockChord(int keyCode, byte modifiers) {
        if (game.conn == null || game.keyboardTranslator == null || keyCode == KeyEvent.KEYCODE_UNKNOWN) return;
        if (game.streamView == null || game.isFinishing() || game.isDestroyed()) return;
        if (pendingRightDockRelease != null) {
            game.streamView.removeCallbacks(pendingRightDockRelease);
            pendingRightDockRelease = null;
        }
        byte mergedMods = game.consumeStickyModifiersForChord(modifiers);
        releaseActiveShortcutRailChord();
        sendShortcutModifiers(Game.RAIL_KEYS, mergedMods, true);
        if (!sendTranslatedShortcutKey(Game.RAIL_KEYS, keyCode, KeyboardPacket.KEY_DOWN)) {
            sendShortcutModifiers(Game.RAIL_KEYS, mergedMods, false);
            return;
        }
        game.activeShortcutRailAction = "__right_dock__";
        game.activeShortcutRailKeyCode = keyCode;
        game.activeShortcutRailModifiers = mergedMods;
        final long seq = ++rightDockChordSeq;
        Runnable releaseTask = () -> {
            pendingRightDockRelease = null;
            if (seq != rightDockChordSeq || game.isFinishing() || game.isDestroyed()) return;
            if ("__right_dock__".equals(game.activeShortcutRailAction) && game.activeShortcutRailKeyCode == keyCode) {
                releaseActiveShortcutRailChord();
            }
            if (game.streamView != null) game.streamView.requestFocus();
        };
        pendingRightDockRelease = releaseTask;
        game.streamView.postDelayed(releaseTask, 80);
    }

    void setupShortcutRail() {
        game.shortcutRail = game.findViewById(R.id.shortcutRail);
        game.shortcutRailItems = game.findViewById(R.id.shortcutRailItems);
        game.shortcutRailTrigger = game.findViewById(R.id.shortcutRailHandle);
        LinearLayout dock = game.findViewById(R.id.streamQuickDock);
        View dockContainer = game.rightDockContainer();
        game.shortcutRailHandle = dockContainer != null ? dockContainer : game.shortcutRailTrigger;
        if (dock != null) {
            populateRightDock(dock);
        }

        boolean showRightDock = !game.isHidingOverlays && StreamLayout.rightDockEnabled(game.layoutPrefs);
        if (dockContainer != null) {
            dockContainer.setVisibility(showRightDock ? View.VISIBLE : View.GONE);
        }

        if (game.usesBottomShortcuts()) {
            game.shortcutRail.setVisibility(View.GONE);
            if (game.shortcutRailTrigger != null) game.shortcutRailTrigger.setVisibility(View.GONE);
            return;
        }

        java.util.Set<String> migratedActions = ShortcutRailConfiguration
                .migrateLegacyDefaults(game.prefConfig.shortcutRailActions);
        if (!migratedActions.equals(game.prefConfig.shortcutRailActions)) {
            game.prefConfig.shortcutRailActions = migratedActions;
            android.preference.PreferenceManager.getDefaultSharedPreferences(game).edit()
                    .putStringSet("multiselect_shortcut_rail_actions", migratedActions).apply();
        }
        List<String> actions = ShortcutRailConfiguration.orderedSelection(migratedActions);
        if (!game.prefConfig.shortcutRailEnabled || actions.isEmpty()) {
            game.shortcutRail.setVisibility(View.GONE);
            if (game.shortcutRailTrigger != null) {
                game.shortcutRailTrigger.setVisibility(View.GONE);
            }
            if (dock == null && game.shortcutRailHandle != null) {
                game.shortcutRailHandle.setVisibility(View.GONE);
            }
            return;
        }

        game.shortcutRailItems.removeAllViews();
        android.preference.PreferenceManager.getDefaultSharedPreferences(game).edit()
                .remove("shortcut_rail_pinned").apply();
        for (String action : actions) {
            TextView button = addShortcutRailButton(
                    getShortcutRailGlyph(action),
                    getShortcutRailDescription(action),
                    ShortcutRailConfiguration.KEYBOARD.equals(action)
                            ? view -> {
                                view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                                game.toggleKeyboard();
                                setShortcutRailOpen(false, true);
                            }
                            : null,
                    false);
            ShortcutChord custom = game.keySettings.chord(action), original = ShortcutChord.forAction(action);
            if (custom != null && (custom.getKeyCode() != original.getKeyCode() || custom.getModifiers() != original.getModifiers())) {
                String label = com.limelight.piulink.KeyboardCustomization.label(custom);
                button.setText(label);
                button.setContentDescription(label);
            }
            if (!ShortcutRailConfiguration.KEYBOARD.equals(action)) {
                button.setOnClickListener(view -> {
                    view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                    if (game.streamView != null && pendingRailRelease != null) {
                        game.streamView.removeCallbacks(pendingRailRelease);
                        pendingRailRelease = null;
                    }
                    beginShortcutRailChord(action);
                    final long seq = ++railChordSeq;
                    Runnable releaseTask = () -> {
                        pendingRailRelease = null;
                        if (seq != railChordSeq || game.isFinishing() || game.isDestroyed()) return;
                        releaseShortcutRailChord(action);
                        setShortcutRailOpen(false, true);
                        if (game.streamView != null) game.streamView.requestFocus();
                    };
                    pendingRailRelease = releaseTask;
                    if (game.streamView != null) {
                        game.streamView.postDelayed(releaseTask, 80);
                    } else {
                        view.postDelayed(releaseTask, 80);
                    }
                });
                button.setOnKeyListener((view, keyCode, event) -> {
                    if (isRemoteDpadEvent(event) && keyCode == KeyEvent.KEYCODE_DPAD_LEFT &&
                            event.getAction() == KeyEvent.ACTION_DOWN) {
                        releaseActiveShortcutRailChord();
                        setShortcutRailOpen(false, true);
                        game.streamView.requestFocus();
                        return true;
                    }
                    if (keyCode != KeyEvent.KEYCODE_DPAD_CENTER &&
                            keyCode != KeyEvent.KEYCODE_ENTER &&
                            keyCode != KeyEvent.KEYCODE_NUMPAD_ENTER) {
                        return false;
                    }
                    if (event.getAction() == KeyEvent.ACTION_DOWN) {
                        if (event.getRepeatCount() == 0) {
                            view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
                            beginShortcutRailChord(action);
                            view.setPressed(true);
                        }
                        return true;
                    }
                    if (event.getAction() == KeyEvent.ACTION_UP) {
                        releaseShortcutRailChord(action);
                        view.setPressed(false);
                        setShortcutRailOpen(false, true);
                        game.streamView.requestFocus();
                        return true;
                    }
                    return false;
                });
            }
        }

        game.shortcutRailOpen = false;
        game.shortcutRail.setVisibility(View.GONE);
        if (game.shortcutRailTrigger != null) {
            game.shortcutRailTrigger.setVisibility(View.VISIBLE);
        }
        if (game.shortcutRailHandle != null) {
            game.shortcutRailHandle.setVisibility(showRightDock ? View.VISIBLE : View.GONE);
        }
        game.shortcutRailTrigger.setOnClickListener(view -> {
            setShortcutRailOpen(!game.shortcutRailOpen, true);
            if (game.shortcutRailOpen) {
                focusFirstShortcutRailButton();
            } else {
                game.streamView.requestFocus();
            }
        });
    }

    TextView addShortcutRailButton(String label,
                                   int contentDescriptionResource,
                                   View.OnClickListener clickListener,
                                   boolean compact) {
        TextView button = new TextView(game);
        button.setText(label);
        button.setTextColor(androidx.core.content.ContextCompat.getColor(game, R.color.piulink_text_primary));
        button.setTextSize(14f);
        button.setSingleLine(true);
        button.setEllipsize(android.text.TextUtils.TruncateAt.END);
        button.setGravity(android.view.Gravity.CENTER);
        button.setContentDescription(game.getString(contentDescriptionResource));
        button.setBackgroundResource(R.drawable.bg_tv_rail_button);
        button.setClickable(true);
        button.setFocusable(true);
        button.setFocusableInTouchMode(false);
        button.setDefaultFocusHighlightEnabled(false);
        button.setOnClickListener(clickListener);
        button.setPadding(game.dpToPixels(8), game.dpToPixels(2), game.dpToPixels(8), game.dpToPixels(2));

        GridLayout.LayoutParams params = new GridLayout.LayoutParams();
        params.width = 0;
        params.height = game.dpToPixels(48);
        params.columnSpec = GridLayout.spec(GridLayout.UNDEFINED, compact ? 2 : 1, 1f);
        int gap = game.dpToPixels(3);
        params.setMargins(gap, gap, gap, gap);
        game.shortcutRailItems.addView(button, params);
        return button;
    }

    void focusFirstShortcutRailButton() {
        if (game.shortcutRailItems == null || game.shortcutRailItems.getChildCount() == 0) {
            return;
        }
        View firstButton = game.shortcutRailItems.getChildAt(0);
        firstButton.post(() -> {
            firstButton.requestFocus();
            game.shortcutRail.smoothScrollTo(0, firstButton.getTop());
        });
    }

    private static boolean isDescendantOf(View view, View ancestor) {
        if (view == null || ancestor == null) return false;
        android.view.ViewParent p = view.getParent();
        while (p != null) {
            if (p == ancestor) return true;
            p = p.getParent();
        }
        return false;
    }

    private static boolean hasFocusableAncestorWithin(View view, View boundary) {
        if (view == null || boundary == null) return false;
        android.view.ViewParent p = view.getParent();
        while (p instanceof View && p != boundary) {
            View pv = (View) p;
            if (pv.isFocusable() && pv.isClickable()) {
                return true;
            }
            p = p.getParent();
        }
        return false;
    }

    private void addShownEnabledRow(List<List<View>> rows, View... candidates) {
        if (candidates == null || candidates.length == 0) return;
        ArrayList<View> row = new ArrayList<>();
        for (View v : candidates) {
            if (v != null && v.isShown() && v.isEnabled()) {
                row.add(v);
            }
        }
        if (!row.isEmpty()) {
            rows.add(row);
        }
    }

    private void collectContainerRows(List<List<View>> rows, View container) {
        if (container == null || !container.isShown()) return;
        ArrayList<View> raw = new ArrayList<>();
        container.addFocusables(raw, View.FOCUS_DOWN, View.FOCUSABLES_ALL);
        ArrayList<View> filtered = new ArrayList<>();
        for (View v : raw) {
            if (v == null || v == container || !v.isShown() || !v.isEnabled()) continue;
            if (v instanceof android.widget.ScrollView) continue;
            if (hasFocusableAncestorWithin(v, container)) continue;
            filtered.add(v);
        }
        if (filtered.isEmpty()) return;

        int sameRowTolerancePx = game.dpToPixels(18);
        int[] loc = new int[2];
        List<View> currentRow = null;
        int currentRowCenterY = Integer.MIN_VALUE;
        for (View v : filtered) {
            v.getLocationOnScreen(loc);
            int centerY = loc[1] + v.getHeight() / 2;
            if (currentRow == null || Math.abs(centerY - currentRowCenterY) > sameRowTolerancePx) {
                currentRow = new ArrayList<>();
                rows.add(currentRow);
                currentRowCenterY = centerY;
            }
            currentRow.add(v);
        }
        boolean rtl = game.streamMenuPanel != null
                && game.streamMenuPanel.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL;
        for (List<View> row : rows) {
            if (row.size() > 1) {
                row.sort((a, b) -> {
                    int[] la = new int[2];
                    int[] lb = new int[2];
                    a.getLocationOnScreen(la);
                    b.getLocationOnScreen(lb);
                    return rtl ? Integer.compare(lb[0], la[0]) : Integer.compare(la[0], lb[0]);
                });
            }
        }
    }

    private List<List<View>> buildStreamMenuFocusRows() {
        List<List<View>> rows = new ArrayList<>();
        addShownEnabledRow(rows, game.streamMenuClose);
        View compactBar = game.findViewById(R.id.streamMenuCompactBar);
        if (compactBar != null && compactBar.isShown()) {
            collectContainerRows(rows, compactBar);
        }
        View quickGrid = game.findViewById(R.id.streamMenuQuickGrid);
        if (quickGrid != null && quickGrid.isShown()) {
            collectContainerRows(rows, quickGrid);
        }
        addShownEnabledRow(rows, game.streamTabButtons);
        LinearLayout page = game.streamMenuPage(game.selectedStreamTab);
        if (page != null && page.isShown()) {
            List<List<View>> pageRows = new ArrayList<>();
            collectContainerRows(pageRows, page);
            rows.addAll(pageRows);
        }
        View footer = game.findViewById(R.id.streamMenuFooter);
        if (footer != null && footer.isShown()) {
            List<List<View>> footerRows = new ArrayList<>();
            collectContainerRows(footerRows, footer);
            rows.addAll(footerRows);
        }
        return rows;
    }

    private boolean isTabRow(List<View> row) {
        if (row == null || row.isEmpty()) return false;
        View first = row.get(0);
        for (TextView tab : game.streamTabButtons) {
            if (first == tab) return true;
        }
        return false;
    }

    void moveOverlayFocus(int direction) {
        if (game.streamMenuOpen) {
            List<List<View>> rows = buildStreamMenuFocusRows();
            if (rows.isEmpty()) return;
            View focused = game.getCurrentFocus();
            int currentRowIdx = -1;
            int currentColIdx = -1;
            for (int r = 0; r < rows.size(); r++) {
                int c = rows.get(r).indexOf(focused);
                if (c >= 0) {
                    currentRowIdx = r;
                    currentColIdx = c;
                    break;
                }
            }
            if (currentRowIdx < 0) {
                game.revealStreamMenuTab(true);
                return;
            }
            int nextRowIdx = Math.max(0, Math.min(rows.size() - 1, currentRowIdx + direction));
            if (nextRowIdx == currentRowIdx) {
                return;
            }
            List<View> targetRow = rows.get(nextRowIdx);
            if (isTabRow(targetRow)) {
                TextView selectedTab = game.streamTabButtons[game.selectedStreamTab.ordinal()];
                if (selectedTab != null && selectedTab.isShown() && selectedTab.isEnabled()) {
                    focusStreamMenuView(selectedTab);
                    return;
                }
            }
            View next;
            if (targetRow.size() == 1 || rows.get(currentRowIdx).size() == 1) {
                next = targetRow.get(0);
            } else if (focused != null) {
                int[] fLoc = new int[2];
                focused.getLocationOnScreen(fLoc);
                int fCenterX = fLoc[0] + focused.getWidth() / 2;
                View best = targetRow.get(Math.min(currentColIdx, targetRow.size() - 1));
                int bestDist = Integer.MAX_VALUE;
                int[] cLoc = new int[2];
                for (View candidate : targetRow) {
                    candidate.getLocationOnScreen(cLoc);
                    int dist = Math.abs((cLoc[0] + candidate.getWidth() / 2) - fCenterX);
                    if (dist < bestDist) {
                        bestDist = dist;
                        best = candidate;
                    }
                }
                next = best;
            } else {
                next = targetRow.get(0);
            }
            focusStreamMenuView(next);
            return;
        }

        if (!game.shortcutRailOpen || game.shortcutRailItems == null || game.shortcutRailItems.getChildCount() == 0) return;
        View focused = game.getCurrentFocus();
        int current = game.shortcutRailItems.indexOfChild(focused);
        int position = current < 0 ? 0 :
                Math.max(0, Math.min(game.shortcutRailItems.getChildCount() - 1, current + direction));
        View next = game.shortcutRailItems.getChildAt(position);
        next.requestFocus();
        if (game.shortcutRail != null) game.shortcutRail.smoothScrollTo(0, next.getTop());
        LimeLog.info("Moved overlay focus to index=" + position);
    }

    void moveStreamMenuHorizontal(int direction) {
        View focused = game.getCurrentFocus();
        if (focused == null || (game.streamMenuPanel != null && !isDescendantOf(focused, game.streamMenuPanel))) {
            game.revealStreamMenuTab(true);
            return;
        }

        for (int i = 0; i < game.streamTabButtons.length; i++) {
            if (focused == game.streamTabButtons[i]) {
                int keyOffset = game.streamMenuPanel.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL
                        ? -direction : direction;
                int next = i + keyOffset;
                if (next >= 0 && next < game.streamTabButtons.length) {
                    game.selectStreamMenuTab(Game.StreamMenuTab.values()[next], true);
                }
                return;
            }
        }

        if (focused instanceof android.widget.SeekBar) {
            android.widget.SeekBar bar = (android.widget.SeekBar) focused;
            int step = Math.max(1, bar.getMax() / 20);
            int nextProgress = Math.max(0, Math.min(bar.getMax(), bar.getProgress() + direction * step));
            if (nextProgress != bar.getProgress()) {
                bar.setProgress(nextProgress);
                game.onStreamMenuSeekBarKeyAdjusted(bar, nextProgress);
            }
            return;
        }

        List<List<View>> rows = buildStreamMenuFocusRows();
        for (List<View> row : rows) {
            int col = row.indexOf(focused);
            if (col >= 0) {
                int nextCol = col + direction;
                if (nextCol >= 0 && nextCol < row.size()) {
                    focusStreamMenuView(row.get(nextCol));
                }
                return;
            }
        }
    }

    void focusStreamMenuView(View view) {
        view.requestFocus();
        view.requestRectangleOnScreen(new Rect(0, 0, view.getWidth(), view.getHeight()));
    }

    boolean isRemoteDpadEvent(KeyEvent event) {
        int source = event.getSource();
        if (game.television && TvStreamKeys.controller(Game.inputSources(event))) return false;
        if (game.streamMenuOpen || game.shortcutRailOpen) {
            return (source & InputDevice.SOURCE_DPAD) == InputDevice.SOURCE_DPAD;
        }
        return (source & InputDevice.SOURCE_DPAD) == InputDevice.SOURCE_DPAD &&
                (source & InputDevice.SOURCE_GAMEPAD) != InputDevice.SOURCE_GAMEPAD &&
                (source & InputDevice.SOURCE_JOYSTICK) != InputDevice.SOURCE_JOYSTICK;
    }

    boolean handleStreamOverlayNavigation(int keyCode, KeyEvent event) {
        if (keyCode != KeyEvent.KEYCODE_DPAD_LEFT && keyCode != KeyEvent.KEYCODE_DPAD_RIGHT) {
            return false;
        }

        if (!isRemoteDpadEvent(event)) {
            return false;
        }

        if (event.getAction() == KeyEvent.ACTION_UP || event.getRepeatCount() > 0) {
            return true;
        }
        if (event.getAction() != KeyEvent.ACTION_DOWN) {
            return false;
        }

        if (keyCode == KeyEvent.KEYCODE_DPAD_LEFT && game.streamMenuHandle != null &&
                !game.isHidingOverlays) {
            LimeLog.info("Opening stream menu from DPAD left: device=" +
                    event.getDeviceId() + " source=" + event.getSource());
            game.showStreamMenu();
            return true;
        }
        if (keyCode == KeyEvent.KEYCODE_DPAD_RIGHT && game.shortcutRail != null &&
                game.shortcutRailItems != null && game.shortcutRailItems.getChildCount() > 0 &&
                !game.isHidingOverlays) {
            LimeLog.info("Opening shortcut rail from DPAD right: device=" +
                    event.getDeviceId() + " source=" + event.getSource());
            if (!game.shortcutRailOpen) {
                setShortcutRailOpen(true, true);
            }
            focusFirstShortcutRailButton();
            return true;
        }
        return false;
    }

    private final android.util.SparseIntArray menuHatXByDevice = new android.util.SparseIntArray();
    private final android.util.SparseIntArray menuHatYByDevice = new android.util.SparseIntArray();
    private final android.util.SparseIntArray railHatXByDevice = new android.util.SparseIntArray();
    private final android.util.SparseIntArray railHatYByDevice = new android.util.SparseIntArray();

    void resetOverlayHatState() {
        menuHatXByDevice.clear();
        menuHatYByDevice.clear();
        railHatXByDevice.clear();
        railHatYByDevice.clear();
    }

    void removeOverlayHatStateForDevice(int deviceId) {
        menuHatXByDevice.delete(deviceId);
        menuHatYByDevice.delete(deviceId);
        railHatXByDevice.delete(deviceId);
        railHatYByDevice.delete(deviceId);
    }

    boolean handleStreamOverlayMotionNavigation(MotionEvent event) {
        if ((event.getSource() & InputDevice.SOURCE_CLASS_JOYSTICK) == 0 ||
                event.getActionMasked() != MotionEvent.ACTION_MOVE) {
            return false;
        }

        int deviceId = event.getDeviceId();
        float hatX = event.getAxisValue(MotionEvent.AXIS_HAT_X);
        float hatY = event.getAxisValue(MotionEvent.AXIS_HAT_Y);
        int direction = hatX <= -0.5f ? -1 : hatX >= 0.5f ? 1 : 0;
        int verticalDirection = hatY <= -0.5f ? -1 : hatY >= 0.5f ? 1 : 0;

        if (game.streamMenuOpen) {
            game.neutralizeRemoteGamepad(deviceId, event.getSource());
            int previousVerticalDirection = menuHatYByDevice.get(deviceId, 0);
            if (verticalDirection != previousVerticalDirection) {
                menuHatYByDevice.put(deviceId, verticalDirection);
                if (verticalDirection != 0) {
                    moveOverlayFocus(verticalDirection);
                    return true;
                }
            }
            if (hatY != 0 || previousVerticalDirection != 0) return true;

            int previousDirection = menuHatXByDevice.get(deviceId, 0);
            menuHatXByDevice.put(deviceId, direction);
            if (direction != 0 && direction != previousDirection) moveStreamMenuHorizontal(direction);
            return hatX != 0 || previousDirection != 0;
        }

        if (game.shortcutRailOpen) {
            game.neutralizeRemoteGamepad(deviceId, event.getSource());
            int previousVerticalDirection = railHatYByDevice.get(deviceId, 0);
            if (verticalDirection != previousVerticalDirection) {
                railHatYByDevice.put(deviceId, verticalDirection);
                if (verticalDirection != 0) {
                    moveOverlayFocus(verticalDirection);
                    return true;
                }
            }
            if (hatY != 0 || previousVerticalDirection != 0) return true;

            int previousDirection = railHatXByDevice.get(deviceId, 0);
            railHatXByDevice.put(deviceId, direction);
            if (direction == -1 && previousDirection != -1) {
                game.releaseActiveShortcutRailChord();
                setShortcutRailOpen(false, true);
                if (game.streamView != null) game.streamView.requestFocus();
                return true;
            }
            return hatX != 0 || previousDirection != 0;
        }

        if (game.isHidingOverlays) {
            int prevMenuX = menuHatXByDevice.get(deviceId, 0);
            int prevRailX = railHatXByDevice.get(deviceId, 0);
            if ((prevMenuX != 0 || prevRailX != 0) && direction == 0) {
                menuHatXByDevice.delete(deviceId);
                railHatXByDevice.delete(deviceId);
                return true;
            }
            return false;
        }

        resetOverlayHatState();
        return false;
    }

    String getShortcutRailGlyph(String action) {
        switch (action) {
            case ShortcutRailConfiguration.WINDOW_NEXT:
                return game.getString(R.string.shortcut_label_window_next);
            case ShortcutRailConfiguration.WINDOW_PREVIOUS:
                return game.getString(R.string.shortcut_label_window_previous);
            case ShortcutRailConfiguration.TASK_VIEW:
                return game.getString(R.string.shortcut_label_task_view);
            case ShortcutRailConfiguration.SHOW_DESKTOP:
                return game.getString(R.string.shortcut_label_show_desktop);
            case ShortcutRailConfiguration.CLOSE_WINDOW:
                return game.getString(R.string.shortcut_label_close_window);
            case ShortcutRailConfiguration.TASK_MANAGER:
                return game.getString(R.string.shortcut_label_task_manager);
            case ShortcutRailConfiguration.COPY:
                return game.getString(R.string.shortcut_label_copy);
            case ShortcutRailConfiguration.PASTE:
                return game.getString(R.string.shortcut_label_paste);
            case ShortcutRailConfiguration.UNDO:
                return game.getString(R.string.shortcut_label_undo);
            case ShortcutRailConfiguration.ESCAPE:
                return "Esc";
            case ShortcutRailConfiguration.KEYBOARD:
                return game.getString(R.string.shortcut_label_keyboard);
            default:
                return "?";
        }
    }

    int getShortcutRailDescription(String action) {
        switch (action) {
            case ShortcutRailConfiguration.WINDOW_NEXT:
                return R.string.shortcut_action_window_next;
            case ShortcutRailConfiguration.WINDOW_PREVIOUS:
                return R.string.shortcut_action_window_previous;
            case ShortcutRailConfiguration.TASK_VIEW:
                return R.string.shortcut_action_task_view;
            case ShortcutRailConfiguration.SHOW_DESKTOP:
                return R.string.shortcut_action_show_desktop;
            case ShortcutRailConfiguration.CLOSE_WINDOW:
                return R.string.shortcut_action_close_window;
            case ShortcutRailConfiguration.TASK_MANAGER:
                return R.string.shortcut_action_task_manager;
            case ShortcutRailConfiguration.COPY:
                return R.string.shortcut_action_copy;
            case ShortcutRailConfiguration.PASTE:
                return R.string.shortcut_action_paste;
            case ShortcutRailConfiguration.UNDO:
                return R.string.shortcut_action_undo;
            case ShortcutRailConfiguration.ESCAPE:
                return R.string.shortcut_action_escape;
            case ShortcutRailConfiguration.KEYBOARD:
                return R.string.shortcut_action_keyboard;
            default:
                return R.string.title_shortcut_rail_actions;
        }
    }

    int getShortcutRailKeyCode(String action) {
        ShortcutChord chord = game.keySettings.chord(action);
        return chord == null ? KeyEvent.KEYCODE_UNKNOWN : chord.getKeyCode();
    }

    byte getShortcutRailModifiers(String action) {
        ShortcutChord chord = game.keySettings.chord(action);
        return chord == null ? 0 : chord.getModifiers();
    }

    void beginShortcutRailChord(String action) {
        releaseActiveShortcutRailChord();
        int keyCode = getShortcutRailKeyCode(action);
        if (keyCode == KeyEvent.KEYCODE_UNKNOWN || game.conn == null || game.keyboardTranslator == null) {
            LimeLog.warning("Unable to map shortcut rail action: " + action);
            return;
        }

        byte modifiers = getShortcutRailModifiers(action);
        sendShortcutModifiers(Game.RAIL_KEYS, modifiers, true);
        if (!sendTranslatedShortcutKey(Game.RAIL_KEYS, keyCode, KeyboardPacket.KEY_DOWN)) {
            sendShortcutModifiers(Game.RAIL_KEYS, modifiers, false);
            return;
        }

        game.activeShortcutRailAction = action;
        game.activeShortcutRailKeyCode = keyCode;
        game.activeShortcutRailModifiers = modifiers;
    }

    void releaseShortcutRailChord(String action) {
        if (action.equals(game.activeShortcutRailAction)) {
            releaseActiveShortcutRailChord();
        }
    }

    void flushPendingRightDockChordRelease() {
        if (pendingRightDockRelease == null) {
            return;
        }
        if (game.streamView != null) {
            game.streamView.removeCallbacks(pendingRightDockRelease);
        }
        pendingRightDockRelease = null;
        if ("__right_dock__".equals(game.activeShortcutRailAction)) {
            releaseActiveShortcutRailChord();
        }
    }

    void releaseActiveShortcutRailChord() {
        if (pendingRightDockRelease != null && game.streamView != null) {
            game.streamView.removeCallbacks(pendingRightDockRelease);
        }
        pendingRightDockRelease = null;
        if (game.activeShortcutRailKeyCode == KeyEvent.KEYCODE_UNKNOWN) {
            return;
        }

        if (game.conn != null && game.keyboardTranslator != null) {
            sendTranslatedShortcutKey(Game.RAIL_KEYS, game.activeShortcutRailKeyCode, KeyboardPacket.KEY_UP);
            sendShortcutModifiers(Game.RAIL_KEYS, game.activeShortcutRailModifiers, false);
        }
        game.activeShortcutRailAction = null;
        game.activeShortcutRailKeyCode = KeyEvent.KEYCODE_UNKNOWN;
        game.activeShortcutRailModifiers = 0;
    }

    void sendShortcutModifiers(int owner, byte modifiers, boolean down) {
        int[] keyCodes = {
                KeyEvent.KEYCODE_CTRL_LEFT,
                KeyEvent.KEYCODE_SHIFT_LEFT,
                KeyEvent.KEYCODE_ALT_LEFT,
                KeyEvent.KEYCODE_META_LEFT
        };
        byte[] masks = {
                KeyboardPacket.MODIFIER_CTRL,
                KeyboardPacket.MODIFIER_SHIFT,
                KeyboardPacket.MODIFIER_ALT,
                KeyboardPacket.MODIFIER_META
        };

        if (down) {
            for (int index = 0; index < keyCodes.length; index++) {
                if ((modifiers & masks[index]) != 0) {
                    sendTranslatedShortcutKey(owner, keyCodes[index], KeyboardPacket.KEY_DOWN);
                }
            }
        } else {
            for (int index = keyCodes.length - 1; index >= 0; index--) {
                if ((modifiers & masks[index]) != 0) {
                    sendTranslatedShortcutKey(owner, keyCodes[index], KeyboardPacket.KEY_UP);
                }
            }
        }
    }

    boolean sendTranslatedShortcutKey(int owner, int androidKeyCode, byte direction) {
        short translated = game.keyboardTranslator.translate(androidKeyCode, -1);
        if (translated == 0) {
            LimeLog.warning("Unable to map shortcut key: " + androidKeyCode);
            return false;
        }
        game.sendOwnedKey(owner, androidKeyCode, androidKeyCode, translated, direction == KeyboardPacket.KEY_DOWN, (byte) 0, null);
        return true;
    }

    void setShortcutRailOpen(boolean open, boolean animate) {
        if (game.usesBottomShortcuts()) return;
        if (!game.prefConfig.shortcutRailEnabled || game.isHidingOverlays ||
                game.shortcutRail == null || game.shortcutRailHandle == null) {
            return;
        }

        game.shortcutRail.animate().cancel();
        game.shortcutRailHandle.animate().cancel();
        if (open && game.streamMenuOpen) game.setStreamMenuOpen(false, false);
        game.shortcutRailOpen = open;
        game.resetGyroMouse();
        if (open) {
            game.releaseForwardedKeys();
            game.neutralizeRemoteGamepads();
            if (game.virtualKeyOverlay != null) game.virtualKeyOverlay.releaseAllInputs();
            game.streamView.invalidateInputSession();
        }
        game.onOverlayFocusChanged();
        game.syncKeyboardOwner();
        int travel = game.shortcutRail.getWidth() > 0 ? game.shortcutRail.getWidth() : game.dpToPixels(190);
        if (open) {
            game.shortcutRailHandle.setVisibility(View.GONE);
            game.shortcutRail.setVisibility(View.VISIBLE);
            game.shortcutRail.setTranslationX(animate ? travel : 0);
            game.shortcutRail.animate()
                    .translationX(0)
                    .setDuration(animate ? 180 : 0)
                    .setInterpolator(new DecelerateInterpolator())
                    .start();
        } else if (animate && game.shortcutRail.getVisibility() == View.VISIBLE) {
            game.shortcutRail.animate()
                    .translationX(travel)
                    .setDuration(160)
                    .setInterpolator(new DecelerateInterpolator())
                    .withEndAction(() -> {
                        if (game.shortcutRailOpen || game.isFinishing() || game.isDestroyed()) return;
                        game.shortcutRail.setVisibility(View.GONE);
                        game.shortcutRail.setTranslationX(0);
                        if (!game.isHidingOverlays) {
                            game.shortcutRailHandle.setVisibility(
                                    StreamLayout.rightDockEnabled(game.layoutPrefs) ? View.VISIBLE : View.GONE);
                        }
                    })
                    .start();
        } else {
            game.shortcutRail.setVisibility(View.GONE);
            game.shortcutRail.setTranslationX(0);
            game.shortcutRailHandle.setVisibility(
                    StreamLayout.rightDockEnabled(game.layoutPrefs) ? View.VISIBLE : View.GONE);
        }
        updateStreamOverlayScrim();
    }

    void updateStreamOverlayScrim() {
        game.updateMicControls();
        if (game.streamOverlayScrim != null) {
            game.streamOverlayScrim.setVisibility(game.streamMenuOpen || game.shortcutRailOpen
                    ? View.VISIBLE : View.GONE);
        }
    }

    void restoreShortcutRailVisibility() {
        boolean showRightDock = !game.isHidingOverlays && StreamLayout.rightDockEnabled(game.layoutPrefs);
        View dockContainer = game.rightDockContainer();
        if (game.usesBottomShortcuts()) {
            if (dockContainer != null) dockContainer.setVisibility(showRightDock ? View.VISIBLE : View.GONE);
            return;
        }
        if (dockContainer != null) {
            dockContainer.setVisibility(game.shortcutRailOpen || !showRightDock ? View.GONE : View.VISIBLE);
        }
        if (game.shortcutRail == null || game.shortcutRailHandle == null ||
                !game.prefConfig.shortcutRailEnabled ||
                ShortcutRailConfiguration.orderedSelection(game.prefConfig.shortcutRailActions).isEmpty()) {
            if (game.shortcutRail != null) game.shortcutRail.setVisibility(View.GONE);
            if (game.shortcutRailTrigger != null) game.shortcutRailTrigger.setVisibility(View.GONE);
            return;
        }

        game.shortcutRail.setVisibility(game.shortcutRailOpen ? View.VISIBLE : View.GONE);
        game.shortcutRail.setTranslationX(0);
        if (game.shortcutRailHandle != dockContainer) {
            game.shortcutRailHandle.setVisibility(game.shortcutRailOpen || !showRightDock ? View.GONE : View.VISIBLE);
        }
    }
}
