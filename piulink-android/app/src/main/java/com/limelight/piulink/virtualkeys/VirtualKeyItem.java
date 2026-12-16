package com.limelight.piulink.virtualkeys;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.Objects;

/**
 * Serializable definition of one on-screen virtual control item (WASD/Arrow wheel, keyboard key,
 * mouse button, or mouse scroll action) using normalized screen percentages.
 */
public final class VirtualKeyItem {
    public static final String TYPE_WASD_WHEEL = "wasd_wheel";
    public static final String TYPE_ARROW_WHEEL = "arrow_wheel";
    public static final String TYPE_KEY = "key";
    public static final String TYPE_MOUSE_BUTTON = "mouse_button";
    public static final String TYPE_MOUSE_SCROLL = "mouse_scroll";

    public static final float MIN_PERCENT = 0.04f;
    public static final float MAX_PERCENT = 0.96f;
    public static final float MIN_SIZE_DP = 36f;
    public static final float MAX_SIZE_DP = 220f;

    public final String id;
    public final String type;
    public final String label;
    public final int vk;
    public final byte modifiers;
    public final byte mouseButton;
    public final byte scrollDelta;
    public float xPercent;
    public float yPercent;
    public float sizeDp;
    public boolean toggle;

    public VirtualKeyItem(
            String id,
            String type,
            String label,
            int vk,
            byte mouseButton,
            byte scrollDelta,
            float xPercent,
            float yPercent,
            float sizeDp,
            boolean toggle) {
        this(id, type, label, vk, (byte) 0, mouseButton, scrollDelta, xPercent, yPercent, sizeDp, toggle);
    }

    public VirtualKeyItem(
            String id,
            String type,
            String label,
            int vk,
            byte modifiers,
            byte mouseButton,
            byte scrollDelta,
            float xPercent,
            float yPercent,
            float sizeDp,
            boolean toggle) {
        this.id = Objects.requireNonNull(id, "id");
        this.type = Objects.requireNonNull(type, "type");
        this.label = label != null ? label : "";
        this.vk = vk;
        this.modifiers = modifiers;
        this.mouseButton = mouseButton;
        this.scrollDelta = scrollDelta;
        this.xPercent = clamp(xPercent, MIN_PERCENT, MAX_PERCENT);
        this.yPercent = clamp(yPercent, MIN_PERCENT, MAX_PERCENT);
        this.sizeDp = clamp(sizeDp, MIN_SIZE_DP, MAX_SIZE_DP);
        this.toggle = toggle;
    }

    public boolean isWheel() {
        return TYPE_WASD_WHEEL.equals(type) || TYPE_ARROW_WHEEL.equals(type);
    }

    public VirtualKeyItem copy() {
        return new VirtualKeyItem(id, type, label, vk, modifiers, mouseButton, scrollDelta, xPercent, yPercent, sizeDp, toggle);
    }

    public void setPositionPercent(float x, float y) {
        this.xPercent = clamp(x, MIN_PERCENT, MAX_PERCENT);
        this.yPercent = clamp(y, MIN_PERCENT, MAX_PERCENT);
    }

    public void setSizeDp(float dp) {
        this.sizeDp = clamp(dp, MIN_SIZE_DP, MAX_SIZE_DP);
    }

    public JSONObject toJson() throws JSONException {
        JSONObject obj = new JSONObject();
        obj.put("id", id);
        obj.put("type", type);
        obj.put("label", label);
        obj.put("vk", vk);
        if (modifiers != 0) obj.put("modifiers", (int) modifiers);
        obj.put("mouseButton", (int) mouseButton);
        obj.put("scrollDelta", (int) scrollDelta);
        obj.put("xPercent", (double) xPercent);
        obj.put("yPercent", (double) yPercent);
        obj.put("sizeDp", (double) sizeDp);
        obj.put("toggle", toggle);
        return obj;
    }

    public static VirtualKeyItem fromJson(JSONObject obj) {
        if (obj == null) {
            return null;
        }
        String id = obj.optString("id", "").trim();
        String type = obj.optString("type", "").trim();
        if (id.isEmpty() || !isKnownType(type)) {
            return null;
        }
        String label = obj.optString("label", "");
        int vk = obj.optInt("vk", 0);
        byte modifiers = (byte) obj.optInt("modifiers", 0);
        byte mouseButton = (byte) obj.optInt("mouseButton", 0);
        byte scrollDelta = (byte) obj.optInt("scrollDelta", 0);
        float xPercent = (float) obj.optDouble("xPercent", 0.5);
        float yPercent = (float) obj.optDouble("yPercent", 0.5);
        float sizeDp = (float) obj.optDouble("sizeDp", TYPE_WASD_WHEEL.equals(type) || TYPE_ARROW_WHEEL.equals(type) ? 156.0 : 54.0);
        boolean toggle = obj.optBoolean("toggle", false);
        return new VirtualKeyItem(id, type, label, vk, modifiers, mouseButton, scrollDelta, xPercent, yPercent, sizeDp, toggle);
    }

    public static boolean isKnownType(String type) {
        return TYPE_WASD_WHEEL.equals(type)
                || TYPE_ARROW_WHEEL.equals(type)
                || TYPE_KEY.equals(type)
                || TYPE_MOUSE_BUTTON.equals(type)
                || TYPE_MOUSE_SCROLL.equals(type);
    }

    public static float clamp(float value, float min, float max) {
        if (Float.isNaN(value)) {
            return (min + max) * 0.5f;
        }
        return Math.max(min, Math.min(max, value));
    }
}
