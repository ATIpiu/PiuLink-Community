package com.limelight.binding.input.virtual_controller;

import java.util.List;

/**
 * Pure layout presets for the on-screen gamepad. Coordinates are in pixels inside the usable
 * stream area so the transforms can be reused after rotation without storing stale positions.
 */
public final class VirtualControllerLayoutPresets {
    public static final int PRESET_STANDARD = 0;
    public static final int PRESET_COMPACT = 1;
    public static final int PRESET_LEFT_HANDED = 2;
    public static final int PRESET_CUSTOM = -1;

    private static final String[] NAMES = {"标准布局", "紧凑布局", "左手模式"};
    private static final float COMPACT_SCALE = 0.82f;

    private VirtualControllerLayoutPresets() {}

    public static int count() {
        return NAMES.length;
    }

    public static int normalize(int index) {
        return index >= 0 && index < NAMES.length ? index : PRESET_STANDARD;
    }

    public static String name(int index) {
        return NAMES[normalize(index)];
    }

    public static String nameOrCustom(int index) {
        if (index == PRESET_CUSTOM) {
            return "自定义布局";
        }
        return name(index);
    }

    public static String[] names() {
        return NAMES.clone();
    }

    public static final class Box {
        public final int elementId;
        public int left;
        public int top;
        public int width;
        public int height;

        public Box(int elementId, int left, int top, int width, int height) {
            this.elementId = elementId;
            this.left = left;
            this.top = top;
            this.width = width;
            this.height = height;
        }
    }

    /**
     * Mutates the supplied element boxes into the selected preset. Unknown indexes fall back to
     * the standard layout.
     */
    public static void apply(int presetIndex, List<Box> boxes, int safeLeft,
                             int usableWidth, int usableHeight) {
        if (boxes == null || boxes.isEmpty()) {
            return;
        }
        int preset = normalize(presetIndex);
        if (preset == PRESET_STANDARD) {
            return;
        }
        int maxRight = safeLeft + Math.max(1, usableWidth);
        int maxBottom = Math.max(1, usableHeight);
        for (Box box : boxes) {
            if (box == null) continue;
            if (preset == PRESET_COMPACT) {
                compact(box, safeLeft, maxRight, maxBottom);
            } else if (preset == PRESET_LEFT_HANDED) {
                mirror(box, safeLeft, maxRight, maxBottom);
            }
        }
    }

    private static void compact(Box box, int minLeft, int maxRight, int maxBottom) {
        int availWidth = Math.max(1, maxRight - minLeft);
        int availHeight = Math.max(1, maxBottom);
        int centerX = box.left + box.width / 2;
        int centerY = box.top + box.height / 2;
        int minW = Math.min(20, availWidth);
        int minH = Math.min(20, availHeight);
        box.width = Math.max(minW, Math.min(availWidth, Math.round(box.width * COMPACT_SCALE)));
        box.height = Math.max(minH, Math.min(availHeight, Math.round(box.height * COMPACT_SCALE)));
        box.left = clamp(centerX - box.width / 2, minLeft, maxRight - box.width);
        box.top = clamp(centerY - box.height / 2, 0, maxBottom - box.height);
    }

    private static void mirror(Box box, int minLeft, int maxRight, int maxBottom) {
        int availWidth = Math.max(1, maxRight - minLeft);
        int availHeight = Math.max(1, maxBottom);
        box.width = Math.max(1, Math.min(box.width, availWidth));
        box.height = Math.max(1, Math.min(box.height, availHeight));
        int mirroredLeft = minLeft + availWidth - (box.left - minLeft) - box.width;
        box.left = clamp(mirroredLeft, minLeft, maxRight - box.width);
        box.top = clamp(box.top, 0, maxBottom - box.height);
    }

    private static int clamp(int value, int min, int max) {
        if (max < min) return min;
        return Math.max(min, Math.min(max, value));
    }
}
