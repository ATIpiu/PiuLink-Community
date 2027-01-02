package com.limelight;

import static org.junit.Assert.*;
import androidx.lifecycle.Lifecycle;
import androidx.test.core.app.ActivityScenario;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.preferences.AddComputerManually;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.concurrent.atomic.*;
import org.junit.Test;

public class ApprovalLifecycleDeviceTest {
    @Test public void shortBackgroundTripPreservesOnlyCurrentSessionCallbacks() throws Exception {
        var inst = InstrumentationRegistry.getInstrumentation();
        AtomicReference<AddComputerManually> form = new AtomicReference<>();
        Field worker = AddComputerManually.class.getDeclaredField("addThread");
        Field timeout = AddComputerManually.class.getDeclaredField("expireStoppedApproval");
        Method dispatch = AddComputerManually.class.getDeclaredMethod("dispatchApproval", Runnable.class);
        worker.setAccessible(true);
        timeout.setAccessible(true);
        dispatch.setAccessible(true);
        AtomicInteger delivered = new AtomicInteger();
        try (ActivityScenario<AddComputerManually> scenario = ActivityScenario.launch(AddComputerManually.class)) {
            scenario.onActivity(form::set);
            Thread simulated = new Thread(() -> {}, "synthetic-approval");
            worker.set(form.get(), simulated);
            scenario.moveToState(Lifecycle.State.CREATED);
            assertSame(simulated, worker.get(form.get()));
            dispatch.invoke(form.get(), (Runnable) delivered::incrementAndGet);
            inst.waitForIdleSync();
            assertEquals(0, delivered.get());
            scenario.moveToState(Lifecycle.State.RESUMED);
            assertEquals(1, delivered.get());
            scenario.moveToState(Lifecycle.State.CREATED);
            dispatch.invoke(form.get(), (Runnable) delivered::incrementAndGet);
            inst.runOnMainSync((Runnable) timeout.get(form.get()));
            assertNull(worker.get(form.get()));
            scenario.moveToState(Lifecycle.State.RESUMED);
            assertEquals(1, delivered.get());
        }
    }
}
