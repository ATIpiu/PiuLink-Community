package com.limelight.binding.input.touch;

import android.app.Instrumentation;
import android.content.Context;
import android.view.View;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import org.junit.Test;
import static org.junit.Assert.assertEquals;

public class AbsoluteTouchDeviceTest {
    @Test public void movementThresholdUsesPhysicalPixelsAtFourTimesZoom() {
        Instrumentation inst = InstrumentationRegistry.getInstrumentation();
        inst.runOnMainSync(() -> {
            View view = new View(inst.getTargetContext());
            AbsoluteTouchContext touch = new AbsoluteTouchContext(null, 0, view, () -> {}, (x,y) -> {}, null);
            try {
                java.lang.reflect.Method distance = AbsoluteTouchContext.class.getDeclaredMethod(
                        "distanceExceeds", int.class, int.class, double.class);
                distance.setAccessible(true);
                for (int scale : new int[]{1, 2, 4}) {
                    view.setScaleX(scale);
                    view.setScaleY(scale);
                    assertEquals(false, distance.invoke(touch, 20 / scale, 0, 20d));
                    assertEquals(true, distance.invoke(touch, 0, 24 / scale, 20d));
                }
            } catch (ReflectiveOperationException ex) { throw new AssertionError(ex); }
        });
    }

    @Test public void quickDoubleTapProducesTwoDistinctClicks() {
        Instrumentation instrumentation = InstrumentationRegistry.getInstrumentation();
        StringBuilder buttons = new StringBuilder();
        instrumentation.runOnMainSync(() -> {
            Context context = instrumentation.getTargetContext();
            NvConnection connection = new NvConnection(context, null, 0, "", new StreamConfiguration.Builder().build(), null, null, "") {
                @Override public void sendMousePosition(short x, short y, short width, short height) {}
                @Override public void sendMouseButtonDown(byte button) { buttons.append('D'); }
                @Override public void sendMouseButtonUp(byte button) { buttons.append('U'); }
            };
            AbsoluteTouchContext touch = new AbsoluteTouchContext(connection, 0, new View(context), () -> {}, (x, y) -> {}, null);
            touch.touchDownEvent(10, 10, 1000, true);
            touch.touchUpEvent(10, 10, 1020);
            touch.touchDownEvent(10, 10, 1050, true);
            touch.touchUpEvent(10, 10, 1070);
            touch.cancelTouch();
        });
        assertEquals("DUDU", buttons.toString());
    }
}
