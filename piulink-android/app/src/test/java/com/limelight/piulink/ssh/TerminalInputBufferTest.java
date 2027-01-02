package com.limelight.piulink.ssh;

import org.junit.Test;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import static org.junit.Assert.*;

public class TerminalInputBufferTest {
    @Test public void sshPreservesMouseBytesAndUtf8TextInOrder() throws Exception {
        SshConnection session = new SshConnection();
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        byte[] mouse = {0x1b, '[', 'M', 0x20, (byte) 0x84, 0x22};
        session.sendBytes(output, mouse);
        session.send(output, "中");
        session.cancel();
        session.sendBytes(output, mouse);
        assertArrayEquals(new byte[]{0x1b, '[', 'M', 0x20, (byte) 0x84, 0x22,
                (byte) 0xe4, (byte) 0xb8, (byte) 0xad}, output.toByteArray());
    }

    @Test public void longUnicodePasteIsDeliveredInOrderWithoutChangingBytes() throws Exception {
        StringBuilder value = new StringBuilder();
        for (int i = 0; i < 30000; i++) value.append("中文");
        byte[] bytes = value.toString().getBytes(StandardCharsets.UTF_8);
        TerminalInputBuffer buffer = new TerminalInputBuffer();
        assertTrue(buffer.offer(bytes, 0, bytes.length));
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        byte[] frame;
        while ((frame = buffer.poll()) != null) {
            assertTrue(frame.length <= 16384);
            output.write(frame);
        }
        assertArrayEquals(bytes, output.toByteArray());
    }
    @Test public void insufficientSpaceRejectsEntirePaste() {
        TerminalInputBuffer buffer = new TerminalInputBuffer();
        byte[] queued = new byte[15 * 16384]; Arrays.fill(queued, (byte) 1);
        assertTrue(buffer.offer(queued, 0, queued.length));
        assertFalse(buffer.offer(new byte[16385], 0, 16385));
        int frames = 0;
        byte[] frame;
        while ((frame = buffer.poll()) != null) { frames++; assertEquals(1, frame[0]); }
        assertEquals(15, frames);
    }
    @Test public void cancellationClearsAndOversizedPasteDoesNotOccupyQueue() {
        TerminalInputBuffer buffer = new TerminalInputBuffer();
        assertFalse(buffer.offer(new byte[262145], 0, 262145));
        assertTrue(buffer.isEmpty());
        assertTrue(buffer.offer(new byte[] {0, 1, 2, 3}, 1, 2));
        assertArrayEquals(new byte[] {1, 2}, buffer.poll());
        buffer.offer(new byte[5], 0, 5); buffer.clear();
        assertTrue(buffer.isEmpty());
    }

    @Test public void gboardComposingSequenceEmitsEachCharacterOnceWithoutSuffixDuplication() {
        TerminalInputBuffer.ComposingTracker tracker = new TerminalInputBuffer.ComposingTracker();
        StringBuilder sent = new StringBuilder();
        sent.append(tracker.onComposingText("e"));
        sent.append(tracker.onComposingText("ex"));
        sent.append(tracker.onComposingText("exi"));
        sent.append(tracker.onComposingText("exit"));
        sent.append(tracker.onCommitText("exit"));
        assertEquals("exit", sent.toString());
        assertFalse(tracker.hasActiveComposing());
    }

    @Test public void gboardEchoUnderscoreSequenceNeverDuplicatesWordTails() {
        TerminalInputBuffer.ComposingTracker tracker = new TerminalInputBuffer.ComposingTracker();
        String target = "echo_PIULINK_R2_TERM_OK";
        StringBuilder sent = new StringBuilder();
        StringBuilder composing = new StringBuilder();
        for (int i = 0; i < target.length(); i++) {
            char c = target.charAt(i);
            if (c == '_') {
                // Simulate Gboard committing current word on underscore, then committing underscore
                sent.append(tracker.onCommitText(composing.toString()));
                composing.setLength(0);
                sent.append(tracker.onCommitText("_"));
            } else {
                composing.append(c);
                sent.append(tracker.onComposingText(composing.toString()));
            }
        }
        if (composing.length() > 0) {
            tracker.onFinishComposing();
        }
        assertEquals(target, sent.toString());
    }

    @Test public void pinyinCandidateCommitReplacesComposingLettersWithBackspaces() {
        TerminalInputBuffer.ComposingTracker tracker = new TerminalInputBuffer.ComposingTracker();
        assertEquals("n", tracker.onComposingText("n"));
        assertEquals("i", tracker.onComposingText("ni"));
        assertEquals("\u007f\u007f你", tracker.onCommitText("你"));
        assertFalse(tracker.hasActiveComposing());
    }
}
