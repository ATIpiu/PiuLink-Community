package com.limelight;

import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.ui.StreamView;
import org.junit.Test;
import static org.junit.Assert.*;

public final class InputSessionDeviceTest {
    @Test public void overlayInvalidationRequiresFreshImeAndRejectsLateText() {
        var inst = InstrumentationRegistry.getInstrumentation();
        inst.runOnMainSync(() -> {
            StreamView view = new StreamView(inst.getTargetContext());
            StringBuilder delivered = new StringBuilder();
            view.setInputCallbacks(new StreamView.InputCallbacks() {
                public boolean handleKeyUp(KeyEvent event) { return false; }
                public boolean handleKeyDown(KeyEvent event) { return false; }
                public void handleTextInput(CharSequence text) { delivered.append(text); }
            });
            view.setTextInputEnabled(true);
            InputConnection previous = view.onCreateInputConnection(new EditorInfo());
            assertFalse(view.needsInputRestart());
            view.invalidateInputSession();
            assertTrue(view.needsInputRestart());
            previous.commitText("old", 1);
            InputConnection fresh = view.onCreateInputConnection(new EditorInfo());
            assertFalse(view.needsInputRestart());
            fresh.commitText("中A", 1);
            assertEquals("中A", delivered.toString());
            view.setTextInputEnabled(false);
            assertFalse(view.needsInputRestart());
        });
    }
}
