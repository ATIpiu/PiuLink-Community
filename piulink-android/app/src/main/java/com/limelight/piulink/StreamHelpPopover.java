package com.limelight.piulink;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.GradientDrawable;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.utils.FluidMotion;
import com.limelight.utils.TouchDialog;

/**
 * Interactive "?" circular help badges and Mist-Teal glass explanation popover dialogs
 * for technical options inside the in-stream control drawer.
 */
public final class StreamHelpPopover {
    private StreamHelpPopover() { }

    public static final class HelpTopic {
        public final String title;
        public final String body;
        public final String tip;

        public HelpTopic(String title, String body, String tip) {
            this.title = title;
            this.body = body;
            this.tip = tip;
        }
    }

    public static final HelpTopic DISPLAY_MODE = new HelpTopic(
            "显示模式（互斥三态）",
            "• 物理屏：直接采集主机实体显示器。\n"
                    + "• 超级屏：自动熄灭主机实体屏，以客户端最佳分辨率创建独立虚拟桌面，适合远程办公与隐私保护。\n"
                    + "• 附加屏：保留主机实体屏的同时新增一块扩展虚拟屏，互不干扰。",
            "推荐：外出远控选「超级屏」，省电且不暴露电脑画面。"
    );

    public static final HelpTopic CODEC = new HelpTopic(
            "解码方式（编码器选择）",
            "• 自动：优先协商双方硬件支持的最优格式。\n"
                    + "• AV1：同等码率下画质最清晰、最省流量（需较新显卡与设备硬解）。\n"
                    + "• HEVC (H.265)：兼容性好、支持 10bit HDR。\n"
                    + "• H.264：延迟极低、老设备兼容性最佳。",
            "提示：修改解码方式后将在下次重新连接串流时生效。"
    );

    public static final HelpTopic SOLO_DISPLAY = new HelpTopic(
            "仅用此屏并集中窗口",
            "多显示器主机开启后，会自动把散落在其他副屏的窗口收纳到当前串流屏幕，断开串流后自动还原原有布局。",
            "适合平时双屏/三屏办公、用手机或平板单屏远控的场景。"
    );

    public static final HelpTopic PRIVACY_SCREEN = new HelpTopic(
            "隐私屏（熄灭主机屏）",
            "串流期间关闭被控电脑的物理显示器输出，防止旁边有人看到你的操作；断开串流时自动恢复亮屏。",
            "提示：物理屏和超级屏模式下均可独立开启。"
    );

    public static final HelpTopic OVERLAY_UI = new HelpTopic(
            "界面浮层显示控制",
            "• 自动变暗：几秒无操作后悬浮球与快捷栏自动半透明，不遮挡视野。\n"
                    + "• 左悬浮球 / 右快捷栏：点暗即可彻底隐藏，随时可用系统返回手势重新打开本菜单。",
            "正向开关：亮起代表显示/开启，比「隐藏 XXX」更直觉。"
    );

    public static final HelpTopic TOUCH_MODE = new HelpTopic(
            "触控板模式 vs 直接点击",
            "• 直接点击：手指点哪里就点哪里，长按等于右键，最接近平板原生体验。\n"
                    + "• 触控板模式：全屏变身为笔记本触摸板，单指滑光标、轻点左键、双指轻点右键，适合精准点小按钮。",
            "随时可在顶部快捷栏「直触 / 触控」一键来回切。"
    );

    public static final HelpTopic LOCAL_CURSOR = new HelpTopic(
            "低延迟本地光标",
            "在本地端直接渲染鼠标指针，消除网络往返带来的指针拖尾感，让办公移动鼠标像本地电脑一样跟手。",
            "玩 FPS 等锁定视角的 3D 游戏时建议关闭。"
    );

    public static final HelpTopic GAME_LOOK = new HelpTopic(
            "3D 游戏视角（相对锁鼠）",
            "将滑动手势或鼠标移动转换为 3D 游戏的相对视角旋转，避免指针撞到屏幕边缘转不动。",
            "电脑端按 Ctrl+Alt+Shift+Z 可随时释放鼠标。"
    );

    public static final HelpTopic GAMEPAD = new HelpTopic(
            "虚拟手柄覆盖层",
            "在画面上叠加透明虚拟按键，支持自由拖拽位置和一键重置。",
            "接上实体蓝牙手柄时可关闭此开关保持画面纯净。"
    );

    public static final HelpTopic AUTO_KEYBOARD = new HelpTopic(
            "键盘与快捷栏开关",
            "• 自动键盘：轻点远端输入框或锁屏密码框时自动弹出系统输入法。\n"
                    + "• 底部栏：在画面底部显示常用修饰键与快捷按钮。\n"
                    + "• PC 键盘：使用内置全功能电脑键盘替代系统输入法。",
            "亮起代表已开启，外接实体键盘时会自动暂停弹键盘。"
    );

    public static final HelpTopic MIC = new HelpTopic(
            "麦克风回传",
            "将本机麦克风声音实时传到远端电脑的虚拟麦克风，方便远程开会、语音聊天或游戏开麦。",
            "断开串流或最小化窗口时会自动停止采集。"
    );

    public static final HelpTopic HUD = new HelpTopic(
            "性能浮层 (HUD) 三档说明",
            "• 关闭：画面零遮挡。\n"
                    + "• 简洁：仅左上角 1 行显示 FPS、延迟与码率。\n"
                    + "• 详细 · REC：展示主机编码、客户端解码、渲染耗时与抖动，并自动每秒写入本地诊断日志（上限 4 MiB 滚动覆盖）。",
            "排查卡顿时切到「详细 · REC」跑 10 秒，再去上传日志最有效。"
    );

    public static final HelpTopic BITRATE = new HelpTopic(
            "动态码率与实时上限",
            "自动码率会根据实时网络抖动与丢包动态调节码率；也可以手动指定固定上限追求极致清晰度或省流量。",
            "局域网 2K/4K 建议 35–80 Mbps 或自动；公网 4G/5G 建议自动或 15 Mbps。"
    );

    public static final HelpTopic NET_WARN = new HelpTopic(
            "连接质量提醒",
            "当检测到高丢包或高延迟波动时，在画面边缘给出轻量提示，帮助你判断是网络波动还是主机负载问题。",
            "如果觉得打扰可以关闭，不影响后台自动抗抖动。"
    );

    public static final HelpTopic HOLD_QUALITY = new HelpTopic(
            "丢包优先保画质",
            "弱网出现短时偶发丢包时，优先保持文字锐度不骤降码率，避免看代码或文档时画面突然发糊。",
            "远程办公强烈推荐开启。"
    );

    public static final HelpTopic PIP = new HelpTopic(
            "自动画中画 (PiP)",
            "切回桌面或回复消息时，串流画面自动缩成悬浮小窗继续保持连接，切回来秒恢复。",
            "配合后台保活时长一起使用体验最佳。"
    );

    public static final HelpTopic BG_KEEP = new HelpTopic(
            "后台保活时长",
            "切到后台后保持串流连接不断开的最长时间，超时后自动安全释放连接以节省电量与流量。",
            "默认 15 分钟，经常切应用回消息可按需调节。"
    );

    public static final HelpTopic LOCK_DISCONNECT = new HelpTopic(
            "断开后锁定主机",
            "当你主动结束本次串流时，自动锁定远端电脑屏幕（相当于 Win+L），保护你的桌面隐私。",
            "离开办公室或公共场所远程用完电脑时非常安心。"
    );

    public static TextView createBadge(Context context, HelpTopic topic) {
        float density = context.getResources().getDisplayMetrics().density;
        int size = Math.round(19 * density);

        TextView badge = new TextView(context);
        badge.setText("?");
        badge.setGravity(Gravity.CENTER);
        badge.setIncludeFontPadding(false);
        badge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        badge.setTypeface(Typeface.DEFAULT_BOLD);
        badge.setTextColor(Color.parseColor("#9AB3B7"));
        badge.setContentDescription(topic != null ? topic.title : "说明");
        badge.setMinWidth(size);
        badge.setMinHeight(size);

        GradientDrawable bg = new GradientDrawable();
        bg.setShape(GradientDrawable.OVAL);
        bg.setColor(0x15FFFFFF);
        bg.setStroke(Math.max(1, Math.round(density)), 0x26FFFFFF);
        badge.setBackground(bg);

        badge.setClickable(true);
        badge.setFocusable(true);
        badge.setFocusableInTouchMode(false);
        FluidMotion.installPressSpring(badge, 0.90f);
        badge.setOnClickListener(v -> show(context, topic));
        return badge;
    }

    public static void show(Context context, HelpTopic topic) {
        if (context == null || topic == null) return;
        float density = context.getResources().getDisplayMetrics().density;

        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        int pad = Math.round(18 * density);
        root.setPadding(pad, pad, pad, Math.round(16 * density));

        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setColor(Color.parseColor("#F513252B"));
        cardBg.setCornerRadius(18f * density);
        cardBg.setStroke(Math.max(1, Math.round(density)), 0x668EC5D0);
        root.setBackground(cardBg);

        // Title row
        LinearLayout titleRow = new LinearLayout(context);
        titleRow.setOrientation(LinearLayout.HORIZONTAL);
        titleRow.setGravity(Gravity.CENTER_VERTICAL);

        TextView icon = new TextView(context);
        icon.setText("?");
        icon.setGravity(Gravity.CENTER);
        icon.setIncludeFontPadding(false);
        icon.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        icon.setTypeface(Typeface.DEFAULT_BOLD);
        icon.setTextColor(Color.parseColor("#9AD8CA"));
        GradientDrawable iconBg = new GradientDrawable();
        iconBg.setShape(GradientDrawable.OVAL);
        iconBg.setColor(0x338EC5D0);
        icon.setBackground(iconBg);
        LinearLayout.LayoutParams iconLp = new LinearLayout.LayoutParams(
                Math.round(22 * density), Math.round(22 * density));
        iconLp.setMarginEnd(Math.round(8 * density));
        titleRow.addView(icon, iconLp);

        TextView titleView = new TextView(context);
        titleView.setText(topic.title);
        titleView.setTextColor(Color.parseColor("#EDF5F3"));
        titleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14.5f);
        titleView.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        titleRow.addView(titleView, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

        root.addView(titleRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        // Body text
        TextView bodyView = new TextView(context);
        bodyView.setText(topic.body);
        bodyView.setTextColor(Color.parseColor("#C4D8DC"));
        bodyView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f);
        bodyView.setLineSpacing(Math.round(4 * density), 1f);
        LinearLayout.LayoutParams bodyLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        bodyLp.topMargin = Math.round(12 * density);
        root.addView(bodyView, bodyLp);

        // Tip box
        if (topic.tip != null && !topic.tip.isEmpty()) {
            TextView tipView = new TextView(context);
            tipView.setText(topic.tip);
            tipView.setTextColor(Color.parseColor("#9AD8CA"));
            tipView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
            tipView.setLineSpacing(Math.round(3 * density), 1f);
            tipView.setPadding(Math.round(12 * density), Math.round(9 * density),
                    Math.round(12 * density), Math.round(9 * density));
            GradientDrawable tipBg = new GradientDrawable();
            tipBg.setColor(0x0DFFFFFF);
            tipBg.setCornerRadius(11f * density);
            tipView.setBackground(tipBg);
            LinearLayout.LayoutParams tipLp = new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            tipLp.topMargin = Math.round(12 * density);
            root.addView(tipView, tipLp);
        }

        // Glacier Pill OK button
        TextView okButton = new TextView(context);
        okButton.setText("知道了");
        okButton.setGravity(Gravity.CENTER);
        okButton.setTextColor(Color.parseColor("#0D2024"));
        okButton.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        okButton.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        okButton.setMinHeight(Math.round(38 * density));
        GradientDrawable okBg = new GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                new int[]{Color.parseColor("#9AD8CA"), Color.parseColor("#8EC5D0")});
        okBg.setCornerRadius(11f * density);
        okButton.setBackground(okBg);
        okButton.setClickable(true);
        okButton.setFocusable(true);
        FluidMotion.installPressSpring(okButton, 0.96f);
        LinearLayout.LayoutParams okLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, Math.round(38 * density));
        okLp.topMargin = Math.round(14 * density);
        root.addView(okButton, okLp);

        AlertDialog dialog = new AlertDialog.Builder(context)
                .setView(root)
                .setCancelable(true)
                .create();
        okButton.setOnClickListener(v -> dialog.dismiss());
        dialog.show();
        if (dialog.getWindow() != null) {
            dialog.getWindow().setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        }
        if (context instanceof Activity) {
            TouchDialog.positionOnStreamLeft(dialog, (Activity) context);
        }
    }
}
