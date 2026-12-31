package com.limelight.piulink.virtualkeys;

import android.content.Context;
import android.content.SharedPreferences;

import com.limelight.nvstream.input.MouseButtonPacket;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;

/**
 * Persistence, UU-style default gaming layout, and categorized preset catalog for virtual keys.
 */
public final class VirtualKeyLayoutStore {
    public static final String PREFS_NAME = "piulink_virtual_keys_v1";
    private static final String KEY_ENABLED = "enabled";
    private static final String HOST_KEY_ENABLED = "piulink_virtual_keys_enabled";
    private static final String KEY_OPACITY = "opacity";
    private static final String KEY_ITEMS = "items_json";
    private static final String KEY_LAYOUT_PRESET = "layout_preset";

    public static final int DEFAULT_OPACITY = 70;
    public static final int MIN_OPACITY = 20;
    public static final int MAX_OPACITY = 100;

    public static final int LAYOUT_PRESET_STANDARD = 0;
    public static final int LAYOUT_PRESET_COMPACT = 1;
    public static final int LAYOUT_PRESET_ARROW = 2;
    public static final int LAYOUT_PRESET_LEFT_HANDED = 3;
    public static final int LAYOUT_PRESET_3D_FPS = 4;
    public static final int LAYOUT_PRESET_3D_ARPG = 5;
    public static final int LAYOUT_PRESET_3D_SOULS = 6;
    public static final int LAYOUT_PRESET_3D_MMO = 7;
    public static final int LAYOUT_PRESET_TACTICAL_SHOOTER = 8;
    public static final int LAYOUT_PRESET_SANDBOX_MC = 9;
    public static final int LAYOUT_PRESET_CUSTOM = -1;

    private static final String[] LAYOUT_PRESET_NAMES = {
            "标准布局",
            "紧凑布局",
            "方向键布局",
            "左手布局",
            "3D 通用 / FPS（右半屏视角）",
            "原神 / 鸣潮 / 绝区零",
            "黑神话：悟空 / 魂系动作",
            "魔兽世界 / FF14（MMO 右键视角）",
            "三角洲 / PUBG / 瓦罗兰特",
            "我的世界 / 沙盒建造"
    };
    private static final float COMPACT_SCALE = 0.82f;

    private VirtualKeyLayoutStore() {}

    public static final class PresetEntry {
        public final String title;
        public final String type;
        public final String label;
        public final int vk;
        public final byte mouseButton;
        public final byte scrollDelta;
        public final float sizeDp;
        public final boolean toggle;
        public final VirtualKeySlot[] wheelSlots;

        PresetEntry(String title, String type, String label, int vk, byte mouseButton, byte scrollDelta, float sizeDp, boolean toggle) {
            this(title, type, label, vk, mouseButton, scrollDelta, sizeDp, toggle, null);
        }

        PresetEntry(String title, String type, String label, int vk, byte mouseButton, byte scrollDelta,
                    float sizeDp, boolean toggle, VirtualKeySlot[] wheelSlots) {
            this.title = title;
            this.type = type;
            this.label = label;
            this.vk = vk;
            this.mouseButton = mouseButton;
            this.scrollDelta = scrollDelta;
            this.sizeDp = sizeDp;
            this.toggle = toggle;
            this.wheelSlots = wheelSlots;
        }

        public VirtualKeyItem instantiate(float xPercent, float yPercent) {
            String id = "vk_" + UUID.randomUUID().toString().replace("-", "").substring(0, 10);
            return new VirtualKeyItem(id, type, label, vk, (byte) 0, mouseButton, scrollDelta,
                    xPercent, yPercent, sizeDp, toggle, wheelSlots);
        }
    }

    public static final class PresetCategory {
        public final String name;
        public final List<PresetEntry> entries;

        PresetCategory(String name, List<PresetEntry> entries) {
            this.name = name;
            this.entries = entries;
        }
    }

    public static boolean isEnabled(Context context) {
        return prefs(context).getBoolean(KEY_ENABLED, false);
    }

    public static boolean isEnabled(Context context, String hostUuid) {
        boolean legacyDefault = isEnabled(context);
        if (hostUuid == null || hostUuid.trim().isEmpty()) {
            return legacyDefault;
        }
        return com.limelight.preferences.HostStreamPreferences.getBoolean(
                context, hostUuid, HOST_KEY_ENABLED, legacyDefault);
    }

    public static void setEnabled(Context context, boolean enabled) {
        prefs(context).edit().putBoolean(KEY_ENABLED, enabled).apply();
    }

    public static void setEnabled(Context context, String hostUuid, boolean enabled) {
        if (hostUuid != null && !hostUuid.trim().isEmpty()) {
            com.limelight.preferences.HostStreamPreferences.putBoolean(
                    context, hostUuid, HOST_KEY_ENABLED, enabled);
        } else {
            setEnabled(context, enabled);
        }
    }

    public static int getOpacity(Context context) {
        return clampOpacity(prefs(context).getInt(KEY_OPACITY, DEFAULT_OPACITY));
    }

    public static void setOpacity(Context context, int opacity) {
        prefs(context).edit().putInt(KEY_OPACITY, clampOpacity(opacity)).apply();
    }

    public static int clampOpacity(int opacity) {
        return Math.max(MIN_OPACITY, Math.min(MAX_OPACITY, opacity));
    }

    public static List<VirtualKeyItem> loadLayout(Context context) {
        String raw = prefs(context).getString(KEY_ITEMS, null);
        return deserialize(raw);
    }

    public static void saveLayout(Context context, List<VirtualKeyItem> items) {
        String raw = serialize(items);
        prefs(context).edit()
                .putString(KEY_ITEMS, raw)
                .putInt(KEY_LAYOUT_PRESET, matchingLayoutPreset(raw))
                .apply();
    }

    public static List<VirtualKeyItem> resetLayout(Context context) {
        List<VirtualKeyItem> defaults = defaultGamingLayout();
        saveLayout(context, defaults);
        return defaults;
    }

    public static int getLayoutPreset(Context context) {
        SharedPreferences preferences = prefs(context);
        if (!preferences.contains(KEY_LAYOUT_PRESET)) {
            String raw = preferences.getString(KEY_ITEMS, null);
            return raw == null ? LAYOUT_PRESET_STANDARD : matchingLayoutPreset(raw);
        }
        int preset = preferences.getInt(KEY_LAYOUT_PRESET, LAYOUT_PRESET_STANDARD);
        if (preset == LAYOUT_PRESET_CUSTOM) {
            return LAYOUT_PRESET_CUSTOM;
        }
        return normalizeLayoutPreset(preset);
    }

    public static boolean isCustomLayout(Context context) {
        return getLayoutPreset(context) == LAYOUT_PRESET_CUSTOM;
    }

    public static String getLayoutPresetName(Context context) {
        int preset = getLayoutPreset(context);
        return preset == LAYOUT_PRESET_CUSTOM
                ? "自定义布局"
                : LAYOUT_PRESET_NAMES[normalizeLayoutPreset(preset)];
    }

    public static int getLayoutPresetCount() {
        return LAYOUT_PRESET_NAMES.length;
    }

    public static String[] getLayoutPresetNames() {
        return LAYOUT_PRESET_NAMES.clone();
    }

    public static String getLayoutPresetName(int presetIndex) {
        return LAYOUT_PRESET_NAMES[normalizeLayoutPreset(presetIndex)];
    }

    private static int normalizeLayoutPreset(int presetIndex) {
        return presetIndex >= 0 && presetIndex < LAYOUT_PRESET_NAMES.length
                ? presetIndex
                : LAYOUT_PRESET_STANDARD;
    }

    private static int matchingLayoutPreset(String raw) {
        for (int i = 0; i < LAYOUT_PRESET_NAMES.length; i++) {
            if (serialize(layoutForPreset(i)).equals(raw)) {
                return i;
            }
        }
        return LAYOUT_PRESET_CUSTOM;
    }

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
    }

    public static List<VirtualKeyItem> defaultGamingLayout() {
        List<VirtualKeyItem> items = new ArrayList<>();
        // Left side: WASD wheel + common movement modifiers & menu keys
        items.add(new VirtualKeyItem("default_wasd", VirtualKeyItem.TYPE_WASD_WHEEL, "WASD", 0, (byte) 0, (byte) 0, 0.15f, 0.72f, 156f, false));
        items.add(key("default_shift", "Shift", 0xA0, 0.07f, 0.44f, 54f, false));
        items.add(key("default_ctrl", "Ctrl", 0xA2, 0.07f, 0.29f, 52f, false));
        items.add(key("default_tab", "Tab", 0x09, 0.18f, 0.16f, 50f, false));
        items.add(key("default_esc", "Esc", 0x1B, 0.07f, 0.14f, 48f, false));

        // Right side: mouse primary/secondary, jump, interact & skills
        items.add(mouse("default_lmb", "左键", MouseButtonPacket.BUTTON_LEFT, 0.86f, 0.66f, 74f));
        items.add(mouse("default_rmb", "右键", MouseButtonPacket.BUTTON_RIGHT, 0.75f, 0.75f, 62f));
        items.add(key("default_space", "Space", 0x20, 0.88f, 0.85f, 66f, false));
        items.add(key("default_e", "E", 0x45, 0.77f, 0.50f, 54f, false));
        items.add(key("default_f", "F", 0x46, 0.88f, 0.46f, 54f, false));
        items.add(key("default_r", "R", 0x52, 0.67f, 0.60f, 52f, false));
        items.add(key("default_q", "Q", 0x51, 0.68f, 0.42f, 52f, false));
        return items;
    }

    public static List<VirtualKeyItem> layoutForPreset(int presetIndex) {
        switch (normalizeLayoutPreset(presetIndex)) {
            case LAYOUT_PRESET_COMPACT:
                return compactGamingLayout();
            case LAYOUT_PRESET_ARROW:
                return arrowWheelGamingLayout();
            case LAYOUT_PRESET_LEFT_HANDED:
                return leftHandedGamingLayout();
            case LAYOUT_PRESET_3D_FPS:
                return fps3dGamingLayout();
            case LAYOUT_PRESET_3D_ARPG:
                return arpg3dGamingLayout();
            case LAYOUT_PRESET_3D_SOULS:
                return souls3dGamingLayout();
            case LAYOUT_PRESET_3D_MMO:
                return mmo3dGamingLayout();
            case LAYOUT_PRESET_TACTICAL_SHOOTER:
                return tacticalShooterLayout();
            case LAYOUT_PRESET_SANDBOX_MC:
                return sandboxMinecraftLayout();
            case LAYOUT_PRESET_STANDARD:
            default:
                return defaultGamingLayout();
        }
    }

    /** UU-style general 3D / FPS layout: WASD on left, right-half 3D camera look pad + combat keys on right. */
    private static List<VirtualKeyItem> fps3dGamingLayout() {
        List<VirtualKeyItem> items = new ArrayList<>();
        items.add(cameraPad("fps_camera", "视角区", 0.75f, 0.50f, 0.50f, 0.86f, 1.0f, (byte) 0));
        items.add(new VirtualKeyItem("fps_wasd", VirtualKeyItem.TYPE_WASD_WHEEL, "WASD", 0, (byte) 0, (byte) 0, 0.15f, 0.72f, 156f, false));
        items.add(key("fps_shift", "疾跑", 0xA0, 0.07f, 0.44f, 52f, false));
        items.add(key("fps_ctrl", "下蹲", 0xA2, 0.07f, 0.29f, 50f, false));
        items.add(key("fps_tab", "背包", 0x09, 0.17f, 0.15f, 48f, false));
        items.add(key("fps_esc", "Esc", 0x1B, 0.07f, 0.15f, 46f, false));

        items.add(mouse("fps_lmb", "开火", MouseButtonPacket.BUTTON_LEFT, 0.86f, 0.64f, 76f));
        items.add(mouse("fps_rmb", "瞄准", MouseButtonPacket.BUTTON_RIGHT, 0.74f, 0.74f, 62f));
        items.add(key("fps_space", "跳跃", 0x20, 0.89f, 0.85f, 64f, false));
        items.add(key("fps_r", "换弹", 0x52, 0.66f, 0.60f, 52f, false));
        items.add(key("fps_e", "互动", 0x45, 0.76f, 0.46f, 52f, false));
        items.add(key("fps_f", "拾取", 0x46, 0.88f, 0.44f, 52f, false));
        items.add(key("fps_q", "Q", 0x51, 0.66f, 0.42f, 50f, false));
        items.add(key("fps_g", "投掷", 0x47, 0.62f, 0.82f, 48f, false));
        items.add(key("fps_1", "1", 0x31, 0.43f, 0.89f, 44f, false));
        items.add(key("fps_2", "2", 0x32, 0.50f, 0.89f, 44f, false));
        items.add(key("fps_3", "3", 0x33, 0.57f, 0.89f, 44f, false));
        return items;
    }

    /** UU-style 3D open-world ARPG layout (Genshin Impact / Wuthering Waves / ZZZ). */
    private static List<VirtualKeyItem> arpg3dGamingLayout() {
        List<VirtualKeyItem> items = new ArrayList<>();
        items.add(cameraPad("arpg_camera", "视角区", 0.75f, 0.50f, 0.50f, 0.86f, 1.0f, (byte) 0));
        items.add(new VirtualKeyItem("arpg_wasd", VirtualKeyItem.TYPE_WASD_WHEEL, "WASD", 0, (byte) 0, (byte) 0, 0.15f, 0.73f, 156f, false));
        items.add(key("arpg_esc", "菜单", 0x1B, 0.06f, 0.14f, 46f, false));
        items.add(key("arpg_m", "地图", 0x4D, 0.15f, 0.14f, 46f, false));
        items.add(key("arpg_b", "背包", 0x42, 0.24f, 0.14f, 46f, false));
        items.add(key("arpg_alt", "呼出光标", 0xA4, 0.07f, 0.42f, 50f, false));

        // Character switch 1-4 stacked on upper-right edge like mobile ARPGs
        items.add(key("arpg_1", "1", 0x31, 0.93f, 0.20f, 44f, false));
        items.add(key("arpg_2", "2", 0x32, 0.93f, 0.31f, 44f, false));
        items.add(key("arpg_3", "3", 0x33, 0.93f, 0.42f, 44f, false));
        items.add(key("arpg_4", "4", 0x34, 0.93f, 0.53f, 44f, false));

        // Core combat arc: Attack (LMB), Dash (RMB), Jump (Space), Skill (E), Burst (Q), Interact (F)
        items.add(mouse("arpg_lmb", "普攻", MouseButtonPacket.BUTTON_LEFT, 0.85f, 0.74f, 76f));
        items.add(mouse("arpg_rmb", "闪避", MouseButtonPacket.BUTTON_RIGHT, 0.73f, 0.83f, 62f));
        items.add(key("arpg_space", "跳跃", 0x20, 0.87f, 0.89f, 58f, false));
        items.add(key("arpg_e", "战技 E", 0x45, 0.74f, 0.64f, 58f, false));
        items.add(key("arpg_q", "大招 Q", 0x51, 0.64f, 0.75f, 58f, false));
        items.add(key("arpg_f", "拾取 F", 0x46, 0.66f, 0.52f, 52f, false));
        return items;
    }

    /** UU-style 3D action / Soulslike layout (Black Myth: Wukong / Elden Ring). */
    private static List<VirtualKeyItem> souls3dGamingLayout() {
        List<VirtualKeyItem> items = new ArrayList<>();
        items.add(cameraPad("souls_camera", "视角区", 0.75f, 0.50f, 0.50f, 0.86f, 1.0f, (byte) 0));
        items.add(new VirtualKeyItem("souls_wasd", VirtualKeyItem.TYPE_WASD_WHEEL, "WASD", 0, (byte) 0, (byte) 0, 0.15f, 0.73f, 156f, false));
        items.add(key("souls_esc", "菜单", 0x1B, 0.06f, 0.14f, 46f, false));
        items.add(key("souls_b", "行囊", 0x42, 0.16f, 0.14f, 46f, false));
        items.add(key("souls_shift", "疾奔", 0xA0, 0.07f, 0.44f, 54f, false));

        // Spells 1-4 along bottom center-right
        items.add(key("souls_1", "定身 1", 0x31, 0.40f, 0.88f, 48f, false));
        items.add(key("souls_2", "身法 2", 0x32, 0.48f, 0.88f, 48f, false));
        items.add(key("souls_3", "毫毛 3", 0x33, 0.56f, 0.88f, 48f, false));
        items.add(key("souls_4", "变身 4", 0x34, 0.64f, 0.88f, 48f, false));

        // Light/Heavy attack, Dodge (Space), Lock-on (MMB), Gourd Heal (R), Spirit (F), Jump (Ctrl)
        items.add(mouse("souls_lmb", "轻击", MouseButtonPacket.BUTTON_LEFT, 0.86f, 0.70f, 76f));
        items.add(mouse("souls_rmb", "重击", MouseButtonPacket.BUTTON_RIGHT, 0.74f, 0.72f, 64f));
        items.add(key("souls_space", "翻滚", 0x20, 0.88f, 0.88f, 64f, false));
        items.add(mouse("souls_mmb", "锁定", MouseButtonPacket.BUTTON_MIDDLE, 0.87f, 0.46f, 54f));
        items.add(key("souls_r", "葫芦 R", 0x52, 0.75f, 0.52f, 54f, false));
        items.add(key("souls_f", "精魄 F", 0x46, 0.64f, 0.62f, 52f, false));
        items.add(key("souls_ctrl", "跳跃", 0xA2, 0.75f, 0.88f, 52f, false));
        return items;
    }

    /** UU-style 3D MMO layout (World of Warcraft / FF14): right-half pad holds RMB automatically while swiping. */
    private static List<VirtualKeyItem> mmo3dGamingLayout() {
        List<VirtualKeyItem> items = new ArrayList<>();
        items.add(cameraPad("mmo_camera", "右键视角", 0.75f, 0.50f, 0.50f, 0.86f, 1.0f, MouseButtonPacket.BUTTON_RIGHT));
        items.add(new VirtualKeyItem("mmo_wasd", VirtualKeyItem.TYPE_WASD_WHEEL, "WASD", 0, (byte) 0, (byte) 0, 0.14f, 0.73f, 152f, false));
        items.add(key("mmo_esc", "Esc", 0x1B, 0.06f, 0.14f, 46f, false));
        items.add(key("mmo_m", "地图", 0x4D, 0.15f, 0.14f, 46f, false));
        items.add(key("mmo_b", "背包", 0x42, 0.24f, 0.14f, 46f, false));
        items.add(key("mmo_tab", "切目标", 0x09, 0.07f, 0.44f, 54f, false));
        items.add(key("mmo_shift", "Shift", 0xA0, 0.17f, 0.44f, 50f, false));

        // Action bar 1-6 + Q/E/R/F + Space + LMB/RMB
        items.add(key("mmo_1", "1", 0x31, 0.36f, 0.88f, 48f, false));
        items.add(key("mmo_2", "2", 0x32, 0.44f, 0.88f, 48f, false));
        items.add(key("mmo_3", "3", 0x33, 0.52f, 0.88f, 48f, false));
        items.add(key("mmo_4", "4", 0x34, 0.60f, 0.88f, 48f, false));
        items.add(key("mmo_5", "5", 0x35, 0.68f, 0.88f, 48f, false));
        items.add(key("mmo_6", "6", 0x36, 0.76f, 0.88f, 48f, false));
        items.add(key("mmo_q", "Q", 0x51, 0.67f, 0.68f, 52f, false));
        items.add(key("mmo_e", "E", 0x45, 0.77f, 0.68f, 52f, false));
        items.add(key("mmo_r", "R", 0x52, 0.77f, 0.52f, 52f, false));
        items.add(key("mmo_f", "互动 F", 0x46, 0.88f, 0.52f, 52f, false));
        items.add(key("mmo_space", "跳跃", 0x20, 0.88f, 0.86f, 60f, false));
        items.add(mouse("mmo_lmb", "左键", MouseButtonPacket.BUTTON_LEFT, 0.88f, 0.69f, 58f));
        return items;
    }

    /** UU-style tactical shooter layout (Delta Force / PUBG / Valorant) with dual fire buttons & peek Q/E. */
    private static List<VirtualKeyItem> tacticalShooterLayout() {
        List<VirtualKeyItem> items = new ArrayList<>();
        items.add(cameraPad("tac_camera", "视角区", 0.75f, 0.50f, 0.50f, 0.86f, 1.15f, (byte) 0));
        items.add(new VirtualKeyItem("tac_wasd", VirtualKeyItem.TYPE_WASD_WHEEL, "WASD", 0, (byte) 0, (byte) 0, 0.15f, 0.73f, 154f, false));
        items.add(mouse("tac_lmb_left", "左开火", MouseButtonPacket.BUTTON_LEFT, 0.10f, 0.36f, 66f));
        items.add(key("tac_shift", "冲刺", 0xA0, 0.21f, 0.44f, 48f, false));
        items.add(key("tac_ctrl", "静步", 0xA2, 0.06f, 0.54f, 46f, false));
        items.add(key("tac_tab", "背包", 0x09, 0.16f, 0.14f, 46f, false));
        items.add(key("tac_m", "地图", 0x4D, 0.25f, 0.14f, 46f, false));
        items.add(key("tac_esc", "Esc", 0x1B, 0.06f, 0.14f, 44f, false));

        // Right-side combat cluster: Fire, ADS, Peek Q/E, Reload, Interact, Jump/Crouch/Prone, Grenade/Heal
        items.add(mouse("tac_lmb_right", "开火", MouseButtonPacket.BUTTON_LEFT, 0.86f, 0.64f, 74f));
        items.add(mouse("tac_rmb", "开镜", MouseButtonPacket.BUTTON_RIGHT, 0.90f, 0.42f, 62f));
        items.add(key("tac_q", "左探 Q", 0x51, 0.66f, 0.36f, 50f, false));
        items.add(key("tac_e", "右探 E", 0x45, 0.76f, 0.36f, 50f, false));
        items.add(key("tac_r", "换弹 R", 0x52, 0.73f, 0.58f, 52f, false));
        items.add(key("tac_f", "互动 F", 0x46, 0.63f, 0.54f, 50f, false));
        items.add(key("tac_space", "跳", 0x20, 0.90f, 0.85f, 58f, false));
        items.add(key("tac_c", "蹲 C", 0x43, 0.79f, 0.86f, 50f, false));
        items.add(key("tac_z", "趴 Z", 0x5A, 0.69f, 0.86f, 48f, false));
        items.add(key("tac_g", "雷 G", 0x47, 0.59f, 0.86f, 46f, false));
        items.add(key("tac_v", "药 V", 0x56, 0.50f, 0.86f, 46f, false));
        return items;
    }

    /** Sandbox / Minecraft 3D building layout with right-half look, wheel hotbar switching, and toggle crouch. */
    private static List<VirtualKeyItem> sandboxMinecraftLayout() {
        List<VirtualKeyItem> items = new ArrayList<>();
        items.add(cameraPad("mc_camera", "视角区", 0.75f, 0.50f, 0.50f, 0.86f, 1.0f, (byte) 0));
        items.add(new VirtualKeyItem("mc_wasd", VirtualKeyItem.TYPE_WASD_WHEEL, "WASD", 0, (byte) 0, (byte) 0, 0.15f, 0.72f, 156f, false));
        items.add(key("mc_esc", "菜单", 0x1B, 0.06f, 0.14f, 46f, false));
        items.add(key("mc_shift", "潜行", 0xA0, 0.07f, 0.44f, 54f, true));
        items.add(key("mc_ctrl", "疾跑", 0xA2, 0.17f, 0.44f, 50f, false));

        items.add(mouse("mc_lmb", "挖掘", MouseButtonPacket.BUTTON_LEFT, 0.86f, 0.66f, 74f));
        items.add(mouse("mc_rmb", "放置", MouseButtonPacket.BUTTON_RIGHT, 0.74f, 0.74f, 64f));
        items.add(key("mc_space", "跳跃", 0x20, 0.88f, 0.86f, 64f, false));
        items.add(key("mc_e", "背包 E", 0x45, 0.76f, 0.48f, 54f, false));
        items.add(key("mc_q", "丢弃 Q", 0x51, 0.65f, 0.48f, 50f, false));
        items.add(key("mc_f", "副手 F", 0x46, 0.88f, 0.46f, 50f, false));
        items.add(new VirtualKeyItem("mc_wheel_up", VirtualKeyItem.TYPE_MOUSE_SCROLL, "上一格", 0, (byte) 0, (byte) 1, 0.46f, 0.88f, 50f, false));
        items.add(new VirtualKeyItem("mc_wheel_down", VirtualKeyItem.TYPE_MOUSE_SCROLL, "下一格", 0, (byte) 0, (byte) -1, 0.56f, 0.88f, 50f, false));
        return items;
    }

    private static VirtualKeyItem cameraPad(String id, String label, float x, float y,
                                            float w, float h, float sensitivity, byte holdButton) {
        VirtualKeyItem item = new VirtualKeyItem(id, VirtualKeyItem.TYPE_CAMERA_PAD, label,
                0, (byte) 0, (byte) 0, x, y, 160f, false);
        item.setAreaPercent(w, h);
        item.setCameraSensitivity(sensitivity);
        item.cameraHoldButton = holdButton;
        return item;
    }

    private static List<VirtualKeyItem> compactGamingLayout() {
        List<VirtualKeyItem> items = defaultGamingLayout();
        for (VirtualKeyItem item : items) {
            item.setSizeDp(item.sizeDp * COMPACT_SCALE);
        }
        return items;
    }

    private static List<VirtualKeyItem> arrowWheelGamingLayout() {
        List<VirtualKeyItem> items = defaultGamingLayout();
        VirtualKeyItem wasd = items.get(0);
        items.set(0, new VirtualKeyItem("default_arrow", VirtualKeyItem.TYPE_ARROW_WHEEL, "方向",
                0, (byte) 0, (byte) 0, wasd.xPercent, wasd.yPercent, wasd.sizeDp, false));
        return items;
    }

    private static List<VirtualKeyItem> leftHandedGamingLayout() {
        List<VirtualKeyItem> items = defaultGamingLayout();
        for (VirtualKeyItem item : items) {
            item.setPositionPercent(1f - item.xPercent, item.yPercent);
        }
        return items;
    }

    private static VirtualKeyItem key(String id, String label, int vk, float x, float y, float sizeDp, boolean toggle) {
        return new VirtualKeyItem(id, VirtualKeyItem.TYPE_KEY, label, vk, (byte) 0, (byte) 0, x, y, sizeDp, toggle);
    }

    private static VirtualKeyItem mouse(String id, String label, byte button, float x, float y, float sizeDp) {
        VirtualKeyItem item = new VirtualKeyItem(id, VirtualKeyItem.TYPE_MOUSE_BUTTON, label, 0, button, (byte) 0, x, y, sizeDp, false);
        if (!"左键".equals(label) && !"右键".equals(label) && !"中键".equals(label)) {
            item.customLabel = true;
        }
        return item;
    }

    public static VirtualKeySlot[] defaultCustomWheelSlots() {
        VirtualKeySlot[] slots = VirtualKeyItem.emptyWheelSlots();
        byte ctrl = (byte) 0x02;
        byte meta = (byte) 0x08;
        // Clockwise from the top: group copy/paste/cut and undo/redo together so the
        // most frequently used editing shortcuts stay adjacent.
        slots[VirtualKeyDirection.DIRECTION_UP] = new VirtualKeySlot(0x43, ctrl, "C+C");
        slots[VirtualKeyDirection.DIRECTION_UP_RIGHT] = new VirtualKeySlot(0x56, ctrl, "C+V");
        slots[VirtualKeyDirection.DIRECTION_RIGHT] = new VirtualKeySlot(0x58, ctrl, "C+X");
        slots[VirtualKeyDirection.DIRECTION_DOWN_RIGHT] = new VirtualKeySlot(0x5A, ctrl, "C+Z");
        slots[VirtualKeyDirection.DIRECTION_DOWN] = new VirtualKeySlot(0x59, ctrl, "C+Y");
        slots[VirtualKeyDirection.DIRECTION_DOWN_LEFT] = new VirtualKeySlot(0x53, ctrl, "C+S");
        slots[VirtualKeyDirection.DIRECTION_LEFT] = new VirtualKeySlot(0x41, ctrl, "C+A");
        slots[VirtualKeyDirection.DIRECTION_UP_LEFT] = new VirtualKeySlot(0x56, meta, "W+V");
        return slots;
    }

    public static PresetEntry customWheelPresetEntry() {
        return new PresetEntry("自定义按键轮盘", VirtualKeyItem.TYPE_CUSTOM_WHEEL, "轮盘", 0,
                (byte) 0, (byte) 0, 92f, false, defaultCustomWheelSlots());
    }

    public static PresetEntry cameraPadPresetEntry() {
        return new PresetEntry("3D 视角滑动区（右半屏）", VirtualKeyItem.TYPE_CAMERA_PAD, "视角区", 0,
                (byte) 0, (byte) 0, 160f, false);
    }

    public static String serialize(List<VirtualKeyItem> items) {
        JSONArray array = new JSONArray();
        if (items != null) {
            for (VirtualKeyItem item : items) {
                if (item == null) continue;
                try {
                    array.put(item.toJson());
                } catch (JSONException ignored) {
                }
            }
        }
        return array.toString();
    }

    public static List<VirtualKeyItem> deserialize(String raw) {
        if (raw == null || raw.trim().isEmpty()) {
            return defaultGamingLayout();
        }
        try {
            JSONArray array = new JSONArray(raw);
            if (array.length() == 0) {
                return new ArrayList<>();
            }
            List<VirtualKeyItem> result = new ArrayList<>();
            for (int i = 0; i < array.length(); i++) {
                VirtualKeyItem item = VirtualKeyItem.fromJson(array.optJSONObject(i));
                if (item != null) {
                    result.add(item);
                }
            }
            return result.isEmpty() ? defaultGamingLayout() : result;
        } catch (JSONException e) {
            return defaultGamingLayout();
        }
    }

    /**
     * Strict parser for saved presets/imports. Unlike {@link #deserialize(String)}
     * it never silently replaces invalid input with the default layout.
     * Explicit empty JSON arrays {@code []} are valid and represent an empty layout.
     */
    public static List<VirtualKeyItem> parseLayoutSnapshot(String raw) throws JSONException {
        if (raw == null || raw.trim().isEmpty()) {
            throw new JSONException("虚拟按键预设内容为空");
        }
        JSONArray array;
        try {
            array = new JSONArray(raw);
        } catch (JSONException e) {
            throw new JSONException("虚拟按键预设内容无效");
        }
        if (array.length() > 200) {
            throw new JSONException("虚拟按键预设项目过多");
        }
        Set<String> ids = new HashSet<>();
        List<VirtualKeyItem> result = new ArrayList<>();
        for (int i = 0; i < array.length(); i++) {
            JSONObject object = array.optJSONObject(i);
            if (object == null) throw new JSONException("虚拟按键预设内容无效");
            VirtualKeyItem item = VirtualKeyItem.fromJson(object);
            if (item == null) throw new JSONException("虚拟按键预设内容无效");
            if (!ids.add(item.id)) throw new JSONException("虚拟按键预设包含重复项目");
            result.add(item);
        }
        return result;
    }

    public static String normalizeLayoutSnapshot(String raw) throws JSONException {
        return serialize(parseLayoutSnapshot(raw));
    }

    public static List<PresetCategory> catalogCategories() {
        List<PresetCategory> categories = new ArrayList<>();

        List<PresetEntry> wheels = new ArrayList<>();
        wheels.add(new PresetEntry("WASD 轮盘 (8向移动)", VirtualKeyItem.TYPE_WASD_WHEEL, "WASD", 0, (byte) 0, (byte) 0, 156f, false));
        wheels.add(new PresetEntry("方向键轮盘 (↑↓←→)", VirtualKeyItem.TYPE_ARROW_WHEEL, "方向", 0, (byte) 0, (byte) 0, 156f, false));
        wheels.add(cameraPadPresetEntry());
        categories.add(new PresetCategory("方向轮盘与视角", wheels));

        List<PresetEntry> mouse = new ArrayList<>();
        mouse.add(new PresetEntry("鼠标左键", VirtualKeyItem.TYPE_MOUSE_BUTTON, "左键", 0, MouseButtonPacket.BUTTON_LEFT, (byte) 0, 68f, false));
        mouse.add(new PresetEntry("鼠标左键（可拖动）", VirtualKeyItem.TYPE_MOUSE_DRAG, "左键", 0, MouseButtonPacket.BUTTON_LEFT, (byte) 0, 84f, false));
        mouse.add(new PresetEntry("鼠标右键", VirtualKeyItem.TYPE_MOUSE_BUTTON, "右键", 0, MouseButtonPacket.BUTTON_RIGHT, (byte) 0, 60f, false));
        mouse.add(new PresetEntry("鼠标中键", VirtualKeyItem.TYPE_MOUSE_BUTTON, "中键", 0, MouseButtonPacket.BUTTON_MIDDLE, (byte) 0, 54f, false));
        mouse.add(new PresetEntry("滚轮向上", VirtualKeyItem.TYPE_MOUSE_SCROLL, "滚轮↑", 0, (byte) 0, (byte) 1, 52f, false));
        mouse.add(new PresetEntry("滚轮向下", VirtualKeyItem.TYPE_MOUSE_SCROLL, "滚轮↓", 0, (byte) 0, (byte) -1, 52f, false));
        mouse.add(new PresetEntry("手势滚轮", VirtualKeyItem.TYPE_SCROLL_PAD, "", 0, (byte) 0, (byte) 0, 68f, false));
        categories.add(new PresetCategory("鼠标按键", mouse));

        List<PresetEntry> common = new ArrayList<>();
        common.add(keyPreset("Space (空格)", "Space", 0x20, 64f, false));
        common.add(keyPreset("Tab", "Tab", 0x09, 52f, false));
        common.add(keyPreset("Esc", "Esc", 0x1B, 50f, false));
        common.add(keyPreset("Enter (回车)", "Enter", 0x0D, 56f, false));
        common.add(keyPreset("Backspace (退格)", "Back", 0x08, 54f, false));
        common.add(keyPreset("Menu (菜单键)", "Menu", 0x5D, 52f, false));
        common.add(keyPreset("↑ (上)", "↑", 0x26, 52f, false));
        common.add(keyPreset("↓ (下)", "↓", 0x28, 52f, false));
        common.add(keyPreset("← (左)", "←", 0x25, 52f, false));
        common.add(keyPreset("→ (右)", "→", 0x27, 52f, false));
        categories.add(new PresetCategory("常用功能键", common));

        List<PresetEntry> letters = new ArrayList<>();
        for (char c = 'A'; c <= 'Z'; c++) {
            String s = String.valueOf(c);
            letters.add(keyPreset(s, s, c, 52f, false));
        }
        categories.add(new PresetCategory("字母 A - Z", letters));

        List<PresetEntry> numbers = new ArrayList<>();
        for (int n = 0; n <= 9; n++) {
            String s = String.valueOf(n);
            numbers.add(keyPreset(s, s, 0x30 + n, 52f, false));
        }
        categories.add(new PresetCategory("数字 0 - 9", numbers));

        List<PresetEntry> modifiers = new ArrayList<>();
        modifiers.add(keyPreset("左 Shift", "左Shift", 0xA0, 54f, false));
        modifiers.add(keyPreset("左 Shift (切换锁定)", "Shift", 0xA0, 54f, true));
        modifiers.add(keyPreset("右 Shift", "右Shift", 0xA1, 54f, false));
        modifiers.add(keyPreset("左 Ctrl", "左Ctrl", 0xA2, 54f, false));
        modifiers.add(keyPreset("右 Ctrl", "右Ctrl", 0xA3, 54f, false));
        modifiers.add(keyPreset("左 Alt", "左Alt", 0xA4, 52f, false));
        modifiers.add(keyPreset("右 Alt", "右Alt", 0xA5, 52f, false));
        modifiers.add(keyPreset("左 Win", "左Win", 0x5B, 52f, false));
        modifiers.add(keyPreset("右 Win", "右Win", 0x5C, 52f, false));
        categories.add(new PresetCategory("修饰键（左右）", modifiers));

        List<PresetEntry> editing = new ArrayList<>();
        editing.add(keyPreset("Insert", "Ins", 0x2D, 52f, false));
        editing.add(keyPreset("Delete", "Del", 0x2E, 52f, false));
        editing.add(keyPreset("Home", "Home", 0x24, 52f, false));
        editing.add(keyPreset("End", "End", 0x23, 52f, false));
        editing.add(keyPreset("Page Up (上页)", "PgUp", 0x21, 52f, false));
        editing.add(keyPreset("Page Down (下页)", "PgDn", 0x22, 52f, false));
        categories.add(new PresetCategory("编辑键", editing));

        List<PresetEntry> fnKeys = new ArrayList<>();
        for (int i = 1; i <= 12; i++) {
            String s = "F" + i;
            fnKeys.add(keyPreset(s, s, 0x70 + (i - 1), 52f, false));
        }
        fnKeys.add(keyPreset("Print Screen (截屏)", "PrtSc", 0x2C, 52f, false));
        fnKeys.add(keyPreset("Scroll Lock (滚动锁定)", "ScrLk", 0x91, 52f, false));
        fnKeys.add(keyPreset("Pause (暂停)", "Pause", 0x13, 52f, false));
        fnKeys.add(keyPreset("Caps Lock (大写锁定)", "Caps", 0x14, 54f, false));
        fnKeys.add(keyPreset("Num Lock (数字锁定)", "NumLk", 0x90, 52f, false));
        categories.add(new PresetCategory("功能键", fnKeys));

        return categories;
    }

    private static PresetEntry keyPreset(String title, String label, int vk, float sizeDp, boolean toggle) {
        return new PresetEntry(title, VirtualKeyItem.TYPE_KEY, label, vk, (byte) 0, (byte) 0, sizeDp, toggle);
    }
}
