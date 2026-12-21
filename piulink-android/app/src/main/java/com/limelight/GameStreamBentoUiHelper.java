package com.limelight;

import android.content.Intent;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.view.Gravity;
import android.view.View;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.Switch;
import android.widget.TextView;

import androidx.core.content.ContextCompat;

import com.limelight.preferences.StreamSettings;
import com.limelight.utils.FluidMotion;

/**
 * Reusable Bento-style stream menu widget builders extracted from {@link Game}.
 */
final class GameStreamBentoUiHelper {
    private GameStreamBentoUiHelper() { }

    static LinearLayout createSection(Game game, LinearLayout page, int headerResource) {
        TextView header = new TextView(game);
        header.setText(headerResource);
        header.setTextColor(ContextCompat.getColor(game, R.color.plan_b_stream_accent));
        header.setTextSize(11.5f);
        header.setLetterSpacing(0.04f);
        header.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        header.setPaddingRelative(game.dpToPixels(4), page.getChildCount() == 0 ? game.dpToPixels(2) : game.dpToPixels(8),
                game.dpToPixels(4), game.dpToPixels(6));
        if (Build.VERSION.SDK_INT >= 28) header.setAccessibilityHeading(true);
        page.addView(header, new LinearLayout.LayoutParams(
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
        if (card.getChildCount() > 0) addDivider(game, card);
        TextView button = new TextView(game);
        button.setText(textResource);
        Drawable icon = game.getDrawable(iconResource).mutate();
        int iconSize = game.dpToPixels(20);
        icon.setBounds(0, 0, iconSize, iconSize);
        icon.setTint(ContextCompat.getColor(game, R.color.plan_b_stream_accent));
        Drawable chevron = null;
        if (showChevron) {
            chevron = game.getDrawable(R.drawable.ic_section_next).mutate();
            int chevronSize = game.dpToPixels(12);
            chevron.setBounds(0, 0, chevronSize, chevronSize);
            chevron.setTint(0x80B8CBD9);
        }
        button.setCompoundDrawablesRelative(icon, null, chevron, null);
        button.setCompoundDrawablePadding(game.dpToPixels(12));
        button.setContentDescription(game.getString(textResource));
        button.setTextColor(ContextCompat.getColor(game, R.color.plan_b_stream_text_primary));
        button.setTextSize(14.5f);
        button.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        button.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        button.setBackgroundResource(game.television ? R.drawable.bg_tv_rail_button : R.drawable.bg_stream_bento_row);
        button.setClickable(true);
        button.setFocusable(true);
        button.setFocusableInTouchMode(false);
        button.setDefaultFocusHighlightEnabled(false);
        button.setPaddingRelative(game.dpToPixels(14), game.dpToPixels(10), game.dpToPixels(14), game.dpToPixels(10));
        button.setMinHeight(game.dpToPixels(48));
        button.setOnClickListener(clickListener);
        card.addView(button, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        return button;
    }

    static Switch addSwitch(Game game, LinearLayout card, int label, boolean checked) {
        if (card.getChildCount() > 0) addDivider(game, card);
        Switch toggle = new Switch(game);
        toggle.setText(label);
        toggle.setTextColor(ContextCompat.getColor(game, R.color.plan_b_stream_text_primary));
        toggle.setTextSize(14.5f);
        toggle.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        toggle.setMinHeight(game.dpToPixels(48));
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

        TextView settingsLink = new TextView(game);
        settingsLink.setText(R.string.stream_quick_settings);
        settingsLink.setTextColor(ContextCompat.getColor(game, R.color.plan_b_stream_accent));
        settingsLink.setTextSize(13.5f);
        settingsLink.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        settingsLink.setSingleLine(true);
        settingsLink.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        settingsLink.setMinHeight(game.dpToPixels(38));
        settingsLink.setPaddingRelative(game.dpToPixels(4), 0, game.dpToPixels(8), 0);
        Drawable chevron = game.getDrawable(R.drawable.ic_section_next).mutate();
        int chevronSize = game.dpToPixels(11);
        chevron.setBounds(0, 0, chevronSize, chevronSize);
        chevron.setTint(ContextCompat.getColor(game, R.color.plan_b_stream_accent));
        settingsLink.setCompoundDrawablesRelative(null, null, chevron, null);
        settingsLink.setCompoundDrawablePadding(game.dpToPixels(5));
        settingsLink.setClickable(true);
        settingsLink.setFocusable(true);
        settingsLink.setOnClickListener(v -> {
            game.setStreamMenuOpen(false, false);
            game.startActivity(new Intent(game, StreamSettings.class));
        });
        row.addView(settingsLink, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, game.dpToPixels(38)));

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
        pill.setMinimumHeight(game.dpToPixels(38));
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
        LinearLayout.LayoutParams iconLp = new LinearLayout.LayoutParams(game.dpToPixels(16), game.dpToPixels(16));
        iconLp.setMarginEnd(game.dpToPixels(6));
        pill.addView(iconView, iconLp);

        TextView label = new TextView(game);
        label.setText(R.string.stream_tab_exit);
        label.setTextColor(roseText);
        label.setTextSize(13.5f);
        label.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        label.setSingleLine(true);
        pill.addView(label, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        row.addView(pill, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, game.dpToPixels(38)));
        footer.addView(row, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        return pill;
    }
}
