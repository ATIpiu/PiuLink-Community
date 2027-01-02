package com.limelight.piulink.transfer;

import android.content.SharedPreferences;
import java.lang.reflect.Proxy;
import java.util.*;
import org.junit.After;
import org.junit.Test;
import static org.junit.Assert.*;

public class LegacyTransferPreferencesTest {
    private final Map<String, String> values = new HashMap<>();
    private boolean commit = true;

    // In-memory only. Fail immediately if old Android attempts to write a token.
    private SharedPreferences fake() {
        Set<String> removed = new HashSet<>();
        ClassLoader loader = getClass().getClassLoader();
        Object editor = Proxy.newProxyInstance(loader, new Class<?>[] { SharedPreferences.Editor.class },
                (self, method, args) -> {
                    if ("remove".equals(method.getName())) { removed.add((String) args[0]); return self; }
                    if ("commit".equals(method.getName())) {
                        if (commit) values.keySet().removeAll(removed);
                        return commit;
                    }
                    throw new AssertionError(method.getName());
                });
        return (SharedPreferences) Proxy.newProxyInstance(loader, new Class<?>[] { SharedPreferences.class },
                (self, method, args) -> {
                    if ("edit".equals(method.getName())) return editor;
                    if ("getString".equals(method.getName())) return values.get(args[0]);
                    throw new AssertionError(method.getName());
                });
    }

    @After public void forgetMock() { SessionTransferTokens.forget("demo"); }

    @Test public void migrateLowercaseLegacyWithoutTouchingOtherHost() {
        values.put("host:demo:token", "old");
        values.put("host:other:token", "other");
        assertEquals("old", FileTransferTokenStore.loadToken(fake(), "DEMO", true));
        assertEquals(Collections.singletonMap("host:other:token", "other"), values);
        assertEquals("old", FileTransferTokenStore.loadToken(fake(), "demo", true));
        forgetMock();
        assertNull(FileTransferTokenStore.loadToken(fake(), "demo", true));
    }

    @Test public void failedRemovalDoesNotGrantAccess() {
        values.put("host:demo:token", "old");
        commit = false;
        assertNull(FileTransferTokenStore.loadToken(fake(), "demo", true));
        assertNull(SessionTransferTokens.INSTANCE.get("demo"));
        assertTrue(values.containsKey("host:demo:token"));
    }

    @Test public void preserveEncryptedEntryAndNeverWriteNewPlaintext() {
        values.put("enc:host:demo:token", "cipher");
        assertNull(FileTransferTokenStore.loadToken(fake(), "demo", true));
        assertTrue(FileTransferTokenStore.saveToken(fake(), "demo", null, "fresh", true));
        assertEquals("fresh", FileTransferTokenStore.loadToken(fake(), "demo", true));
        assertEquals(Collections.singletonMap("enc:host:demo:token", "cipher"), values);
    }
}
