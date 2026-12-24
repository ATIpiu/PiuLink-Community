package com.limelight.piulink.virtualkeys;

import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.input.MouseButtonPacket;

import org.junit.Test;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class VirtualKeyInputDispatcherTest {
    private static final class RecordingSink implements VirtualKeyInputDispatcher.Sink {
        final List<String> events = new ArrayList<>();

        @Override
        public void sendKeyboard(short keyWithPrefix, byte direction, byte modifiers) {
            events.add(String.format("K:%04x:%d:%02x", keyWithPrefix & 0xFFFF, direction, modifiers));
        }

        @Override
        public void sendMouseButton(byte button, boolean down) {
            events.add("M:" + button + ":" + (down ? "down" : "up"));
        }

        @Override
        public void sendMouseScroll(byte clicks) {
            events.add("S:" + clicks);
        }

        @Override
        public void sendMouseMove(int deltaX, int deltaY) {
            events.add("MM:" + deltaX + ":" + deltaY);
        }
    }

    @Test
    public void prefixesVkAndRefCountsSimultaneousHolds() {
        RecordingSink sink = new RecordingSink();
        VirtualKeyInputDispatcher dispatcher = new VirtualKeyInputDispatcher(sink);

        dispatcher.setKeyPressed(0x57, true); // W
        dispatcher.setKeyPressed(0x57, true); // duplicate press
        assertTrue(dispatcher.isKeyHeld(0x57));
        assertEquals(1, sink.events.size());
        assertEquals("K:8057:3:00", sink.events.get(0));

        dispatcher.setKeyPressed(0x57, false);
        assertTrue(dispatcher.isKeyHeld(0x57));
        assertEquals(1, sink.events.size());

        dispatcher.setKeyPressed(0x57, false);
        assertFalse(dispatcher.isKeyHeld(0x57));
        assertEquals(2, sink.events.size());
        assertEquals("K:8057:4:00", sink.events.get(1));
    }

    @Test
    public void tracksModifiersAndReleasesEverythingOnCleanup() {
        RecordingSink sink = new RecordingSink();
        VirtualKeyInputDispatcher dispatcher = new VirtualKeyInputDispatcher(sink);

        dispatcher.setKeyPressed(0xA0, true); // LSHIFT
        dispatcher.setKeyPressed(0x45, true); // E with Shift held
        dispatcher.setMouseButtonPressed(MouseButtonPacket.BUTTON_LEFT, true);

        assertEquals("K:80a0:3:01", sink.events.get(0));
        assertEquals("K:8045:3:01", sink.events.get(1));
        assertEquals("M:1:down", sink.events.get(2));

        dispatcher.releaseAll();
        assertFalse(dispatcher.isKeyHeld(0xA0));
        assertFalse(dispatcher.isKeyHeld(0x45));
        assertFalse(dispatcher.isMouseButtonHeld(MouseButtonPacket.BUTTON_LEFT));
        assertEquals(6, sink.events.size());
        // Non-modifier E is released before LSHIFT so the host never observes an orphaned modifier state.
        assertEquals("K:8045:4:01", sink.events.get(3));
        assertEquals("K:80a0:4:00", sink.events.get(4));
        assertEquals("M:1:up", sink.events.get(5));
    }

    @Test
    public void forwardsScrollClicksWithoutHoldingState() {
        RecordingSink sink = new RecordingSink();
        VirtualKeyInputDispatcher dispatcher = new VirtualKeyInputDispatcher(sink);

        dispatcher.sendMouseScroll((byte) 1);
        dispatcher.sendMouseScroll((byte) -1);
        assertEquals(2, sink.events.size());
        assertEquals("S:1", sink.events.get(0));
        assertEquals("S:-1", sink.events.get(1));
    }

    @Test
    public void forwardsMouseDragMovementWhileLeftButtonIsHeld() {
        RecordingSink sink = new RecordingSink();
        VirtualKeyInputDispatcher dispatcher = new VirtualKeyInputDispatcher(sink);

        dispatcher.setMouseButtonPressed(MouseButtonPacket.BUTTON_LEFT, true);
        dispatcher.sendMouseMove(12, -7);
        dispatcher.sendMouseMove(0, 0);
        dispatcher.sendMouseMove(3, 4);
        assertTrue(dispatcher.isMouseButtonHeld(MouseButtonPacket.BUTTON_LEFT));
        dispatcher.setMouseButtonPressed(MouseButtonPacket.BUTTON_LEFT, false);

        assertEquals(4, sink.events.size());
        assertEquals("M:1:down", sink.events.get(0));
        assertEquals("MM:12:-7", sink.events.get(1));
        assertEquals("MM:3:4", sink.events.get(2));
        assertEquals("M:1:up", sink.events.get(3));
        assertFalse(dispatcher.isMouseButtonHeld(MouseButtonPacket.BUTTON_LEFT));
    }

    @Test
    public void detectsRedundantModifierPrimaryKeyAndDeduplicatesComboRefCount() {
        assertTrue(VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(0xA2, KeyboardPacket.MODIFIER_CTRL));
        assertTrue(VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(0xA4, KeyboardPacket.MODIFIER_ALT));
        assertTrue(VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(0xA0, KeyboardPacket.MODIFIER_SHIFT));
        assertTrue(VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(0x5B, KeyboardPacket.MODIFIER_META));
        assertFalse(VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(0x43, KeyboardPacket.MODIFIER_CTRL));
        assertFalse(VirtualKeyInputDispatcher.isRedundantComboPrimaryKey(0xA0, KeyboardPacket.MODIFIER_CTRL));

        RecordingSink sink = new RecordingSink();
        VirtualKeyInputDispatcher dispatcher = new VirtualKeyInputDispatcher(sink);

        // Even if a legacy layout contains Ctrl+Ctrl, pressing & releasing must not double-refcount.
        dispatcher.setKeyComboPressed(0xA2, KeyboardPacket.MODIFIER_CTRL, true);
        assertTrue(dispatcher.isKeyHeld(0xA2));
        assertEquals(1, sink.events.size());
        assertEquals("K:80a2:3:02", sink.events.get(0));

        dispatcher.setKeyComboPressed(0xA2, KeyboardPacket.MODIFIER_CTRL, false);
        assertFalse(dispatcher.isKeyHeld(0xA2));
        assertEquals(2, sink.events.size());
        assertEquals("K:80a2:4:00", sink.events.get(1));
    }
}
