package com.limelight.piulink.virtualkeys;

import android.content.Context;
import android.util.AttributeSet;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

/**
 * Full-screen container for virtual keys that only claims touches landing on an interactive
 * child. Touches on empty areas (or additional fingers outside any key) fall through to the
 * stream view underneath so the user can keep moving the mouse while holding a virtual key.
 */
public final class VirtualKeysLayer extends FrameLayout {
    public VirtualKeysLayer(Context context) {
        super(context);
    }

    public VirtualKeysLayer(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    public VirtualKeysLayer(Context context, AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
            int index = event.getActionIndex();
            if (!isTouchOnChild(event.getX(index), event.getY(index))) {
                return false;
            }
        }
        return super.dispatchTouchEvent(event);
    }

    private boolean isTouchOnChild(float x, float y) {
        for (int i = getChildCount() - 1; i >= 0; i--) {
            View child = getChildAt(i);
            if (child.getVisibility() != VISIBLE) continue;
            float left = child.getX();
            float top = child.getY();
            if (x >= left && y >= top && x < left + child.getWidth() && y < top + child.getHeight()) {
                return true;
            }
        }
        return false;
    }
}
