package com.limelight.piulink.transfer;

import static org.junit.Assert.*;
import org.junit.Test;

public class SessionTransferTokensTest {
    @Test public void normalizedHostAndNewProcess() {
        SessionTransferTokens tokens = new SessionTransferTokens();
        tokens.put(" A ", "mock");
        assertEquals("mock", tokens.get("a"));
        assertFalse(new SessionTransferTokens().hasAny());
    }

    @Test public void forgetDoesNotCrossHosts() {
        SessionTransferTokens tokens = new SessionTransferTokens();
        tokens.put("A", "old");
        tokens.put("a", "replacement");
        tokens.put("b", "second");
        assertEquals("replacement", tokens.get("A"));
        tokens.remove(" A ");
        assertNull(tokens.get("a"));
        assertEquals("second", tokens.get("B"));
        tokens.remove("b");
        assertFalse(tokens.hasAny());
    }
}
