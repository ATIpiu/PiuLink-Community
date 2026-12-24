package com.limelight.binding.input.virtual_controller;

import org.junit.Test;

import java.util.Arrays;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

public class VirtualControllerLayoutPresetsTest {
    @Test
    public void standardPresetLeavesBoxesUnchanged() {
        VirtualControllerLayoutPresets.Box box =
                new VirtualControllerLayoutPresets.Box(1, 10, 20, 100, 50);
        VirtualControllerLayoutPresets.apply(VirtualControllerLayoutPresets.PRESET_STANDARD,
                Arrays.asList(box), 5, 300, 500);
        assertEquals(10, box.left);
        assertEquals(20, box.top);
        assertEquals(100, box.width);
        assertEquals(50, box.height);
    }

    @Test
    public void compactPresetShrinksAroundCenter() {
        VirtualControllerLayoutPresets.Box box =
                new VirtualControllerLayoutPresets.Box(1, 10, 20, 100, 50);
        VirtualControllerLayoutPresets.apply(VirtualControllerLayoutPresets.PRESET_COMPACT,
                Arrays.asList(box), 5, 300, 500);
        assertEquals(82, box.width);
        assertEquals(41, box.height);
        assertEquals(19, box.left);
        assertEquals(25, box.top);
    }

    @Test
    public void leftHandedPresetMirrorsWithinUsableArea() {
        VirtualControllerLayoutPresets.Box left =
                new VirtualControllerLayoutPresets.Box(1, 30, 40, 40, 60);
        VirtualControllerLayoutPresets.Box right =
                new VirtualControllerLayoutPresets.Box(2, 200, 100, 50, 60);
        VirtualControllerLayoutPresets.apply(VirtualControllerLayoutPresets.PRESET_LEFT_HANDED,
                Arrays.asList(left, right), 20, 300, 500);
        assertEquals(270, left.left);
        assertEquals(40, left.top);
        assertEquals(90, right.left);
        assertEquals(100, right.top);
        assertTrue(left.left >= 20 && left.left + left.width <= 320);
        assertTrue(right.left >= 20 && right.left + right.width <= 320);
    }

    @Test
    public void unknownPresetFallsBackToStandardAndNamesIncludeCustom() {
        VirtualControllerLayoutPresets.Box box =
                new VirtualControllerLayoutPresets.Box(1, 10, 20, 100, 50);
        VirtualControllerLayoutPresets.apply(99, Arrays.asList(box), 5, 300, 500);
        assertEquals(10, box.left);
        assertEquals(VirtualControllerLayoutPresets.PRESET_STANDARD,
                VirtualControllerLayoutPresets.normalize(99));
        assertEquals("自定义布局", VirtualControllerLayoutPresets.nameOrCustom(
                VirtualControllerLayoutPresets.PRESET_CUSTOM));
        assertEquals(VirtualControllerLayoutPresets.count(),
                VirtualControllerLayoutPresets.names().length);
    }

    @Test
    public void tinySafeAreaClampsBoxDimensionsBeforeCoordinates() {
        VirtualControllerLayoutPresets.Box compactBox =
                new VirtualControllerLayoutPresets.Box(1, 50, 50, 120, 80);
        VirtualControllerLayoutPresets.apply(VirtualControllerLayoutPresets.PRESET_COMPACT,
                Arrays.asList(compactBox), 10, 15, 12);
        assertTrue(compactBox.width <= 15);
        assertTrue(compactBox.height <= 12);
        assertTrue(compactBox.left >= 10 && compactBox.left + compactBox.width <= 25);
        assertTrue(compactBox.top >= 0 && compactBox.top + compactBox.height <= 12);

        VirtualControllerLayoutPresets.Box mirrorBox =
                new VirtualControllerLayoutPresets.Box(2, 50, 50, 120, 80);
        VirtualControllerLayoutPresets.apply(VirtualControllerLayoutPresets.PRESET_LEFT_HANDED,
                Arrays.asList(mirrorBox), 10, 15, 12);
        assertTrue(mirrorBox.width <= 15);
        assertTrue(mirrorBox.height <= 12);
        assertTrue(mirrorBox.left >= 10 && mirrorBox.left + mirrorBox.width <= 25);
        assertTrue(mirrorBox.top >= 0 && mirrorBox.top + mirrorBox.height <= 12);
    }
}
