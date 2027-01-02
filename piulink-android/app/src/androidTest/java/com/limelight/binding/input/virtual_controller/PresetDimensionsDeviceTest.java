package com.limelight.binding.input.virtual_controller;

import com.limelight.piulink.VirtualControlPresetStore;
import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;
import static org.junit.Assert.*;

public class PresetDimensionsDeviceTest {
    private static JSONObject box(int x) throws Exception {
        return new JSONObject().put("id", 1).put("WIDTH", 100).put("HEIGHT", 100)
                .put("LEFT", x).put("TOP", 900);
    }

    @Test public void normalizedPresetsRetainTheirOriginalContainer() throws Exception {
        JSONObject src = box(1900).put("BASE_WIDTH", 2000).put("BASE_HEIGHT", 1000);
        String normalized = VirtualControlPresetStore.normalizeGamepadData(new JSONArray().put(src).toString());
        JSONObject restored = new JSONArray(normalized).getJSONObject(0);
        assertArrayEquals(new int[]{950, 1950, 50, 50},
                VirtualControllerLayoutSnapshot.restoreBox(restored, 1000, 2000));
        assertArrayEquals(new int[]{1900, 900, 100, 100},
                VirtualControllerLayoutSnapshot.restoreBox(restored, 2000, 1000));
    }

    @Test public void portraitPreservesSeparateRightEdgeButtons() throws Exception {
        int previous = -1;
        for (int left : new int[]{1500, 1650, 1800, 1900}) {
            JSONObject src = box(left).put("BASE_WIDTH", 2000).put("BASE_HEIGHT", 1000);
            int[] rect = VirtualControllerLayoutSnapshot.restoreBox(src, 1000, 2000);
            assertTrue(rect[0] > previous && rect[0] + rect[2] <= 1000);
            assertEquals(rect[2], rect[3]);
            previous = rect[0];
        }
    }

    @Test public void legacyPresetsDoNotChangeOnTheirOriginalScreen() throws Exception {
        assertArrayEquals(new int[]{1150, 900, 100, 100},
                VirtualControllerLayoutSnapshot.restoreBox(box(1150), 2000, 1000));
    }
}
