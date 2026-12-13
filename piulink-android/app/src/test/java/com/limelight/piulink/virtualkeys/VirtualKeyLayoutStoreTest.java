package com.limelight.piulink.virtualkeys;

import org.junit.Test;

import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class VirtualKeyLayoutStoreTest {
    @Test
    public void defaultLayoutIncludesWasdWheelAndGamingButtons() {
        List<VirtualKeyItem> defaults = VirtualKeyLayoutStore.defaultGamingLayout();
        assertFalse(defaults.isEmpty());
        boolean hasWasd = false;
        boolean hasSpace = false;
        boolean hasMouseLeft = false;
        for (VirtualKeyItem item : defaults) {
            if (VirtualKeyItem.TYPE_WASD_WHEEL.equals(item.type)) hasWasd = true;
            if (item.vk == 0x20) hasSpace = true;
            if (VirtualKeyItem.TYPE_MOUSE_BUTTON.equals(item.type) && item.mouseButton == 1) hasMouseLeft = true;
        }
        assertTrue(hasWasd);
        assertTrue(hasSpace);
        assertTrue(hasMouseLeft);
    }

    @Test
    public void serializeAndDeserializeRoundTripsAndClamps() {
        List<VirtualKeyItem> original = VirtualKeyLayoutStore.defaultGamingLayout();
        original.get(0).setPositionPercent(0.99f, 0.01f);
        original.get(0).setSizeDp(400f);

        String json = VirtualKeyLayoutStore.serialize(original);
        List<VirtualKeyItem> restored = VirtualKeyLayoutStore.deserialize(json);

        assertEquals(original.size(), restored.size());
        assertEquals(VirtualKeyItem.MAX_PERCENT, restored.get(0).xPercent, 0.001f);
        assertEquals(VirtualKeyItem.MIN_PERCENT, restored.get(0).yPercent, 0.001f);
        assertEquals(VirtualKeyItem.MAX_SIZE_DP, restored.get(0).sizeDp, 0.001f);
    }

    @Test
    public void invalidJsonFallsBackToDefaultLayout() {
        List<VirtualKeyItem> fallback = VirtualKeyLayoutStore.deserialize("{broken");
        assertEquals(VirtualKeyLayoutStore.defaultGamingLayout().size(), fallback.size());
    }
}
