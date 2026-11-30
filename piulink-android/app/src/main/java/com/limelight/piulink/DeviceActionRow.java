package com.limelight.piulink;

import android.content.Context;
import android.util.AttributeSet;
import android.view.View;
import android.widget.LinearLayout;

/** Keep secondary actions together if their actual translated labels fit. */
public final class DeviceActionRow extends LinearLayout {
    public DeviceActionRow(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    @Override protected void onMeasure(int width, int height) {
        int needed = getPaddingLeft() + getPaddingRight();
        int visible = 0;
        for (int i = 0; i < getChildCount(); i++) {
            View child = getChildAt(i);
            if (child.getVisibility() == GONE) continue;
            child.measure(MeasureSpec.UNSPECIFIED, MeasureSpec.UNSPECIFIED);
            needed += child.getMeasuredWidth();
            visible++;
        }
        setOrientation(MeasureSpec.getMode(width) != MeasureSpec.UNSPECIFIED && needed > MeasureSpec.getSize(width)
                ? VERTICAL : HORIZONTAL);
        super.onMeasure(width, height);
        if (visible == 0) setMeasuredDimension(getMeasuredWidth(), 0);
    }
}
