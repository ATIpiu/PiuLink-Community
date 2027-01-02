package com.limelight.computers;

import com.limelight.nvstream.http.ComputerDetails;
import java.lang.reflect.*;
import java.util.LinkedList;
import java.util.concurrent.*;
import org.junit.Test;
import static org.junit.Assert.*;

public class TupleLockDeviceTest {
    @Test public void discoveryWaitsForPollingAndInvalidatesOldPrecheck() throws Exception {
        ComputerManagerService service = new ComputerManagerService();
        Field f = ComputerManagerService.class.getDeclaredField("pollingTuples");
        f.setAccessible(true);
        LinkedList<PollingTuple> entries = (LinkedList<PollingTuple>) f.get(service);
        Method add = ComputerManagerService.class.getDeclaredMethod("addTuple", ComputerDetails.class, boolean.class);
        add.setAccessible(true);
        ComputerDetails old = new ComputerDetails();
        old.uuid = "00000000-0000-0000-0000-000000000007";
        old.name = "before";
        add.invoke(service, old, false);
        PollingTuple tuple = entries.getFirst();
        for (int i = 0; i < 20; i++) {
            ComputerDetails update = new ComputerDetails();
            update.uuid = old.uuid;
            update.name = "after" + i;
            FutureTask<Object> work = new FutureTask<>(() -> add.invoke(service, update, true));
            Thread writer = new Thread(work, "test-discovery");
            synchronized (tuple.networkLock) {
                tuple.precheckedGeneration = 10;
                writer.start();
                long until = System.nanoTime() + TimeUnit.SECONDS.toNanos(2);
                while (writer.getState() != Thread.State.BLOCKED && !work.isDone() && System.nanoTime() < until)
                    Thread.sleep(1);
                assertEquals(Thread.State.BLOCKED, writer.getState());
                assertEquals(10, tuple.precheckedGeneration);
            }
            work.get(2, TimeUnit.SECONDS);
            assertEquals(-1, tuple.precheckedGeneration);
            assertEquals(1, entries.size());
            assertEquals(update.name, tuple.computer.name);
        }
    }
}
