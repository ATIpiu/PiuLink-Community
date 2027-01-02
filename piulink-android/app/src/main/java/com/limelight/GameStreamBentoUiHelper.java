package com.limelight;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.os.Build;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.Switch;
import android.widget.TextView;

import androidx.core.content.ContextCompat;

import com.limelight.piulink.StreamHelpPopover;
import com.limelight.utils.FluidMotion;
import com.limelight.utils.UiHelper;

import java.util.Locale;

/**
 * Reusable Pearl Mist Dark Glass Bento widget builders for the in-stream control drawer.
 */
final class GameStreamBentoUiHelper {
    private GameStreamBentoUiHelper() { }

    static boolean isChineseLocale(Context context) {
        if (context == null) return true;
        Locale locale = UiHelper.currentLocale(context);
        if (locale == null) locale = Locale.getDefault();
        String lang = locale != null ? locale.getLanguage() : "";
        return lang != null && lang.toLowerCase(Locale.ROOT).startsWith("zh");
    }

    static StateListDrawable wrapWithFocusHighlight(Drawable normalBg, float density,
                                                    float cornerDp, boolean lightFill) {
        StateListDrawable states = new StateListDrawable();
        GradientDrawable focusedBg = lightFill
                ? new GradientDrawable(GradientDrawable.Orientation.TL_BR,
                        new int[]{0xFFACE6D8, 0xFF9CD4DF})
                : new GradientDrawable();
        if (!lightFill) {
            focusedBg.setColor(0x3B8EC5D0);
        }
        focusedBg.setCornerRadius(cornerDp * density);
        focusedBg.setStroke(Math.max(2, Math.round(2.2f * density)),
                lightFill ? 0xFFFFFFFF : 0xFFE0F7FA);
        states.addState(new int[]{android.R.attr.state_focused}, focusedBg);
        states.addState(new int[]{}, normalBg != null ? normalBg : new ColorDrawable(Color.TRANSPARENT));
        return states;
    }

    static GradientDrawable createGlacierPillDrawable(float density, float cornerDp) {
        GradientDrawable bg = new GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                new int[]{0xFF9AD8CA, 0xFF8EC5D0});
        bg.setCornerRadius(cornerDp * density);
        return bg;
    }

    static Drawable createFocusablePillDrawable(float density, float cornerDp, boolean active) {
        if (active) {
            return wrapWithFocusHighlight(createGlacierPillDrawable(density, cornerDp), density, cornerDp, true);
        }
        return wrapWithFocusHighlight(new ColorDrawable(Color.TRANSPARENT), density, cornerDp, false);
    }

    static GradientDrawable createInsetTrackDrawable(float density, float cornerDp) {
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0x8F081013);
        bg.setCornerRadius(cornerDp * density);
        bg.setStroke(Math.max(1, Math.round(density)), 0x12FFFFFF);
        return bg;
    }

    static LinearLayout createSection(Game game, LinearLayout page, int headerResource) {
        return createSectionWithHelp(game, page, headerResource, null);
    }

    static LinearLayout createSectionWithHelp(Game game, LinearLayout page, int headerResource,
                                              StreamHelpPopover.HelpTopic helpTopic) {
        LinearLayout headerRow = new LinearLayout(game);
        headerRow.setOrientation(LinearLayout.HORIZONTAL);
        headerRow.setGravity(Gravity.CENTER_VERTICAL);
        headerRow.setPaddingRelative(game.dpToPixels(4),
                page.getChildCount() == 0 ? game.dpToPixels(2) : game.dpToPixels(8),
                game.dpToPixels(4), game.dpToPixels(6));

        View accentBar = new View(game);
        GradientDrawable barBg = new GradientDrawable(
                GradientDrawable.Orientation.TOP_BOTTOM,
                new int[]{0xFF9AD8CA, 0xFF8EC5D0});
        barBg.setCornerRadius(game.dpToPixels(3));
        accentBar.setBackground(barBg);
        LinearLayout.LayoutParams barLp = new LinearLayout.LayoutParams(
                game.dpToPixels(3), game.dpToPixels(13));
        barLp.setMarginEnd(game.dpToPixels(7));
        headerRow.addView(accentBar, barLp);

        TextView header = new TextView(game);
        header.setText(headerResource);
        header.setTextColor(ContextCompat.getColor(game, R.color.plan_b_stream_text_secondary));
        header.setTextSize(12f);
        header.setLetterSpacing(0.03f);
        header.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        if (Build.VERSION.SDK_INT >= 28) header.setAccessibilityHeading(true);
        headerRow.addView(header, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        if (helpTopic != null) {
            TextView badge = StreamHelpPopover.createBadge(game, helpTopic);
            badge.setFocusable(false);
            LinearLayout.LayoutParams badgeLp = new LinearLayout.LayoutParams(
                    game.dpToPixels(19), game.dpToPixels(19));
            badgeLp.setMarginStart(game.dpToPixels(6));
            headerRow.addView(badge, badgeLp);
        }

        page.addView(headerRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        LinearLayout card = new LinearLayout(game);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackgroundResource(R.drawable.bg_stream_bento_card);
        card.setClipToOutline(true);
        LinearLayout.LayoutParams cardLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        cardLp.bottomMargin = game.dpToPixels(10);
        page.addView(card, cardLp);
        return card;
    }

    static void addDivider(Game game, LinearLayout card) {
        View divider = new View(game);
        divider.setTag("bento_divider");
        divider.setBackgroundColor(ContextCompat.getColor(game, R.color.plan_b_stream_bento_divider));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, Math.max(1, game.dpToPixels(1)));
        lp.setMarginStart(game.dpToPixels(14));
        lp.setMarginEnd(game.dpToPixels(14));
        card.addView(divider, lp);
    }

    static void syncCardDividers(LinearLayout card) {
        if (card == null) return;
        boolean seenVisibleRow = false;
        View pendingDivider = null;
        for (int i = 0; i < card.getChildCount(); i++) {
            View child = card.getChildAt(i);
            if ("bento_divider".equals(child.getTag())) {
                child.setVisibility(View.GONE);
                pendingDivider = child;
            } else if (child.getVisibility() == View.VISIBLE) {
                if (seenVisibleRow && pendingDivider != null) {
                    pendingDivider.setVisibility(View.VISIBLE);
                }
                seenVisibleRow = true;
                pendingDivider = null;
            }
        }
    }

    static TextView addRow(Game game, LinearLayout card, int iconResource, int textResource,
                           boolean showChevron, View.OnClickListener clickListener) {
        return addRowWithHelp(game, card, iconResource, textResource, showChevron, null, clickListener);
    }

    static TextView addRowWithHelp(Game game, LinearLayout card, int iconResource, int textResource,
                                   boolean showChevron, StreamHelpPopover.HelpTopic helpTopic,
                                   View.OnClickListener clickListener) {
        if (card.getChildCount() > 0) addDivider(game, card);
        TextView button = new TextView(game);
        button.setText(textResource);
        Drawable icon = game.getDrawable(iconResource).mutate();
        int iconSize = game.dpToPixels(18);
        icon.setBounds(0, 0, iconSize, iconSize);
        icon.setTint(ContextCompat.getColor(game, R.color.plan_b_stream_accent));
        Drawable chevron = null;
        if (showChevron) {
            chevron = game.getDrawable(R.drawable.ic_section_next).mutate();
            int chevronSize = game.dpToPixels(11);
            chevron.setBounds(0, 0, chevronSize, chevronSize);
            chevron.setTint(0x809AB3B7);
        }
        button.setCompoundDrawablesRelative(icon, null, chevron, null);
        button.setCompoundDrawablePadding(game.dpToPixels(10));
        button.setContentDescription(game.getString(textResource));
        button.setTextColor(ContextCompat.getColor(game, R.color.plan_b_stream_text_primary));
        button.setTextSize(13.5f);
        button.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        button.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        button.setBackgroundResource(game.television ? R.drawable.bg_tv_rail_button : R.drawable.bg_stream_bento_row);
        button.setClickable(true);
        button.setFocusable(true);
        button.setFocusableInTouchMode(false);
        button.setDefaultFocusHighlightEnabled(false);
        button.setPaddingRelative(game.dpToPixels(14), game.dpToPixels(10), game.dpToPixels(14), game.dpToPixels(10));
        button.setMinHeight(game.dpToPixels(46));
        button.setOnClickListener(clickListener);

        if (helpTopic == null) {
            card.addView(button, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        } else {
            LinearLayout row = new LinearLayout(game);
            row.setOrientation(LinearLayout.HORIZONTAL);
            row.setGravity(Gravity.CENTER_VERTICAL);
            row.addView(button, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
            TextView badge = StreamHelpPopover.createBadge(game, helpTopic);
            badge.setFocusable(false);
            LinearLayout.LayoutParams badgeLp = new LinearLayout.LayoutParams(
                    game.dpToPixels(19), game.dpToPixels(19));
            badgeLp.setMarginEnd(game.dpToPixels(12));
            row.addView(badge, badgeLp);
            card.addView(row, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        }
        return button;
    }

    static Switch addSwitch(Game game, LinearLayout card, int label, boolean checked) {
        if (card.getChildCount() > 0) addDivider(game, card);
        Switch toggle = new Switch(game);
        toggle.setText(label);
        toggle.setTextColor(ContextCompat.getColor(game, R.color.plan_b_stream_text_primary));
        toggle.setTextSize(13.5f);
        toggle.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        toggle.setMinHeight(game.dpToPixels(46));
        toggle.setChecked(checked);
        toggle.setShowText(false);
        toggle.setThumbDrawable(new ColorDrawable(Color.TRANSPARENT));
        toggle.setTrackDrawable(new ColorDrawable(Color.TRANSPARENT));
        toggle.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.bg_stream_capsule_switch, 0);
        toggle.setCompoundDrawablePadding(game.dpToPixels(12));
        toggle.setFocusable(true);
        toggle.setFocusableInTouchMode(false);
        toggle.setDefaultFocusHighlightEnabled(false);
        toggle.setBackgroundResource(game.television ? R.drawable.bg_tv_rail_button : R.drawable.bg_stream_bento_row);
        toggle.setPaddingRelative(game.dpToPixels(14), game.dpToPixels(10), game.dpToPixels(14), game.dpToPixels(10));
        FluidMotion.installPressSpring(toggle, 0.99f);
        card.addView(toggle, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        return toggle;
    }

    /** Compact Bento feature toggle tile with explicit ON/OFF status badge, aligned "?" help, title & subtitle. */
    static final class BentoFeatureTile {
        final LinearLayout root;
        private final View dot;
        private final TextView titleView;
        private final TextView subtitleView;
        private final TextView stateBadge;
        private final float density;
        private final boolean insetStyle;
        private final boolean zh;
        private boolean active;

        BentoFeatureTile(Game game, String title, String subtitle, boolean initialActive,
                         boolean insetStyle, StreamHelpPopover.HelpTopic helpTopic,
                         View.OnClickListener clickListener) {
            this.density = game.getResources().getDisplayMetrics().density;
            this.insetStyle = insetStyle;
            this.zh = isChineseLocale(game);

            root = new LinearLayout(game);
            root.setOrientation(LinearLayout.HORIZONTAL);
            root.setGravity(Gravity.CENTER_VERTICAL);
            root.setPadding(game.dpToPixels(12), game.dpToPixels(10), game.dpToPixels(12), game.dpToPixels(10));
            root.setClickable(true);
            root.setFocusable(true);
            root.setFocusableInTouchMode(false);
            root.setDefaultFocusHighlightEnabled(false);
            FluidMotion.installPressSpring(root, 0.96f);
            root.setOnClickListener(clickListener);

            dot = new View(game);
            LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(game.dpToPixels(8), game.dpToPixels(8));
            dotLp.setMarginEnd(game.dpToPixels(8));
            root.addView(dot, dotLp);

            LinearLayout textCol = new LinearLayout(game);
            textCol.setOrientation(LinearLayout.VERTICAL);

            LinearLayout titleRow = new LinearLayout(game);
            titleRow.setOrientation(LinearLayout.HORIZONTAL);
            titleRow.setGravity(Gravity.CENTER_VERTICAL);

            titleView = new TextView(game);
            titleView.setText(title);
            titleView.setSingleLine(true);
            titleView.setEllipsize(TextUtils.TruncateAt.END);
            titleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f);
            titleView.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
            titleRow.addView(titleView, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

            if (helpTopic != null) {
                TextView badge = StreamHelpPopover.createBadge(game, helpTopic);
                badge.setFocusable(false);
                LinearLayout.LayoutParams badgeLp = new LinearLayout.LayoutParams(
                        game.dpToPixels(19), game.dpToPixels(19));
                badgeLp.setMarginStart(game.dpToPixels(6));
                titleRow.addView(badge, badgeLp);
            }
            textCol.addView(titleRow, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

            subtitleView = new TextView(game);
            subtitleView.setText(subtitle);
            subtitleView.setSingleLine(true);
            subtitleView.setEllipsize(TextUtils.TruncateAt.END);
            subtitleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
            LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            subLp.topMargin = game.dpToPixels(2);
            textCol.addView(subtitleView, subLp);

            root.addView(textCol, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

            stateBadge = new TextView(game);
            stateBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
            stateBadge.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
            stateBadge.setGravity(Gravity.CENTER);
            stateBadge.setIncludeFontPadding(false);
            stateBadge.setPadding(game.dpToPixels(9), game.dpToPixels(4), game.dpToPixels(9), game.dpToPixels(4));
            LinearLayout.LayoutParams stateLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            stateLp.setMarginStart(game.dpToPixels(8));
            root.addView(stateBadge, stateLp);

            setActive(initialActive);
        }

        boolean isActive() {
            return active;
        }

        void setActive(boolean active) {
            this.active = active;
            root.setSelected(active);
            float cornerDp = insetStyle ? 12f : 14f;
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(cornerDp * density);
            GradientDrawable dotBg = new GradientDrawable();
            dotBg.setShape(GradientDrawable.OVAL);
            GradientDrawable pillBg = new GradientDrawable();
            pillBg.setCornerRadius(999f * density);
            if (active) {
                bg.setColor(0x298EC5D0);
                bg.setStroke(Math.max(1, Math.round(density)), 0x7A8EC5D0);
                dotBg.setColor(0xFF8EC5D0);
                titleView.setTextColor(0xFFFFFFFF);
                subtitleView.setTextColor(0xFF9AB3B7);
                pillBg.setColor(0xFF8EC5D0);
                stateBadge.setText(zh ? "已开启" : "ON");
                stateBadge.setTextColor(0xFF0B1C20);
            } else {
                bg.setColor(insetStyle ? 0x8F081013 : 0x14FFFFFF);
                bg.setStroke(Math.max(1, Math.round(density)), 0x1FFFFFFF);
                dotBg.setColor(0x4DFFFFFF);
                titleView.setTextColor(0xF2EDF5F3);
                subtitleView.setTextColor(0xFF8EA7AB);
                pillBg.setColor(0x22FFFFFF);
                stateBadge.setText(zh ? "已关闭" : "OFF");
                stateBadge.setTextColor(0xFF9AB3B7);
            }
            root.setBackground(wrapWithFocusHighlight(bg, density, cornerDp, false));
            dot.setBackground(dotBg);
            stateBadge.setBackground(pillBg);
        }
    }

    static LinearLayout addFeatureTilePair(Game game, LinearLayout parent,
                                           BentoFeatureTile left, BentoFeatureTile right,
                                           int horizontalPaddingDp, int topMarginDp, int bottomMarginDp) {
        LinearLayout column = new LinearLayout(game);
        column.setOrientation(LinearLayout.VERTICAL);
        int gap = game.dpToPixels(8);

        LinearLayout.LayoutParams leftLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        if (right != null) leftLp.bottomMargin = gap;
        column.addView(left.root, leftLp);

        if (right != null) {
            column.addView(right.root, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        }

        LinearLayout.LayoutParams colLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        colLp.setMargins(game.dpToPixels(horizontalPaddingDp), game.dpToPixels(topMarginDp),
                game.dpToPixels(horizontalPaddingDp), game.dpToPixels(bottomMarginDp));
        parent.addView(column, colLp);
        return column;
    }

    /** Compact positive toggle chip (lit = ON/visible, dim = OFF/hidden). */
    static final class BentoToggleChip {
        final TextView view;
        private final float density;
        private boolean active;

        BentoToggleChip(Game game, String label, boolean initialActive, View.OnClickListener clickListener) {
            this.density = game.getResources().getDisplayMetrics().density;
            view = new TextView(game);
            view.setText(label);
            view.setGravity(Gravity.CENTER);
            view.setSingleLine(true);
            view.setEllipsize(TextUtils.TruncateAt.END);
            view.setIncludeFontPadding(false);
            view.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
            view.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
            view.setMinHeight(game.dpToPixels(32));
            view.setPadding(game.dpToPixels(4), game.dpToPixels(6), game.dpToPixels(4), game.dpToPixels(6));
            view.setClickable(true);
            view.setFocusable(true);
            view.setFocusableInTouchMode(false);
            view.setDefaultFocusHighlightEnabled(false);
            FluidMotion.installPressSpring(view, 0.95f);
            view.setOnClickListener(clickListener);
            setActive(initialActive);
        }

        boolean isActive() {
            return active;
        }

        void setActive(boolean active) {
            this.active = active;
            view.setSelected(active);
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(9f * density);
            if (active) {
                bg.setColor(0x298EC5D0);
                bg.setStroke(Math.max(1, Math.round(density)), 0x7A8EC5D0);
                view.setTextColor(0xFFAEE3EC);
            } else {
                bg.setColor(0x0AFFFFFF);
                bg.setStroke(Math.max(1, Math.round(density)), 0x1AFFFFFF);
                view.setTextColor(0xFF7F979B);
            }
            view.setBackground(wrapWithFocusHighlight(bg, density, 9f, false));
        }
    }

    static void addChipRow(Game game, LinearLayout card, String headerLabel,
                           StreamHelpPopover.HelpTopic helpTopic, BentoToggleChip... chips) {
        if (card.getChildCount() > 0) addDivider(game, card);
        LinearLayout block = new LinearLayout(game);
        block.setOrientation(LinearLayout.VERTICAL);
        block.setPadding(game.dpToPixels(12), game.dpToPixels(10), game.dpToPixels(12), game.dpToPixels(10));

        LinearLayout headerRow = new LinearLayout(game);
        headerRow.setOrientation(LinearLayout.HORIZONTAL);
        headerRow.setGravity(Gravity.CENTER_VERTICAL);
        headerRow.setPadding(game.dpToPixels(2), 0, game.dpToPixels(2), game.dpToPixels(7));

        TextView title = new TextView(game);
        title.setText(headerLabel);
        title.setTextColor(0xFF9AB3B7);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        title.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        headerRow.addView(title, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        if (helpTopic != null) {
            TextView badge = StreamHelpPopover.createBadge(game, helpTopic);
            badge.setFocusable(false);
            LinearLayout.LayoutParams badgeLp = new LinearLayout.LayoutParams(
                    game.dpToPixels(18), game.dpToPixels(18));
            badgeLp.setMarginStart(game.dpToPixels(6));
            headerRow.addView(badge, badgeLp);
        }

        View spacer = new View(game);
        headerRow.addView(spacer, new LinearLayout.LayoutParams(0, 1, 1f));

        TextView legend = new TextView(game);
        legend.setText(isChineseLocale(game) ? "亮起 = 开启" : "Lit = ON");
        legend.setTextColor(0xFF8EA7AB);
        legend.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
        headerRow.addView(legend, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        block.addView(headerRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        LinearLayout chipRow = new LinearLayout(game);
        chipRow.setOrientation(LinearLayout.HORIZONTAL);
        int gap = game.dpToPixels(6);
        for (int i = 0; i < chips.length; i++) {
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
            if (i < chips.length - 1) lp.setMarginEnd(gap);
            chipRow.addView(chips[i].view, lp);
        }
        block.addView(chipRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        card.addView(block, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
    }

    static View addFooterExitPill(Game game, LinearLayout footer, View.OnClickListener clickListener) {
        footer.removeAllViews();
        View divider = new View(game);
        divider.setBackgroundColor(ContextCompat.getColor(game, R.color.plan_b_stream_hairline));
        LinearLayout.LayoutParams divLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, Math.max(1, game.dpToPixels(1)));
        divLp.bottomMargin = game.dpToPixels(10);
        footer.addView(divider, divLp);

        LinearLayout row = new LinearLayout(game);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);

        float density = game.getResources().getDisplayMetrics().density;
        TextView settingsLink = new TextView(game);
        settingsLink.setText(R.string.stream_quick_settings);
        settingsLink.setTextColor(0xFFA3BCC0);
        settingsLink.setTextSize(13f);
        settingsLink.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        settingsLink.setSingleLine(true);
        settingsLink.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        settingsLink.setMinHeight(game.dpToPixels(36));
        settingsLink.setPaddingRelative(game.dpToPixels(10), 0, game.dpToPixels(10), 0);
        Drawable chevron = game.getDrawable(R.drawable.ic_section_next).mutate();
        int chevronSize = game.dpToPixels(11);
        chevronSize = Math.max(1, chevronSize);
        chevron.setBounds(0, 0, chevronSize, chevronSize);
        chevron.setTint(0xFFA3BCC0);
        settingsLink.setCompoundDrawablesRelative(null, null, chevron, null);
        settingsLink.setCompoundDrawablePadding(game.dpToPixels(5));
        settingsLink.setBackground(wrapWithFocusHighlight(
                new ColorDrawable(Color.TRANSPARENT), density, 10f, false));
        settingsLink.setClickable(true);
        settingsLink.setFocusable(true);
        settingsLink.setFocusableInTouchMode(false);
        settingsLink.setDefaultFocusHighlightEnabled(false);
        settingsLink.setOnClickListener(v -> game.openInStreamSettings());
        row.addView(settingsLink, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, game.dpToPixels(36)));

        View spacer = new View(game);
        row.addView(spacer, new LinearLayout.LayoutParams(0, 1, 1f));

        LinearLayout pill = new LinearLayout(game);
        pill.setOrientation(LinearLayout.HORIZONTAL);
        pill.setGravity(Gravity.CENTER);
        pill.setBackgroundResource(game.television ? R.drawable.bg_tv_rail_button : R.drawable.bg_stream_danger_button);
        pill.setClickable(true);
        pill.setFocusable(true);
        pill.setFocusableInTouchMode(false);
        pill.setDefaultFocusHighlightEnabled(false);
        pill.setMinimumHeight(game.dpToPixels(36));
        pill.setPaddingRelative(game.dpToPixels(14), 0, game.dpToPixels(14), 0);
        pill.setContentDescription(game.getString(R.string.stream_tab_exit));
        FluidMotion.installPressSpring(pill, 0.97f);
        pill.setOnClickListener(clickListener);

        int roseText = ContextCompat.getColor(game, R.color.plan_b_stream_danger_pill_text);
        ImageView iconView = new ImageView(game);
        Drawable icon = game.getDrawable(R.drawable.ic_stream_disconnect).mutate();
        icon.setTint(roseText);
        iconView.setImageDrawable(icon);
        iconView.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams iconLp = new LinearLayout.LayoutParams(game.dpToPixels(15), game.dpToPixels(15));
        iconLp.setMarginEnd(game.dpToPixels(6));
        pill.addView(iconView, iconLp);

        TextView label = new TextView(game);
        label.setText(R.string.stream_tab_exit);
        label.setTextColor(roseText);
        label.setTextSize(13f);
        label.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        label.setSingleLine(true);
        pill.addView(label, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        row.addView(pill, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, game.dpToPixels(36)));
        footer.addView(row, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        return pill;
    }
}
