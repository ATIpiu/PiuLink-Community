package com.limelight.piulink.virtualkeys;

import org.json.JSONObject;
import org.junit.Test;

import java.util.HashSet;
import java.util.List;
import java.util.Set;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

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

    @Test
    public void customWheelSlotsRoundTripThroughJson() throws Exception {
        VirtualKeySlot[] slots = VirtualKeyLayoutStore.defaultCustomWheelSlots();
        slots[VirtualKeyDirection.DIRECTION_UP_RIGHT] = new VirtualKeySlot(0x20, (byte) 1, "跳");
        VirtualKeyItem wheel = new VirtualKeyItem("wheel_custom", VirtualKeyItem.TYPE_CUSTOM_WHEEL, "我的轮盘",
                0, (byte) 0, (byte) 0, (byte) 0, 0.2f, 0.7f, 92f, false, slots);
        wheel.holdUntilRelease = false;

        String json = VirtualKeyLayoutStore.serialize(java.util.Collections.singletonList(wheel));
        List<VirtualKeyItem> restored = VirtualKeyLayoutStore.deserialize(json);
        assertEquals(1, restored.size());
        VirtualKeyItem item = restored.get(0);
        assertEquals(VirtualKeyItem.TYPE_CUSTOM_WHEEL, item.type);
        assertEquals("我的轮盘", item.label);
        assertEquals(8, item.wheelSlots.length);
        assertEquals(0x43, item.getWheelSlot(VirtualKeyDirection.DIRECTION_UP).vk);
        assertEquals("C+C", item.getWheelSlot(VirtualKeyDirection.DIRECTION_UP).label);
        assertEquals(0x20, item.getWheelSlot(VirtualKeyDirection.DIRECTION_UP_RIGHT).vk);
        assertEquals(1, item.getWheelSlot(VirtualKeyDirection.DIRECTION_UP_RIGHT).modifiers);
        assertEquals("跳", item.getWheelSlot(VirtualKeyDirection.DIRECTION_UP_RIGHT).label);
        assertEquals(0x53, item.getWheelSlot(VirtualKeyDirection.DIRECTION_DOWN_LEFT).vk);
        assertEquals("C+S", item.getWheelSlot(VirtualKeyDirection.DIRECTION_DOWN_LEFT).label);
        assertFalse(item.holdUntilRelease);
    }

    @Test
    public void catalogContainsCustomWheelAndGestureScrollPresets() {
        VirtualKeyLayoutStore.PresetEntry customWheel = VirtualKeyLayoutStore.customWheelPresetEntry();
        assertEquals("自定义按键轮盘", customWheel.title);
        VirtualKeyItem createdWheel = customWheel.instantiate(0.5f, 0.5f);
        assertEquals(VirtualKeyItem.TYPE_CUSTOM_WHEEL, createdWheel.type);
        assertEquals(VirtualKeyItem.WHEEL_SLOT_COUNT, createdWheel.wheelSlots.length);
        assertEquals(0x43, createdWheel.getWheelSlot(VirtualKeyDirection.DIRECTION_UP).vk);

        boolean foundScrollPad = false;
        for (VirtualKeyLayoutStore.PresetCategory category : VirtualKeyLayoutStore.catalogCategories()) {
            for (VirtualKeyLayoutStore.PresetEntry entry : category.entries) {
                assertFalse(VirtualKeyItem.TYPE_CUSTOM_WHEEL.equals(entry.type));
                if (VirtualKeyItem.TYPE_SCROLL_PAD.equals(entry.type)) {
                    foundScrollPad = true;
                    assertEquals("手势滚轮", entry.title);
                    VirtualKeyItem created = entry.instantiate(0.5f, 0.5f);
                    assertEquals(VirtualKeyItem.TYPE_SCROLL_PAD, created.type);
                }
            }
        }
        assertTrue(foundScrollPad);
    }

    @Test
    public void catalogContainsMomentaryLeftMouseDragPreset() throws Exception {
        boolean foundDrag = false;
        for (VirtualKeyLayoutStore.PresetCategory category : VirtualKeyLayoutStore.catalogCategories()) {
            for (VirtualKeyLayoutStore.PresetEntry entry : category.entries) {
                if (!VirtualKeyItem.TYPE_MOUSE_DRAG.equals(entry.type)) continue;
                foundDrag = true;
                assertEquals("鼠标左键（可拖动）", entry.title);
                assertEquals("左键", entry.label);
                assertEquals(1, entry.mouseButton);
                assertFalse(entry.toggle);

                VirtualKeyItem created = entry.instantiate(0.5f, 0.5f);
                assertEquals(VirtualKeyItem.TYPE_MOUSE_DRAG, created.type);
                assertEquals(1, created.mouseButton);
                assertFalse(created.toggle);
                List<VirtualKeyItem> restored = VirtualKeyLayoutStore.parseLayoutSnapshot(
                        VirtualKeyLayoutStore.normalizeLayoutSnapshot(
                                "[" + created.toJson().toString() + "]"));
                assertEquals(1, restored.size());
                assertEquals(VirtualKeyItem.TYPE_MOUSE_DRAG, restored.get(0).type);
                assertEquals(1, restored.get(0).mouseButton);
            }
        }
        assertTrue(foundDrag);
    }

    @Test
    public void catalogCompletesModifierEditingAndFunctionKeys() {
        VirtualKeyLayoutStore.PresetCategory common = findCategory("常用功能键");
        assertTrue(common != null);
        assertFalse(hasVk(common, 0x2E));
        assertFalse(hasVk(common, 0xA0));
        assertFalse(hasVk(common, 0xA2));
        assertFalse(hasVk(common, 0xA4));

        VirtualKeyLayoutStore.PresetCategory modifiers = findCategory("修饰键（左右）");
        assertTrue(modifiers != null);
        assertEquals(9, modifiers.entries.size());
        for (int vk : new int[]{0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C}) {
            assertTrue("missing modifier VK 0x" + Integer.toHexString(vk), hasVk(modifiers, vk));
        }
        boolean hasLockingLeftShift = false;
        for (VirtualKeyLayoutStore.PresetEntry entry : modifiers.entries) {
            if (entry.vk == 0xA0 && entry.toggle) {
                hasLockingLeftShift = true;
            }
        }
        assertTrue(hasLockingLeftShift);

        VirtualKeyLayoutStore.PresetCategory editing = findCategory("编辑键");
        assertTrue(editing != null);
        assertEquals(6, editing.entries.size());
        for (int vk : new int[]{0x2D, 0x2E, 0x24, 0x23, 0x21, 0x22}) {
            assertTrue("missing editing VK 0x" + Integer.toHexString(vk), hasVk(editing, vk));
        }

        VirtualKeyLayoutStore.PresetCategory fnKeys = findCategory("功能键");
        assertTrue(fnKeys != null);
        assertEquals(17, fnKeys.entries.size());
        for (int vk = 0x70; vk <= 0x7B; vk++) {
            assertTrue("missing function VK 0x" + Integer.toHexString(vk), hasVk(fnKeys, vk));
        }
        for (int vk : new int[]{0x2C, 0x91, 0x13, 0x14, 0x90}) {
            assertTrue("missing function VK 0x" + Integer.toHexString(vk), hasVk(fnKeys, vk));
        }
    }

    private VirtualKeyLayoutStore.PresetCategory findCategory(String name) {
        for (VirtualKeyLayoutStore.PresetCategory category : VirtualKeyLayoutStore.catalogCategories()) {
            if (name.equals(category.name)) return category;
        }
        return null;
    }

    private boolean hasVk(VirtualKeyLayoutStore.PresetCategory category, int vk) {
        for (VirtualKeyLayoutStore.PresetEntry entry : category.entries) {
            if (entry.type.equals(VirtualKeyItem.TYPE_KEY) && entry.vk == vk) return true;
        }
        return false;
    }

    @Test
    public void legacyMouseDragCaptionIsMigrated() throws Exception {
        JSONObject legacy = new JSONObject();
        legacy.put("id", "legacy-drag");
        legacy.put("type", VirtualKeyItem.TYPE_MOUSE_DRAG);
        legacy.put("label", "左键拖");
        legacy.put("mouseButton", 1);
        legacy.put("xPercent", 0.5);
        legacy.put("yPercent", 0.5);
        legacy.put("sizeDp", 84);

        VirtualKeyItem restored = VirtualKeyItem.fromJson(legacy);

        assertTrue(restored != null);
        assertEquals("左键", restored.label);
        assertEquals(VirtualKeyItem.TYPE_MOUSE_DRAG, restored.type);
    }

    @Test
    public void explicitCustomMouseDragLabelIsNotOverwrittenByLegacyMigration() throws Exception {
        JSONObject explicit = new JSONObject();
        explicit.put("id", "custom-drag");
        explicit.put("type", VirtualKeyItem.TYPE_MOUSE_DRAG);
        explicit.put("label", "左键拖");
        explicit.put("customLabel", true);
        explicit.put("mouseButton", 1);
        explicit.put("xPercent", 0.5);
        explicit.put("yPercent", 0.5);
        explicit.put("sizeDp", 84);

        VirtualKeyItem restored = VirtualKeyItem.fromJson(explicit);

        assertTrue(restored != null);
        assertEquals("左键拖", restored.label);
        assertTrue(restored.customLabel);
        assertTrue(restored.hasCustomLabel());
        assertEquals(VirtualKeyItem.TYPE_MOUSE_DRAG, restored.type);
    }

    @Test
    public void customMouseLabelRoundTripsAndTakesPrecedence() throws Exception {
        VirtualKeyItem mouse = new VirtualKeyItem("custom_lmb", VirtualKeyItem.TYPE_MOUSE_BUTTON,
                "左键", 0, (byte) 0, (byte) 1, (byte) 0, 0.5f, 0.5f, 54f, false);
        assertFalse(mouse.hasCustomLabel());

        mouse.label = "开火";
        mouse.customLabel = true;
        List<VirtualKeyItem> restoredItems = VirtualKeyLayoutStore.deserialize(
                VirtualKeyLayoutStore.serialize(java.util.Collections.singletonList(mouse)));
        assertEquals(1, restoredItems.size());
        VirtualKeyItem restored = restoredItems.get(0);
        assertEquals("开火", restored.label);
        assertTrue(restored.hasCustomLabel());
        assertTrue(restored.copy().hasCustomLabel());
    }

    @Test
    public void legacyRenamedMouseKeysAreTreatedAsCustom() throws Exception {
        JSONObject legacy = new JSONObject();
        legacy.put("id", "legacy-mouse");
        legacy.put("type", VirtualKeyItem.TYPE_MOUSE_BUTTON);
        legacy.put("label", "瞄准");
        legacy.put("mouseButton", 3);
        legacy.put("xPercent", 0.5);
        legacy.put("yPercent", 0.5);
        legacy.put("sizeDp", 54);

        VirtualKeyItem restored = VirtualKeyItem.fromJson(legacy);
        assertTrue(restored != null);
        assertEquals("瞄准", restored.label);
        assertTrue(restored.hasCustomLabel());
    }

    @Test
    public void layoutPresetsAreDistinctAndSerializable() {
        assertEquals(10, VirtualKeyLayoutStore.getLayoutPresetCount());
        assertEquals(10, VirtualKeyLayoutStore.getLayoutPresetNames().length);
        String standard = VirtualKeyLayoutStore.serialize(
                VirtualKeyLayoutStore.layoutForPreset(VirtualKeyLayoutStore.LAYOUT_PRESET_STANDARD));
        assertEquals(VirtualKeyLayoutStore.serialize(VirtualKeyLayoutStore.defaultGamingLayout()), standard);

        Set<String> serializedLayouts = new HashSet<>();
        for (int preset = 0; preset < VirtualKeyLayoutStore.getLayoutPresetCount(); preset++) {
            List<VirtualKeyItem> items = VirtualKeyLayoutStore.layoutForPreset(preset);
            assertFalse(items.isEmpty());
            assertFalse(VirtualKeyLayoutStore.getLayoutPresetName(preset).isEmpty());
            String json = VirtualKeyLayoutStore.serialize(items);
            assertEquals(items.size(), VirtualKeyLayoutStore.deserialize(json).size());
            assertTrue("preset layouts should be distinct", serializedLayouts.add(json));
        }
        assertFalse(VirtualKeyLayoutStore.getLayoutPresetName(99).isEmpty());
        assertEquals(VirtualKeyLayoutStore.defaultGamingLayout().get(0).label,
                VirtualKeyLayoutStore.layoutForPreset(VirtualKeyLayoutStore.LAYOUT_PRESET_STANDARD)
                        .get(0).label);
    }

    @Test
    public void compactPresetShrinksControlsButKeepsThemUsable() {
        List<VirtualKeyItem> standard = VirtualKeyLayoutStore.layoutForPreset(
                VirtualKeyLayoutStore.LAYOUT_PRESET_STANDARD);
        List<VirtualKeyItem> compact = VirtualKeyLayoutStore.layoutForPreset(
                VirtualKeyLayoutStore.LAYOUT_PRESET_COMPACT);
        assertEquals(standard.size(), compact.size());
        for (int i = 0; i < standard.size(); i++) {
            VirtualKeyItem base = standard.get(i);
            VirtualKeyItem small = compact.get(i);
            assertEquals(base.type, small.type);
            assertTrue(small.sizeDp < base.sizeDp);
            assertTrue(small.sizeDp >= VirtualKeyItem.MIN_SIZE_DP);
            assertTrue(small.xPercent >= VirtualKeyItem.MIN_PERCENT);
            assertTrue(small.xPercent <= VirtualKeyItem.MAX_PERCENT);
            assertTrue(small.yPercent >= VirtualKeyItem.MIN_PERCENT);
            assertTrue(small.yPercent <= VirtualKeyItem.MAX_PERCENT);
        }
    }

    @Test
    public void arrowAndLeftHandedPresetsChangeTheExpectedControls() {
        VirtualKeyItem standardFirst = VirtualKeyLayoutStore.defaultGamingLayout().get(0);
        VirtualKeyItem arrowFirst = VirtualKeyLayoutStore.layoutForPreset(
                VirtualKeyLayoutStore.LAYOUT_PRESET_ARROW).get(0);
        assertEquals(VirtualKeyItem.TYPE_ARROW_WHEEL, arrowFirst.type);
        assertEquals("方向", arrowFirst.label);
        assertEquals(standardFirst.xPercent, arrowFirst.xPercent, 0.001f);
        assertEquals(standardFirst.yPercent, arrowFirst.yPercent, 0.001f);

        List<VirtualKeyItem> standard = VirtualKeyLayoutStore.layoutForPreset(
                VirtualKeyLayoutStore.LAYOUT_PRESET_STANDARD);
        List<VirtualKeyItem> leftHanded = VirtualKeyLayoutStore.layoutForPreset(
                VirtualKeyLayoutStore.LAYOUT_PRESET_LEFT_HANDED);
        for (int i = 0; i < standard.size(); i++) {
            assertEquals(1f - standard.get(i).xPercent, leftHanded.get(i).xPercent, 0.001f);
            assertEquals(standard.get(i).yPercent, leftHanded.get(i).yPercent, 0.001f);
        }
    }

    @Test
    public void defaultWheelSlotsUseExpectedChordOrder() {
        VirtualKeySlot[] slots = VirtualKeyLayoutStore.defaultCustomWheelSlots();
        int[] expectedVk = {0x43, 0x56, 0x58, 0x5A, 0x59, 0x53, 0x41, 0x56};
        byte[] expectedModifiers = {2, 2, 2, 2, 2, 2, 2, 8};
        String[] expectedLabels = {"C+C", "C+V", "C+X", "C+Z", "C+Y", "C+S", "C+A", "W+V"};
        for (int direction = 0; direction < slots.length; direction++) {
            assertEquals(expectedVk[direction], slots[direction].vk);
            assertEquals(expectedModifiers[direction], slots[direction].modifiers);
            assertEquals(expectedLabels[direction], slots[direction].label);
        }
    }

    @Test
    public void strictSnapshotParserRejectsInvalidDataInsteadOfFallingBack() throws Exception {
        List<VirtualKeyItem> original = VirtualKeyLayoutStore.defaultGamingLayout();
        String normalized = VirtualKeyLayoutStore.normalizeLayoutSnapshot(
                VirtualKeyLayoutStore.serialize(original));
        assertEquals(original.size(), VirtualKeyLayoutStore.parseLayoutSnapshot(normalized).size());
        try {
            VirtualKeyLayoutStore.normalizeLayoutSnapshot("{broken");
            fail("invalid snapshot should throw");
        } catch (org.json.JSONException expected) {
        }
        assertEquals("[]", VirtualKeyLayoutStore.normalizeLayoutSnapshot("[]"));
        assertEquals(0, VirtualKeyLayoutStore.parseLayoutSnapshot("[]").size());
        try {
            VirtualKeyLayoutStore.normalizeLayoutSnapshot("");
            fail("blank snapshot should throw");
        } catch (org.json.JSONException expected) {
        }
    }

    @Test
    public void cameraPadRoundTripsThroughJsonAndAll3dPresetsIncludeRightHalfCameraPad() throws Exception {
        VirtualKeyItem pad = VirtualKeyLayoutStore.cameraPadPresetEntry().instantiate(0.75f, 0.50f);
        pad.setAreaPercent(0.55f, 0.88f);
        pad.setCameraSensitivity(1.6f);
        pad.cameraHoldButton = 3;
        pad.cameraInvertX = true;
        pad.cameraInvertY = true;

        String raw = VirtualKeyLayoutStore.serialize(java.util.Collections.singletonList(pad));
        List<VirtualKeyItem> restored = VirtualKeyLayoutStore.parseLayoutSnapshot(raw);
        assertEquals(1, restored.size());
        VirtualKeyItem out = restored.get(0);
        assertTrue(out.isCameraPad());
        assertEquals(0.55f, out.widthPercent, 0.001f);
        assertEquals(0.88f, out.heightPercent, 0.001f);
        assertEquals(1.6f, out.cameraSensitivity, 0.001f);
        assertEquals(3, out.cameraHoldButton);
        assertTrue(out.cameraInvertX);
        assertTrue(out.cameraInvertY);

        int[] presets3d = {
                VirtualKeyLayoutStore.LAYOUT_PRESET_3D_FPS,
                VirtualKeyLayoutStore.LAYOUT_PRESET_3D_ARPG,
                VirtualKeyLayoutStore.LAYOUT_PRESET_3D_SOULS,
                VirtualKeyLayoutStore.LAYOUT_PRESET_3D_MMO,
                VirtualKeyLayoutStore.LAYOUT_PRESET_TACTICAL_SHOOTER,
                VirtualKeyLayoutStore.LAYOUT_PRESET_SANDBOX_MC
        };
        for (int preset : presets3d) {
            List<VirtualKeyItem> items = VirtualKeyLayoutStore.layoutForPreset(preset);
            VirtualKeyItem camera = null;
            for (VirtualKeyItem item : items) {
                if (item.isCameraPad()) {
                    camera = item;
                    break;
                }
            }
            assertTrue("3D preset " + preset + " must contain a camera pad", camera != null);
            assertEquals(0.75f, camera.xPercent, 0.01f);
            if (preset == VirtualKeyLayoutStore.LAYOUT_PRESET_3D_MMO) {
                assertEquals(3, camera.cameraHoldButton);
            } else {
                assertEquals(0, camera.cameraHoldButton);
            }
        }
    }
}
