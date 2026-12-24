package com.limelight.piulink;

import com.limelight.piulink.virtualkeys.VirtualKeyLayoutStore;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import org.junit.Test;

import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

public class VirtualControlPresetStoreTest {
    @Test
    public void gamepadSnapshotIsCanonicalAndDropsUnknownFields() throws Exception {
        String raw = "[{\"id\":2,\"LEFT\":20,\"TOP\":30,\"WIDTH\":40,\"HEIGHT\":50,\"EXTRA\":9},"
                + "{\"id\":1,\"LEFT\":10,\"TOP\":11,\"WIDTH\":12,\"HEIGHT\":13}]";
        String normalized = VirtualControlPresetStore.normalizeGamepadData(raw);
        JSONArray array = new JSONArray(normalized);
        assertEquals(2, array.length());
        assertEquals(1, array.getJSONObject(0).getInt("id"));
        assertEquals(2, array.getJSONObject(1).getInt("id"));
        assertFalse(array.getJSONObject(0).has("EXTRA"));
        assertEquals(10, array.getJSONObject(0).getInt("LEFT"));
        assertEquals(normalized, VirtualControlPresetStore.normalizeGamepadData(normalized));
    }

    @Test
    public void gamepadSnapshotRejectsBrokenOrDuplicateEntries() {
        String[] invalid = {
                "",
                "{broken",
                "[]",
                "[{\"id\":0,\"LEFT\":1,\"TOP\":2,\"WIDTH\":3,\"HEIGHT\":4}]",
                "[{\"id\":1,\"LEFT\":1,\"TOP\":2,\"WIDTH\":3}]",
                "[{\"id\":1,\"LEFT\":1,\"TOP\":2,\"WIDTH\":0,\"HEIGHT\":4}]",
                "[{\"id\":1,\"LEFT\":1,\"TOP\":2,\"WIDTH\":3,\"HEIGHT\":4},"
                        + "{\"id\":1,\"LEFT\":5,\"TOP\":6,\"WIDTH\":7,\"HEIGHT\":8}]"
        };
        for (String raw : invalid) {
            try {
                VirtualControlPresetStore.normalizeGamepadData(raw);
                fail("expected invalid snapshot to throw: " + raw);
            } catch (JSONException expected) {
            }
        }
    }

    @Test
    public void exportFormatRoundTripsAndChecksKind() throws Exception {
        String gamepad = "[{\"id\":1,\"LEFT\":10,\"TOP\":20,\"WIDTH\":30,\"HEIGHT\":40}]";
        String json = VirtualControlPresetStore.exportJson(
                VirtualControlPresetStore.Kind.GAMEPAD, "我的/手柄", gamepad);
        JSONObject root = new JSONObject(json);
        assertEquals(VirtualControlPresetStore.FORMAT, root.getString("format"));
        assertEquals(VirtualControlPresetStore.VERSION, root.getInt("version"));
        assertEquals("gamepad", root.getString("kind"));
        List<VirtualControlPresetStore.ImportPreset> imported =
                VirtualControlPresetStore.parseImportJson(VirtualControlPresetStore.Kind.GAMEPAD, json);
        assertEquals(1, imported.size());
        assertEquals("我的/手柄", imported.get(0).name);
        assertEquals(VirtualControlPresetStore.normalizeGamepadData(gamepad),
                imported.get(0).data);
        try {
            VirtualControlPresetStore.parseImportJson(VirtualControlPresetStore.Kind.KEYS, json);
            fail("kind mismatch should throw");
        } catch (JSONException expected) {
        }
    }

    @Test
    public void keysEmptyLayoutArrayRoundTrips() throws Exception {
        String normalized = VirtualKeyLayoutStore.normalizeLayoutSnapshot("[]");
        assertEquals("[]", normalized);
        assertTrue(VirtualKeyLayoutStore.deserialize("[]").isEmpty());
        assertFalse(VirtualKeyLayoutStore.deserialize(null).isEmpty());
        assertFalse(VirtualKeyLayoutStore.deserialize("").isEmpty());

        String json = VirtualControlPresetStore.exportJson(
                VirtualControlPresetStore.Kind.KEYS, "空白按键", "[]");
        List<VirtualControlPresetStore.ImportPreset> imported =
                VirtualControlPresetStore.parseImportJson(VirtualControlPresetStore.Kind.KEYS, json);
        assertEquals(1, imported.size());
        assertEquals("[]", imported.get(0).data);
    }

    @Test
    public void keysExportUsesStrictLayoutSnapshot() throws Exception {
        String keys = VirtualKeyLayoutStore.serialize(VirtualKeyLayoutStore.defaultGamingLayout());
        String json = VirtualControlPresetStore.exportJson(
                VirtualControlPresetStore.Kind.KEYS, "默认按键", keys);
        List<VirtualControlPresetStore.ImportPreset> imported =
                VirtualControlPresetStore.parseImportJson(VirtualControlPresetStore.Kind.KEYS, json);
        assertEquals(1, imported.size());
        assertEquals(keys, imported.get(0).data);
        JSONObject brokenRoot = new JSONObject(json);
        brokenRoot.getJSONArray("presets").getJSONObject(0).put("data", "{broken");
        try {
            VirtualControlPresetStore.parseImportJson(
                    VirtualControlPresetStore.Kind.KEYS, brokenRoot.toString());
            fail("broken keys data should throw");
        } catch (JSONException expected) {
        }
    }

    @Test
    public void suggestedFileNameSanitizesPathCharacters() {
        String name = VirtualControlPresetStore.suggestedFileName(
                VirtualControlPresetStore.Kind.GAMEPAD, "A/B:C*?\"<>|");
        assertTrue(name.startsWith("piulink-gamepad-A_B_C"));
        assertTrue(name.endsWith(".json"));
        assertFalse(name.contains("/"));
        assertFalse(name.contains(":"));
        assertFalse(name.contains("*"));
    }
}
