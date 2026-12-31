package com.limelight.piulink.virtualkeys;

import org.json.JSONArray;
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
    public static final String TYPE_CUSTOM_WHEEL = "custom_wheel";
    public static final String TYPE_KEY = "key";
    public static final String TYPE_MOUSE_BUTTON = "mouse_button";
    public static final String TYPE_MOUSE_SCROLL = "mouse_scroll";
    public static final String TYPE_MOUSE_DRAG = "mouse_drag";
    public static final String TYPE_SCROLL_PAD = "scroll_pad";
    public static final String TYPE_CAMERA_PAD = "camera_pad";

    public static final int WHEEL_SLOT_COUNT = 8;

    public static final float MIN_PERCENT = 0.04f;
    public static final float MAX_PERCENT = 0.96f;
    public static final float MIN_SIZE_DP = 36f;
    public static final float MAX_SIZE_DP = 220f;
    public static final float MIN_AREA_PERCENT = 0.16f;
    public static final float MAX_AREA_PERCENT = 1.00f;
    public static final float DEFAULT_CAMERA_WIDTH_PERCENT = 0.50f;
    public static final float DEFAULT_CAMERA_HEIGHT_PERCENT = 0.86f;
    public static final float MIN_CAMERA_SENSITIVITY = 0.30f;
    public static final float MAX_CAMERA_SENSITIVITY = 3.00f;
    public static final float DEFAULT_CAMERA_SENSITIVITY = 1.00f;

    public final String id;
    public final String type;
    public String label;
    public boolean customLabel;
    public final int vk;
    public final byte modifiers;
    public final byte mouseButton;
    public final byte scrollDelta;
    public float xPercent;
    public float yPercent;
    public float sizeDp;
    public boolean toggle;
    public boolean holdUntilRelease = true;
    public float widthPercent = DEFAULT_CAMERA_WIDTH_PERCENT;
    public float heightPercent = DEFAULT_CAMERA_HEIGHT_PERCENT;
    public float cameraSensitivity = DEFAULT_CAMERA_SENSITIVITY;
    /** Mouse button auto-held while swiping a camera pad (0 = FPS free look, 1 = LMB drag, 3 = RMB drag). */
    public byte cameraHoldButton = 0;
    public boolean cameraInvertX = false;
    public boolean cameraInvertY = false;
    public final VirtualKeySlot[] wheelSlots;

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
        this(id, type, label, vk, modifiers, mouseButton, scrollDelta, xPercent, yPercent, sizeDp, toggle, null);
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
            boolean toggle,
            VirtualKeySlot[] wheelSlots) {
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
        this.wheelSlots = normalizeSlots(wheelSlots);
    }

    public static VirtualKeySlot[] emptyWheelSlots() {
        return normalizeSlots(null);
    }

    public static VirtualKeySlot[] normalizeSlots(VirtualKeySlot[] source) {
        VirtualKeySlot[] slots = new VirtualKeySlot[WHEEL_SLOT_COUNT];
        for (int i = 0; i < WHEEL_SLOT_COUNT; i++) {
            VirtualKeySlot slot = source != null && i < source.length ? source[i] : null;
            slots[i] = slot != null ? slot.copy() : new VirtualKeySlot(0, (byte) 0, "");
        }
        return slots;
    }

    public boolean isWheel() {
        return TYPE_WASD_WHEEL.equals(type) || TYPE_ARROW_WHEEL.equals(type);
    }

    public boolean isCustomWheel() {
        return TYPE_CUSTOM_WHEEL.equals(type);
    }

    public boolean isCameraPad() {
        return TYPE_CAMERA_PAD.equals(type);
    }

    public void setAreaPercent(float width, float height) {
        this.widthPercent = clamp(width, MIN_AREA_PERCENT, MAX_AREA_PERCENT);
        this.heightPercent = clamp(height, MIN_AREA_PERCENT, MAX_AREA_PERCENT);
    }

    public void setCameraSensitivity(float sensitivity) {
        this.cameraSensitivity = clamp(sensitivity, MIN_CAMERA_SENSITIVITY, MAX_CAMERA_SENSITIVITY);
    }

    public VirtualKeySlot getWheelSlot(int direction) {
        if (direction < 0 || direction >= wheelSlots.length) {
            return null;
        }
        return wheelSlots[direction];
    }

    public VirtualKeyItem copy() {
        VirtualKeyItem copy = new VirtualKeyItem(id, type, label, vk, modifiers, mouseButton, scrollDelta,
                xPercent, yPercent, sizeDp, toggle, wheelSlots);
        copy.holdUntilRelease = holdUntilRelease;
        copy.customLabel = customLabel;
        copy.widthPercent = widthPercent;
        copy.heightPercent = heightPercent;
        copy.cameraSensitivity = cameraSensitivity;
        copy.cameraHoldButton = cameraHoldButton;
        copy.cameraInvertX = cameraInvertX;
        copy.cameraInvertY = cameraInvertY;
        return copy;
    }

    public boolean hasCustomLabel() {
        return customLabel && label != null && !label.trim().isEmpty();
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
        if (customLabel) obj.put("customLabel", true);
        obj.put("vk", vk);
        if (modifiers != 0) obj.put("modifiers", (int) modifiers);
        obj.put("mouseButton", (int) mouseButton);
        obj.put("scrollDelta", (int) scrollDelta);
        obj.put("xPercent", (double) xPercent);
        obj.put("yPercent", (double) yPercent);
        obj.put("sizeDp", (double) sizeDp);
        obj.put("toggle", toggle);
        if (isCustomWheel()) {
            JSONArray slotsArray = new JSONArray();
            for (VirtualKeySlot slot : wheelSlots) {
                slotsArray.put(slot.toJson());
            }
            obj.put("wheelSlots", slotsArray);
            obj.put("holdUntilRelease", holdUntilRelease);
        }
        if (isCameraPad()) {
            obj.put("widthPercent", (double) widthPercent);
            obj.put("heightPercent", (double) heightPercent);
            obj.put("cameraSensitivity", (double) cameraSensitivity);
            if (cameraHoldButton != 0) obj.put("cameraHoldButton", (int) cameraHoldButton);
            if (cameraInvertX) obj.put("cameraInvertX", true);
            if (cameraInvertY) obj.put("cameraInvertY", true);
        }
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
        boolean hasCustomFlag = obj.has("customLabel");
        boolean customLabel = obj.optBoolean("customLabel", false);
        if (!hasCustomFlag && TYPE_MOUSE_DRAG.equals(type) && "左键拖".equals(label)) {
            // Keep older saved layouts in sync with the shorter drag-key caption;
            // the button itself now draws the left-mouse glyph instead of text.
            label = "左键";
        }
        if (!hasCustomFlag) {
            customLabel = hasLegacyCustomLabel(type, mouseButtonOf(obj), label);
        }
        int vk = obj.optInt("vk", 0);
        byte modifiers = (byte) obj.optInt("modifiers", 0);
        byte mouseButton = (byte) obj.optInt("mouseButton", 0);
        byte scrollDelta = (byte) obj.optInt("scrollDelta", 0);
        float xPercent = (float) obj.optDouble("xPercent", 0.5);
        float yPercent = (float) obj.optDouble("yPercent", 0.5);
        float sizeDp = (float) obj.optDouble("sizeDp", defaultSizeDp(type));
        boolean toggle = obj.optBoolean("toggle", false);
        VirtualKeySlot[] slots = null;
        if (TYPE_CUSTOM_WHEEL.equals(type)) {
            slots = emptyWheelSlots();
            JSONArray slotsArray = obj.optJSONArray("wheelSlots");
            if (slotsArray != null) {
                for (int i = 0; i < Math.min(slotsArray.length(), WHEEL_SLOT_COUNT); i++) {
                    slots[i] = VirtualKeySlot.fromJson(slotsArray.optJSONObject(i));
                }
            }
        }
        VirtualKeyItem item = new VirtualKeyItem(id, type, label, vk, modifiers, mouseButton, scrollDelta,
                xPercent, yPercent, sizeDp, toggle, slots);
        item.customLabel = customLabel;
        if (TYPE_CUSTOM_WHEEL.equals(type)) {
            item.holdUntilRelease = obj.optBoolean("holdUntilRelease", true);
        }
        if (TYPE_CAMERA_PAD.equals(type)) {
            item.setAreaPercent(
                    (float) obj.optDouble("widthPercent", DEFAULT_CAMERA_WIDTH_PERCENT),
                    (float) obj.optDouble("heightPercent", DEFAULT_CAMERA_HEIGHT_PERCENT));
            item.setCameraSensitivity(
                    (float) obj.optDouble("cameraSensitivity", DEFAULT_CAMERA_SENSITIVITY));
            int holdBtn = obj.optInt("cameraHoldButton", 0);
            item.cameraHoldButton = (holdBtn == 1 || holdBtn == 3) ? (byte) holdBtn : (byte) 0;
            item.cameraInvertX = obj.optBoolean("cameraInvertX", false);
            item.cameraInvertY = obj.optBoolean("cameraInvertY", false);
        }
        return item;
    }

    private static byte mouseButtonOf(JSONObject obj) {
        return (byte) obj.optInt("mouseButton", 0);
    }

    private static boolean hasLegacyCustomLabel(String type, byte mouseButton, String label) {
        if (TYPE_MOUSE_BUTTON.equals(type)) {
            String defaultLabel;
            switch (mouseButton) {
                case 0x01: defaultLabel = "左键"; break;
                case 0x03: defaultLabel = "右键"; break;
                case 0x02: defaultLabel = "中键"; break;
                default: defaultLabel = ""; break;
            }
            return !defaultLabel.isEmpty() && !defaultLabel.equals(label);
        }
        if (TYPE_MOUSE_DRAG.equals(type)) {
            return !"左键".equals(label);
        }
        if (TYPE_SCROLL_PAD.equals(type)) {
            return !label.isEmpty() && !"滚轮".equals(label) && !"滾輪".equals(label)
                    && !"Wheel".equalsIgnoreCase(label);
        }
        return false;
    }

    public static float defaultSizeDp(String type) {
        if (TYPE_WASD_WHEEL.equals(type) || TYPE_ARROW_WHEEL.equals(type)) {
            return 156.0f;
        }
        if (TYPE_CUSTOM_WHEEL.equals(type)) {
            return 92.0f;
        }
        if (TYPE_SCROLL_PAD.equals(type)) {
            return 68.0f;
        }
        if (TYPE_MOUSE_DRAG.equals(type)) {
            return 84.0f;
        }
        if (TYPE_CAMERA_PAD.equals(type)) {
            return 160.0f;
        }
        return 54.0f;
    }

    public static boolean isKnownType(String type) {
        return TYPE_WASD_WHEEL.equals(type)
                || TYPE_ARROW_WHEEL.equals(type)
                || TYPE_CUSTOM_WHEEL.equals(type)
                || TYPE_KEY.equals(type)
                || TYPE_MOUSE_BUTTON.equals(type)
                || TYPE_MOUSE_SCROLL.equals(type)
                || TYPE_MOUSE_DRAG.equals(type)
                || TYPE_SCROLL_PAD.equals(type)
                || TYPE_CAMERA_PAD.equals(type);
    }

    public static float clamp(float value, float min, float max) {
        if (Float.isNaN(value)) {
            return (min + max) * 0.5f;
        }
        return Math.max(min, Math.min(max, value));
    }
}
