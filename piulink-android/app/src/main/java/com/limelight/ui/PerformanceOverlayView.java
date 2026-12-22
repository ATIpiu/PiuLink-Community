package com.limelight.ui;

import android.content.Context;
import android.graphics.Typeface;
import android.text.TextUtils;
import android.util.AttributeSet;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.binding.video.PerformanceOverlayData;

import java.util.List;

/** Compact multi-column performance table drawn inside a dark translucent card. */
public final class PerformanceOverlayView extends LinearLayout {
    private static final int COLOR_LABEL = 0xFF93A5BA;
    private static final int COLOR_VALUE = 0xFFE6F4EA;
    private static final int COLOR_DETAIL = 0xFF9FD9AF;
    private static final int COLOR_FOOTER = 0xFFA7B7C7;
    private static final int COLOR_DIVIDER = 0x26FFFFFF;
    private boolean structuredRows;

    public PerformanceOverlayView(Context context, AttributeSet attrs) {
        super(context, attrs);
        setOrientation(VERTICAL);
        setClipToOutline(true);
        setClickable(false);
        setFocusable(false);
    }

    public boolean hasRows() {
        return getChildCount() > 0;
    }

    public boolean hasStructuredRows() {
        return structuredRows;
    }

    /** Plain-text fallback used by the 3-mode HUD ticker. */
    public void setText(CharSequence text) {
        removeAllViews();
        structuredRows = false;
        if (text == null || text.length() == 0) return;
        TextView body = makeText(10.5f, COLOR_VALUE, Typeface.DEFAULT);
        body.setText(text);
        body.setLineSpacing(dp(1.5f), 1f);
        addView(body, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT));
    }

    public void setRows(List<PerformanceOverlayData.Row> rows, List<String> footers) {
        removeAllViews();
        structuredRows = false;
        if (rows == null) return;
        for (PerformanceOverlayData.Row row : rows) {
            addRow(row.label, row.value, row.detail);
        }
        if (footers != null && !footers.isEmpty()) {
            View divider = new View(getContext());
            divider.setBackgroundColor(COLOR_DIVIDER);
            LayoutParams dividerLp = new LayoutParams(LayoutParams.MATCH_PARENT,
                    Math.max(1, dp(0.6f)));
            dividerLp.topMargin = dp(3f);
            dividerLp.bottomMargin = dp(3f);
            addView(divider, dividerLp);
            for (int i = 0; i < footers.size(); i++) {
                String footer = footers.get(i);
                if (footer == null || footer.trim().isEmpty()) continue;
                TextView footerTitle = makeText(9.5f, COLOR_FOOTER, Typeface.DEFAULT);
                footerTitle.setText(footer);
                footerTitle.setMaxLines(2);
                footerTitle.setEllipsize(TextUtils.TruncateAt.END);
                LayoutParams footerLp = new LayoutParams(LayoutParams.MATCH_PARENT,
                        LayoutParams.WRAP_CONTENT);
                footerLp.topMargin = i == 0 ? 0 : dp(1f);
                addView(footerTitle, footerLp);
            }
        }
        structuredRows = getChildCount() > 0;
    }

    private void addRow(String labelText, String valueText, String detailText) {
        LinearLayout line = new LinearLayout(getContext());
        line.setOrientation(HORIZONTAL);
        line.setGravity(Gravity.CENTER_VERTICAL);
        line.setPadding(0, dp(2.2f), 0, dp(2.2f));

        TextView label = makeText(10f, COLOR_LABEL, Typeface.DEFAULT_BOLD);
        label.setText(labelText);
        label.setSingleLine(true);
        label.setEllipsize(TextUtils.TruncateAt.END);
        LayoutParams labelLp = new LayoutParams(dp(38f), LayoutParams.WRAP_CONTENT);
        line.addView(label, labelLp);

        TextView value = makeText(11f, COLOR_VALUE, Typeface.DEFAULT);
        value.setText(valueText);
        value.setSingleLine(true);
        value.setEllipsize(TextUtils.TruncateAt.MIDDLE);
        LayoutParams valueLp = new LayoutParams(0, LayoutParams.WRAP_CONTENT, 1.12f);
        valueLp.leftMargin = dp(2f);
        line.addView(value, valueLp);

        TextView detail = makeText(10.5f, COLOR_DETAIL, Typeface.DEFAULT);
        detail.setText(detailText);
        detail.setSingleLine(true);
        detail.setEllipsize(TextUtils.TruncateAt.END);
        LayoutParams detailLp = new LayoutParams(0, LayoutParams.WRAP_CONTENT, 1.7f);
        detailLp.leftMargin = dp(8f);
        line.addView(detail, detailLp);

        addView(line, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT));
    }

    private TextView makeText(float sp, int color, Typeface typeface) {
        TextView tv = new TextView(getContext());
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        tv.setTextColor(color);
        tv.setTypeface(typeface);
        tv.setIncludeFontPadding(false);
        tv.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        return tv;
    }

    private int dp(float value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}