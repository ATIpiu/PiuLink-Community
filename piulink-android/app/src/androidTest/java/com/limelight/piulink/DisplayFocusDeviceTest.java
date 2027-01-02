package com.limelight.piulink;

import static org.junit.Assert.*;
import android.app.AlertDialog;
import android.view.KeyEvent;
import android.widget.*;
import androidx.test.core.app.ActivityScenario;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.R;
import com.limelight.preferences.AddComputerManually;
import java.util.concurrent.atomic.AtomicReference;
import org.junit.Test;

public class DisplayFocusDeviceTest {
    @Test public void customRowsAndApplyButtonUseVisibleTvFocus() {
        var runner = InstrumentationRegistry.getInstrumentation();
        var popup = new AtomicReference<AlertDialog>();
        var rows = new AtomicReference<ListView>();
        var action = new AtomicReference<Button>();
        try (ActivityScenario<AddComputerManually> scenario = ActivityScenario.launch(AddComputerManually.class)) {
            scenario.onActivity(host -> {
                LinearLayout body = new LinearLayout(host);
                body.setOrientation(LinearLayout.VERTICAL);
                ListView list = new ListView(host);
                list.setAdapter(new ArrayAdapter<>(host, R.layout.detail_sheet_option, new String[]{"A", "B"}));
                rows.set(list);
                body.addView(list, new LinearLayout.LayoutParams(-1, 240));
                Button apply = new Button(host);
                apply.setText("Apply");
                apply.setFocusableInTouchMode(true);
                apply.setBackgroundResource(R.drawable.bg_dialog_primary);
                action.set(apply);
                body.addView(apply);
                AlertDialog dialog = new AlertDialog.Builder(host).setView(body).create();
                popup.set(dialog);
                MonitorSelection.installTvDialogNavigation(dialog, list, apply, 1);
                dialog.show();
            });
            runner.waitForIdleSync();
            // An instrumentation-launched Activity starts in touch mode even on a TV AVD.
            // Enter D-pad navigation before asking ListView to select a keyboard row.
            runner.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_UP);
            runner.waitForIdleSync();
            scenario.onActivity(host -> {
                ListView list = rows.get();
                list.setFocusableInTouchMode(true);
                list.requestFocus();
                list.setSelection(1);
                list.setSelectionFromTop(1, 0);
            });
            runner.waitForIdleSync();
            scenario.onActivity(host -> {
                try {
                    ListView list = rows.get();
                    var selector = list.getSelector();
                    selector.setState(new int[]{});
                    var plain = selector.getCurrent();
                    selector.setState(new int[]{android.R.attr.state_focused});
                    assertNotSame(plain, selector.getCurrent());
                    assertEquals(1, list.getSelectedItemPosition());
                    assertTrue(list.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN)));
                    assertTrue(action.get().hasFocus());
                } finally {
                    popup.get().dismiss();
                }
            });
        }
    }
}
