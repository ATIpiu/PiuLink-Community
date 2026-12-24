package com.limelight.piulink.transfer;

import org.junit.Test;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static org.junit.Assert.*;

public class TransferIoProgressTest {
    @Test public void reportsActualBytesWrittenIncludingTheSingleByteFallback() throws Exception {
        byte[] payload = {1, 2, 3, 4, 5};
        ByteArrayInputStream source = new ByteArrayInputStream(payload) {
            boolean first = true;
            @Override public synchronized int read(byte[] target, int offset, int length) {
                if (first) { first = false; return 0; }
                return super.read(target, offset, Math.min(2, length));
            }
        };
        ByteArrayOutputStream saved = new ByteArrayOutputStream();
        List<Long> updates = new ArrayList<>();
        TransferIo.copyExactly(source, saved, payload.length, updates::add);
        assertArrayEquals(payload, saved.toByteArray());
        assertEquals(Arrays.asList(1L, 3L, 5L), updates);
    }

    @Test public void truncatedSourceNeverReportsTheDeclaredSize() throws Exception {
        List<Long> updates = new ArrayList<>();
        assertThrows(EOFException.class, () -> TransferIo.copyExactly(new ByteArrayInputStream(new byte[3]),
                new ByteArrayOutputStream(), 5, updates::add));
        assertEquals(Arrays.asList(3L), updates);
    }

    @Test public void safeNamePreservesExtensionsWhenTruncatingLongFilenames() {
        String longStem = new String(new char[260]).replace('\0', 'a');
        String out = TransferIo.safeName(longStem + ".pdf");
        assertTrue("expected .pdf extension to be preserved: " + out, out.endsWith(".pdf"));
        assertTrue("expected UTF-8 filename within limit: " + out.length(), out.length() <= 180);

        String cjkStem = new String(new char[100]).replace('\0', '测');
        String cjkOut = TransferIo.safeName(cjkStem + ".mp4");
        assertTrue("expected .mp4 extension to be preserved: " + cjkOut, cjkOut.endsWith(".mp4"));
        assertTrue(cjkOut.getBytes(java.nio.charset.StandardCharsets.UTF_8).length <= 240);
    }
}
