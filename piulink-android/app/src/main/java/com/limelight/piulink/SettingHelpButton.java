package com.limelight.piulink;

import android.content.Context;
import android.preference.Preference;
import android.util.AttributeSet;
import android.view.Gravity;
import android.view.View;
import android.view.ViewParent;
import android.widget.ListView;
import android.widget.TextView;
import com.limelight.R;

/** Expands the explanation without activating the preference or changing its value. */
public final class SettingHelpButton extends TextView {
    private TextView open;
    public SettingHelpButton(Context ctx, AttributeSet attrs) {
        super(ctx, attrs);
        setText("?");
        setTextSize(18);
        setGravity(Gravity.CENTER);
        setContentDescription(ctx.getString(R.string.setting_help_label));
        setFocusable(false);
        setOnClickListener(v -> {
            View row = this;
            ViewParent parent = getParent();
            while (parent instanceof View && !(parent instanceof ListView)) {
                row = (View)parent;
                parent = row.getParent();
            }
            if (!(parent instanceof ListView)) return;
            ListView list = (ListView)parent;
            int position = list.getPositionForView(this);
            if (position == ListView.INVALID_POSITION) return;
            Object entry = list.getItemAtPosition(position);
            if (!(entry instanceof Preference)) return;
            int why = SettingExplanations.forKey(((Preference)entry).getKey());
            TextView text = row.findViewById(R.id.settingHelpText);
            if (why == 0 || text == null) return;
            text.setText(why);
            text.setVisibility(text.getVisibility() == VISIBLE ? GONE : VISIBLE);
            open = text;
        });
    }
    @Override protected void onDetachedFromWindow() {
        if (open != null) { open.setVisibility(GONE); open = null; }
        super.onDetachedFromWindow();
    }
}
