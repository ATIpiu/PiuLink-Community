package com.limelight.piulink;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.view.KeyEvent;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.input.KeyboardPacket;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.UUID;

/** Configuration model and vector icon registry for the customizable right-side stream dock. */
public final class StreamRightDockConfig {
    public static final String PREF_KEY = "stream.rightDock.items";
    public static final String TYPE_FUNCTION = "function";
    public static final String TYPE_SHORTCUT = "shortcut";
    public static final int MAX_ITEMS = 12;

    // Built-in function action IDs
    public static final String FN_KEYBOARD = "keyboard";
    public static final String FN_SHOW_DESKTOP = "show_desktop";
    public static final String FN_SCREENSHOT = "screenshot";
    public static final String FN_PRINT_SCREEN = "print_screen";
    public static final String FN_TASK_VIEW = "task_view";
    public static final String FN_WINDOW_NEXT = "window_next";
    public static final String FN_WINDOW_PREV = "window_previous";
    public static final String FN_CLOSE_WINDOW = "close_window";
    public static final String FN_TASK_MANAGER = "task_manager";
    public static final String FN_STATS = "stats";
    public static final String FN_MIC = "mic";
    public static final String FN_MOUSE_MODE = "mouse_mode";
    public static final String FN_GAME_LOOK = "game_look";
    public static final String FN_ZOOM_LOCK = "zoom_lock";
    public static final String FN_VIRTUAL_WASD = "virtual_wasd";
    public static final String FN_EDIT_CONTROLS = "edit_controls";
    public static final String FN_MENU = "menu";
    public static final String FN_PIP = "pip";
    public static final String FN_SHORTCUT_RAIL = "shortcut_rail";
    public static final String FN_DISCONNECT = "disconnect";

    public static final class FunctionSpec {
        public final String id;
        public final String defaultIcon;
        public final String labelZh;
        public final String labelEn;
        public final String subtitleZh;
        public final String subtitleEn;

        FunctionSpec(String id, String defaultIcon, String labelZh, String labelEn, String subtitleZh, String subtitleEn) {
            this.id = id;
            this.defaultIcon = defaultIcon;
            this.labelZh = labelZh;
            this.labelEn = labelEn;
            this.subtitleZh = subtitleZh;
            this.subtitleEn = subtitleEn;
        }

        public String label(Context ctx) { return isChinese(ctx) ? labelZh : labelEn; }
        public String subtitle(Context ctx) { return isChinese(ctx) ? subtitleZh : subtitleEn; }
    }

    public static final class ShortcutPreset {
        public final String labelZh;
        public final String labelEn;
        public final String icon;
        public final int keyCode;
        public final byte modifiers;

        ShortcutPreset(String labelZh, String labelEn, String icon, int keyCode, byte modifiers) {
            this.labelZh = labelZh;
            this.labelEn = labelEn;
            this.icon = icon;
            this.keyCode = keyCode;
            this.modifiers = modifiers;
        }

        public String label(Context ctx) { return isChinese(ctx) ? labelZh : labelEn; }
    }

    public static final class Item {
        public String id;
        public String type;
        public String action;
        public int keyCode;
        public byte modifiers;
        public String icon;
        public String label;

        public Item(String id, String type, String action, int keyCode, byte modifiers, String icon, String label) {
            this.id = id != null && !id.isEmpty() ? id : UUID.randomUUID().toString();
            this.type = TYPE_SHORTCUT.equals(type) ? TYPE_SHORTCUT : TYPE_FUNCTION;
            this.action = action == null ? "" : action;
            this.keyCode = keyCode;
            this.modifiers = (byte) (modifiers & 0x0F);
            this.icon = icon != null && !icon.isEmpty() ? icon : defaultIconFor(this.type, this.action);
            this.label = label == null ? "" : label.trim();
        }

        public static Item function(String action) {
            FunctionSpec spec = findFunction(action);
            return new Item(action, TYPE_FUNCTION, action, 0, (byte) 0,
                    spec != null ? spec.defaultIcon : "bolt", "");
        }

        public static Item shortcut(int keyCode, byte modifiers, String icon, String label) {
            return new Item(null, TYPE_SHORTCUT, "", keyCode, modifiers, icon, label);
        }

        public Item copy() {
            return new Item(id, type, action, keyCode, modifiers, icon, label);
        }

        public boolean isShortcut() {
            return TYPE_SHORTCUT.equals(type);
        }

        public String displayLabel(Context ctx) {
            if (!label.isEmpty()) return label;
            if (isShortcut()) {
                return KeyboardCustomization.label(new ShortcutChord(keyCode, modifiers));
            }
            FunctionSpec spec = findFunction(action);
            return spec != null ? spec.label(ctx) : action;
        }

        public String subtitle(Context ctx) {
            if (isShortcut()) {
                return (isChinese(ctx) ? "快捷键 · " : "Shortcut · ")
                        + KeyboardCustomization.label(new ShortcutChord(keyCode, modifiers));
            }
            FunctionSpec spec = findFunction(action);
            String base = isChinese(ctx) ? "功能键" : "Action";
            return spec != null ? base + " · " + spec.subtitle(ctx) : base;
        }

        JSONObject toJson() {
            JSONObject obj = new JSONObject();
            try {
                obj.put("id", id);
                obj.put("type", type);
                obj.put("action", action);
                obj.put("keyCode", keyCode);
                obj.put("modifiers", modifiers & 0x0F);
                obj.put("icon", icon);
                obj.put("label", label);
            } catch (Exception e) {
                LimeLog.warning("StreamRightDockConfig.toJson failed: " + e.getMessage());
            }
            return obj;
        }

        static Item fromJson(JSONObject obj) {
            if (obj == null) return null;
            String type = obj.optString("type", TYPE_FUNCTION);
            String action = obj.optString("action", "");
            int keyCode = obj.optInt("keyCode", 0);
            byte modifiers = (byte) (obj.optInt("modifiers", 0) & 0x0F);
            if (TYPE_FUNCTION.equals(type)) {
                if (findFunction(action) == null) return null;
            } else if (TYPE_SHORTCUT.equals(type)) {
                if (!KeyboardCustomization.KEYS.contains(keyCode) || KeyboardCustomization.modifier(keyCode) != 0) {
                    return null;
                }
            } else {
                return null;
            }
            return new Item(
                    obj.optString("id", ""),
                    type,
                    action,
                    keyCode,
                    modifiers,
                    obj.optString("icon", ""),
                    obj.optString("label", "")
            );
        }
    }

    public static final List<FunctionSpec> FUNCTIONS = Collections.unmodifiableList(Arrays.asList(
            new FunctionSpec(FN_KEYBOARD, "keyboard", "屏幕键盘", "On-screen keyboard", "打开或收起键盘", "Toggle keyboard"),
            new FunctionSpec(FN_SHOW_DESKTOP, "desktop", "显示桌面", "Show desktop", "Win+D", "Win+D"),
            new FunctionSpec(FN_SCREENSHOT, "screenshot", "区域截屏", "Screenshot", "Win+Shift+S", "Win+Shift+S"),
            new FunctionSpec(FN_PRINT_SCREEN, "camera", "全屏截图", "Print Screen", "PrtSc", "PrtSc"),
            new FunctionSpec(FN_TASK_VIEW, "grid", "任务视图", "Task view", "Win+Tab", "Win+Tab"),
            new FunctionSpec(FN_WINDOW_NEXT, "switch", "切换窗口", "Switch window", "Alt+Tab", "Alt+Tab"),
            new FunctionSpec(FN_WINDOW_PREV, "back", "上一窗口", "Previous window", "Alt+Shift+Tab", "Alt+Shift+Tab"),
            new FunctionSpec(FN_CLOSE_WINDOW, "close", "关闭窗口", "Close window", "Alt+F4", "Alt+F4"),
            new FunctionSpec(FN_TASK_MANAGER, "task", "任务管理器", "Task Manager", "Ctrl+Shift+Esc", "Ctrl+Shift+Esc"),
            new FunctionSpec(FN_STATS, "stats", "性能统计", "Performance stats", "开关帧率与延迟面板", "Toggle stats overlay"),
            new FunctionSpec(FN_MIC, "mic", "远端麦克风", "Remote microphone", "开启或停止麦克风", "Toggle microphone"),
            new FunctionSpec(FN_MOUSE_MODE, "mouse", "触控模式", "Touch mode", "切换触控板/直触", "Toggle trackpad/direct"),
            new FunctionSpec(FN_GAME_LOOK, "camera_look", "游戏视角", "Game camera", "滑动旋转3D视角", "Drag to turn 3D camera"),
            new FunctionSpec(FN_ZOOM_LOCK, "lock", "缩放锁定", "Zoom lock", "开启后禁止双指缩放画面", "Block pinch-to-zoom"),
            new FunctionSpec(FN_VIRTUAL_WASD, "gamepad", "虚拟按键", "Virtual WASD", "开关WASD轮盘与按键", "Toggle WASD overlay"),
            new FunctionSpec(FN_EDIT_CONTROLS, "edit_layout", "布局编辑", "Edit controls", "拖动缩放虚拟按键", "Drag & resize controls"),
            new FunctionSpec(FN_MENU, "menu", "串流菜单", "Stream menu", "打开左侧菜单", "Open stream menu"),
            new FunctionSpec(FN_PIP, "pip", "画中画", "Picture in picture", "缩小为悬浮小窗", "Enter PiP window"),
            new FunctionSpec(FN_SHORTCUT_RAIL, "bolt", "快捷栏", "Shortcut rail", "展开或收起快捷栏", "Toggle shortcut rail"),
            new FunctionSpec(FN_DISCONNECT, "disconnect", "断开串流", "Disconnect", "返回设备列表", "Return to hosts")
    ));

    public static final List<String> ICONS = Collections.unmodifiableList(Arrays.asList(
            "keyboard", "desktop", "screenshot", "camera", "grid",
            "switch", "back", "close", "task", "stats",
            "mic", "mouse", "camera_look", "gamepad", "edit_layout", "menu", "pip", "bolt",
            "copy", "paste", "undo", "save", "search",
            "lock", "terminal", "star", "settings", "disconnect"
    ));

    public static final List<ShortcutPreset> SHORTCUT_PRESETS = Collections.unmodifiableList(Arrays.asList(
            new ShortcutPreset("复制", "Copy", "copy", KeyEvent.KEYCODE_C, KeyboardPacket.MODIFIER_CTRL),
            new ShortcutPreset("粘贴", "Paste", "paste", KeyEvent.KEYCODE_V, KeyboardPacket.MODIFIER_CTRL),
            new ShortcutPreset("撤销", "Undo", "undo", KeyEvent.KEYCODE_Z, KeyboardPacket.MODIFIER_CTRL),
            new ShortcutPreset("保存", "Save", "save", KeyEvent.KEYCODE_S, KeyboardPacket.MODIFIER_CTRL),
            new ShortcutPreset("全选", "Select all", "grid", KeyEvent.KEYCODE_A, KeyboardPacket.MODIFIER_CTRL),
            new ShortcutPreset("查找", "Find", "search", KeyEvent.KEYCODE_F, KeyboardPacket.MODIFIER_CTRL),
            new ShortcutPreset("关闭标签", "Close tab", "close", KeyEvent.KEYCODE_W, KeyboardPacket.MODIFIER_CTRL),
            new ShortcutPreset("新建标签", "New tab", "star", KeyEvent.KEYCODE_T, KeyboardPacket.MODIFIER_CTRL),
            new ShortcutPreset("资源管理器", "Explorer", "desktop", KeyEvent.KEYCODE_E, KeyboardPacket.MODIFIER_META),
            new ShortcutPreset("锁屏", "Lock PC", "lock", KeyEvent.KEYCODE_L, KeyboardPacket.MODIFIER_META),
            new ShortcutPreset("刷新", "Refresh", "switch", KeyEvent.KEYCODE_F5, (byte) 0),
            new ShortcutPreset("全屏", "Fullscreen", "pip", KeyEvent.KEYCODE_F11, (byte) 0),
            new ShortcutPreset("大小写锁定", "Caps Lock", "lock", KeyEvent.KEYCODE_CAPS_LOCK, (byte) 0),
            new ShortcutPreset("Esc", "Esc", "back", KeyEvent.KEYCODE_ESCAPE, (byte) 0)
    ));

    private StreamRightDockConfig() {}

    public static boolean isChinese(Context ctx) {
        if (ctx == null) return false;
        android.content.res.Configuration cfg = ctx.getResources().getConfiguration();
        String lang = Build.VERSION.SDK_INT >= Build.VERSION_CODES.N && !cfg.getLocales().isEmpty()
                ? cfg.getLocales().get(0).getLanguage()
                : cfg.locale.getLanguage();
        return "zh".equalsIgnoreCase(lang);
    }

    public static FunctionSpec findFunction(String action) {
        if (action == null) return null;
        for (FunctionSpec spec : FUNCTIONS) {
            if (spec.id.equals(action)) return spec;
        }
        return null;
    }

    public static String defaultIconFor(String type, String action) {
        if (TYPE_FUNCTION.equals(type)) {
            FunctionSpec spec = findFunction(action);
            if (spec != null) return spec.defaultIcon;
        }
        return "bolt";
    }

    public static List<Item> defaults() {
        List<Item> list = new ArrayList<>();
        list.add(Item.function(FN_KEYBOARD));
        return list;
    }

    private static volatile boolean lastLoadCorrupted;

    public static boolean consumeLoadCorrupted() {
        boolean v = lastLoadCorrupted;
        lastLoadCorrupted = false;
        return v;
    }

    public static List<Item> load(SharedPreferences prefs) {
        if (prefs == null) return defaults();
        String raw = prefs.getString(PREF_KEY, null);
        if (raw == null || raw.trim().isEmpty()) return defaults();
        try {
            JSONArray array = new JSONArray(raw);
            List<Item> out = new ArrayList<>();
            for (int i = 0; i < array.length() && out.size() < MAX_ITEMS; i++) {
                Item item = Item.fromJson(array.optJSONObject(i));
                if (item != null) out.add(item);
            }
            return out.isEmpty() ? defaults() : out;
        } catch (Exception e) {
            LimeLog.warning("StreamRightDockConfig.load corrupt JSON, backing up to .corrupt: " + e.getMessage());
            prefs.edit().putString(PREF_KEY + ".corrupt", raw).apply();
            lastLoadCorrupted = true;
            return defaults();
        }
    }

    public static void save(SharedPreferences prefs, List<Item> items) {
        if (prefs == null) return;
        JSONArray array = new JSONArray();
        if (items != null) {
            for (int i = 0; i < items.size() && i < MAX_ITEMS; i++) {
                Item item = items.get(i);
                if (item != null) array.put(item.toJson());
            }
        }
        if (array.length() == 0) {
            prefs.edit().remove(PREF_KEY).apply();
        } else {
            prefs.edit().putString(PREF_KEY, array.toString()).apply();
        }
    }

    public static String summary(Context ctx, SharedPreferences prefs) {
        List<Item> items = load(prefs);
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < items.size() && i < 3; i++) {
            if (i > 0) sb.append(" · ");
            sb.append(items.get(i).displayLabel(ctx));
        }
        if (items.size() > 3) sb.append(isChinese(ctx) ? " 等" : "...");
        return isChinese(ctx)
                ? items.size() + " 个按钮：" + sb
                : items.size() + " button" + (items.size() == 1 ? "" : "s") + ": " + sb;
    }

    public static String iconLabel(String icon) {
        switch (icon) {
            case "keyboard": return "⌨";
            case "desktop": return "⊞";
            case "screenshot": return "✂";
            case "camera": return "▣";
            case "grid": return "▤";
            case "switch": return "⇄";
            case "back": return "↩";
            case "close": return "✕";
            case "task": return "☰";
            case "stats": return "∿";
            case "mic": return "◉";
            case "mouse": return "▲";
            case "camera_look": return "◎";
            case "gamepad": return "✛";
            case "edit_layout": return "⊞";
            case "menu": return "≡";
            case "pip": return "◰";
            case "bolt": return "⚡";
            case "copy": return "⧉";
            case "paste": return "⎗";
            case "undo": return "↶";
            case "save": return "↓";
            case "search": return "⌕";
            case "lock": return "⛨";
            case "terminal": return ">_";
            case "star": return "★";
            case "settings": return "⚙";
            case "disconnect": return "⏻";
            default: return "⚡";
        }
    }

    /** Resolves an icon key into a crisp monochrome Drawable matching PiuLink's Lunar theme. */
    public static Drawable createIconDrawable(Context ctx, String icon, int tintColor) {
        int resId = drawableResFor(icon);
        if (resId != 0) {
            Drawable d = ctx.getDrawable(resId);
            if (d != null) {
                Drawable copy = d.mutate();
                copy.setTint(tintColor);
                return copy;
            }
        }
        return new GlyphVectorDrawable(icon, tintColor);
    }

    private static int drawableResFor(String icon) {
        if (icon == null) return 0;
        switch (icon) {
            case "keyboard": return R.drawable.ic_stream_keyboard;
            case "stats": return R.drawable.ic_stream_stats;
            case "mic": return R.drawable.ic_stream_mic;
            case "mouse": return R.drawable.ic_stream_cursor;
            case "pip": return R.drawable.ic_stream_pip;
            case "disconnect": return R.drawable.ic_stream_disconnect;
            case "search": return R.drawable.ic_search;
            case "lock": return R.drawable.ic_lock;
            case "terminal": return R.drawable.ic_terminal;
            case "star": return R.drawable.ic_star_filled;
            case "settings": return R.drawable.ic_settings;
            case "bolt": return R.drawable.ic_shortcut_keys;
            default: return 0;
        }
    }

    /** Clean monochrome Canvas-drawn vector icons for keys without a dedicated XML drawable. */
    private static final class GlyphVectorDrawable extends Drawable {
        private final String icon;
        private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF rect = new RectF();
        private final Path path = new Path();

        GlyphVectorDrawable(String icon, int color) {
            this.icon = icon == null ? "bolt" : icon;
            stroke.setColor(color);
            stroke.setStyle(Paint.Style.STROKE);
            stroke.setStrokeCap(Paint.Cap.ROUND);
            stroke.setStrokeJoin(Paint.Join.ROUND);
            fill.setColor(color);
            fill.setStyle(Paint.Style.FILL);
        }

        @Override public void draw(Canvas c) {
            Rect b = getBounds();
            float size = Math.min(b.width(), b.height());
            if (size <= 0) return;
            c.save();
            c.translate(b.centerX() - size / 2f, b.centerY() - size / 2f);
            float u = size / 24f;
            stroke.setStrokeWidth(Math.max(1.5f, 1.9f * u));

            switch (icon) {
                case "desktop":
                    rect.set(3 * u, 4.5f * u, 21 * u, 16.5f * u);
                    c.drawRoundRect(rect, 2f * u, 2f * u, stroke);
                    c.drawLine(8 * u, 20 * u, 16 * u, 20 * u, stroke);
                    c.drawLine(12 * u, 16.5f * u, 12 * u, 20 * u, stroke);
                    c.drawLine(18 * u, 7 * u, 18 * u, 14 * u, stroke);
                    break;
                case "screenshot":
                    rect.set(4 * u, 4 * u, 20 * u, 20 * u);
                    c.drawLine(4 * u, 9 * u, 4 * u, 4 * u, stroke);
                    c.drawLine(4 * u, 4 * u, 9 * u, 4 * u, stroke);
                    c.drawLine(15 * u, 4 * u, 20 * u, 4 * u, stroke);
                    c.drawLine(20 * u, 4 * u, 20 * u, 9 * u, stroke);
                    c.drawLine(20 * u, 15 * u, 20 * u, 20 * u, stroke);
                    c.drawLine(20 * u, 20 * u, 15 * u, 20 * u, stroke);
                    c.drawLine(9 * u, 20 * u, 4 * u, 20 * u, stroke);
                    c.drawLine(4 * u, 20 * u, 4 * u, 15 * u, stroke);
                    c.drawCircle(12 * u, 12 * u, 2.2f * u, fill);
                    break;
                case "camera":
                    rect.set(3.5f * u, 6.5f * u, 20.5f * u, 18.5f * u);
                    c.drawRoundRect(rect, 2.2f * u, 2.2f * u, stroke);
                    path.reset();
                    path.moveTo(8 * u, 6.5f * u);
                    path.lineTo(9.8f * u, 4.2f * u);
                    path.lineTo(14.2f * u, 4.2f * u);
                    path.lineTo(16 * u, 6.5f * u);
                    c.drawPath(path, stroke);
                    c.drawCircle(12 * u, 12.5f * u, 3f * u, stroke);
                    break;
                case "grid":
                    rect.set(4 * u, 4 * u, 10.5f * u, 10.5f * u);
                    c.drawRoundRect(rect, 1.4f * u, 1.4f * u, stroke);
                    rect.set(13.5f * u, 4 * u, 20 * u, 10.5f * u);
                    c.drawRoundRect(rect, 1.4f * u, 1.4f * u, stroke);
                    rect.set(4 * u, 13.5f * u, 10.5f * u, 20 * u);
                    c.drawRoundRect(rect, 1.4f * u, 1.4f * u, stroke);
                    rect.set(13.5f * u, 13.5f * u, 20 * u, 20 * u);
                    c.drawRoundRect(rect, 1.4f * u, 1.4f * u, stroke);
                    break;
                case "switch":
                    c.drawLine(5 * u, 9 * u, 19 * u, 9 * u, stroke);
                    c.drawLine(15.5f * u, 5.5f * u, 19 * u, 9 * u, stroke);
                    c.drawLine(19 * u, 15 * u, 5 * u, 15 * u, stroke);
                    c.drawLine(8.5f * u, 18.5f * u, 5 * u, 15 * u, stroke);
                    break;
                case "back":
                case "undo":
                    path.reset();
                    path.moveTo(9 * u, 6 * u);
                    path.lineTo(4.5f * u, 10.5f * u);
                    path.lineTo(9 * u, 15 * u);
                    c.drawPath(path, stroke);
                    path.reset();
                    path.moveTo(5 * u, 10.5f * u);
                    path.lineTo(14.5f * u, 10.5f * u);
                    rect.set(10.5f * u, 10.5f * u, 19.5f * u, 18.5f * u);
                    path.arcTo(rect, -90, 180, false);
                    path.lineTo(10 * u, 18.5f * u);
                    c.drawPath(path, stroke);
                    break;
                case "close":
                    c.drawLine(6 * u, 6 * u, 18 * u, 18 * u, stroke);
                    c.drawLine(18 * u, 6 * u, 6 * u, 18 * u, stroke);
                    break;
                case "task":
                case "menu":
                    c.drawLine(4.5f * u, 7 * u, 19.5f * u, 7 * u, stroke);
                    c.drawLine(4.5f * u, 12 * u, 19.5f * u, 12 * u, stroke);
                    c.drawLine(4.5f * u, 17 * u, 19.5f * u, 17 * u, stroke);
                    break;
                case "copy":
                    rect.set(8.5f * u, 8.5f * u, 19.5f * u, 19.5f * u);
                    c.drawRoundRect(rect, 2 * u, 2 * u, stroke);
                    path.reset();
                    path.moveTo(15.5f * u, 8.5f * u);
                    path.lineTo(15.5f * u, 5.5f * u);
                    path.lineTo(4.5f * u, 5.5f * u);
                    path.lineTo(4.5f * u, 15.5f * u);
                    path.lineTo(8.5f * u, 15.5f * u);
                    c.drawPath(path, stroke);
                    break;
                case "paste":
                    rect.set(5 * u, 6.5f * u, 19 * u, 20 * u);
                    c.drawRoundRect(rect, 2 * u, 2 * u, stroke);
                    rect.set(9 * u, 3.8f * u, 15 * u, 8 * u);
                    c.drawRoundRect(rect, 1.2f * u, 1.2f * u, stroke);
                    c.drawLine(8.5f * u, 12.5f * u, 15.5f * u, 12.5f * u, stroke);
                    c.drawLine(8.5f * u, 16 * u, 13.5f * u, 16 * u, stroke);
                    break;
                case "camera_look":
                    c.drawCircle(12 * u, 12 * u, 6.5f * u, stroke);
                    c.drawCircle(12 * u, 12 * u, 2f * u, fill);
                    c.drawLine(12 * u, 3 * u, 12 * u, 6.5f * u, stroke);
                    c.drawLine(12 * u, 17.5f * u, 12 * u, 21 * u, stroke);
                    c.drawLine(3 * u, 12 * u, 6.5f * u, 12 * u, stroke);
                    c.drawLine(17.5f * u, 12 * u, 21 * u, 12 * u, stroke);
                    break;
                case "gamepad":
                    rect.set(3 * u, 6.5f * u, 21 * u, 17.5f * u);
                    c.drawRoundRect(rect, 4.5f * u, 4.5f * u, stroke);
                    c.drawLine(7.5f * u, 12 * u, 11.5f * u, 12 * u, stroke);
                    c.drawLine(9.5f * u, 10 * u, 9.5f * u, 14 * u, stroke);
                    c.drawCircle(15.5f * u, 10.7f * u, 1.0f * u, fill);
                    c.drawCircle(17.2f * u, 13.0f * u, 1.0f * u, fill);
                    break;
                case "edit_layout":
                    c.drawLine(4.5f * u, 7.5f * u, 19.5f * u, 7.5f * u, stroke);
                    c.drawLine(4.5f * u, 12 * u, 19.5f * u, 12 * u, stroke);
                    c.drawLine(4.5f * u, 16.5f * u, 19.5f * u, 16.5f * u, stroke);
                    c.drawCircle(9 * u, 7.5f * u, 1.8f * u, fill);
                    c.drawCircle(15.5f * u, 12 * u, 1.8f * u, fill);
                    c.drawCircle(10.5f * u, 16.5f * u, 1.8f * u, fill);
                    break;
                case "save":
                    rect.set(4.5f * u, 4.5f * u, 19.5f * u, 19.5f * u);
                    c.drawRoundRect(rect, 2 * u, 2 * u, stroke);
                    c.drawLine(12 * u, 7.5f * u, 12 * u, 15 * u, stroke);
                    c.drawLine(8.8f * u, 12.2f * u, 12 * u, 15.4f * u, stroke);
                    c.drawLine(15.2f * u, 12.2f * u, 12 * u, 15.4f * u, stroke);
                    break;
                default:
                    path.reset();
                    path.moveTo(13.5f * u, 3.5f * u);
                    path.lineTo(6 * u, 13 * u);
                    path.lineTo(12 * u, 13 * u);
                    path.lineTo(10.5f * u, 20.5f * u);
                    path.lineTo(18 * u, 11 * u);
                    path.lineTo(12 * u, 11 * u);
                    path.close();
                    c.drawPath(path, stroke);
                    break;
            }
            c.restore();
        }

        @Override public void setAlpha(int alpha) {
            stroke.setAlpha(alpha);
            fill.setAlpha(alpha);
        }

        @Override public void setColorFilter(ColorFilter colorFilter) {
            stroke.setColorFilter(colorFilter);
            fill.setColorFilter(colorFilter);
        }

        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }
}
