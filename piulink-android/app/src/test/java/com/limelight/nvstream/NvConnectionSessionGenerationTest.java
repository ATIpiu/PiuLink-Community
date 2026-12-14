package com.limelight.nvstream;

import org.junit.Test;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class NvConnectionSessionGenerationTest {
    @Test
    public void freshSessionInvalidatesPreviousGenerationForLateCleanup() {
        long firstSession = NvConnection.nextSessionGeneration();
        assertTrue(NvConnection.isSessionGenerationCurrent(firstSession));

        long retrySameApp = NvConnection.nextSessionGeneration();
        assertFalse("Late cleanup from previous session must see stale generation",
                NvConnection.isSessionGenerationCurrent(firstSession));
        assertTrue("Fresh retry session must be current",
                NvConnection.isSessionGenerationCurrent(retrySameApp));
        assertFalse("Zero generation is never current",
                NvConnection.isSessionGenerationCurrent(0L));
    }
}
