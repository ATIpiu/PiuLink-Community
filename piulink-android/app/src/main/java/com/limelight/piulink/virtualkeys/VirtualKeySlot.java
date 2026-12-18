package com.limelight.piulink.virtualkeys;

import org.json.JSONException;
import org.json.JSONObject;

/**
 * One direction slot of a custom 8-way virtual wheel: the key chord to press plus its display name.
 */
public final class VirtualKeySlot {
    public int vk;
    public byte modifiers;
    public String label;

    public VirtualKeySlot(int vk, byte modifiers, String label) {
        this.vk = vk & 0xFF;
        this.modifiers = modifiers;
        this.label = label != null ? label : "";
    }

    public boolean isEmpty() {
        return vk == 0;
    }

    public VirtualKeySlot copy() {
        return new VirtualKeySlot(vk, modifiers, label);
    }

    public JSONObject toJson() throws JSONException {
        JSONObject obj = new JSONObject();
        obj.put("vk", vk);
        if (modifiers != 0) {
            obj.put("modifiers", (int) modifiers);
        }
        obj.put("label", label);
        return obj;
    }

    public static VirtualKeySlot fromJson(JSONObject obj) {
        if (obj == null) {
            return new VirtualKeySlot(0, (byte) 0, "");
        }
        return new VirtualKeySlot(
                obj.optInt("vk", 0),
                (byte) obj.optInt("modifiers", 0),
                obj.optString("label", ""));
    }
}
