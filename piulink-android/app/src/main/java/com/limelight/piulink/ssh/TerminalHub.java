package com.limelight.piulink.ssh;
import com.limelight.utils.ThemedActivity;
import android.os.Bundle;
public final class TerminalHub extends ThemedActivity {
    private TerminalPanel panel;
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        com.limelight.utils.UiHelper.setLocale(this);
        panel = new TerminalPanel(this, state == null ? getIntent().getStringExtra("host") : null);
        setContentView(panel);
        com.limelight.utils.UiHelper.notifyNewRootView(this);
        if (state != null) {
            panel.restoreState(state);
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        if (panel != null) {
            panel.saveState(outState);
        }
        super.onSaveInstanceState(outState);
    }

    @Override
    protected void onDestroy() {
        if (panel != null) {
            panel.dismissActiveDialog();
        }
        super.onDestroy();
    }

    @Override protected void onResume() { super.onResume(); panel.refresh(); }

    @Override
    public void finish() {
        super.finish();
        com.limelight.piulink.PiuLinkTransitions.applyBack(this);
    }
}