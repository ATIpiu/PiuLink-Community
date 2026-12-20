package com.limelight.piulink;

import android.app.AlertDialog;
import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/**
 * In-stream interactive gesture cheat-sheet comparing Trackpad mode and Direct-Touch mode.
 */
public final class StreamGesturesGuideDialog {
    private StreamGesturesGuideDialog() {}

    public static void show(Context context, boolean currentlyTrackpad) {
        int dp8 = dp(context, 8);
        int dp12 = dp(context, 12);
        int dp16 = dp(context, 16);

        ScrollView scroll = new ScrollView(context);
        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp16, dp12, dp16, dp12);
        scroll.addView(root);

        TextView badge = new TextView(context);
        badge.setText(currentlyTrackpad ? "当前模式：触控板模式（相对鼠标）" : "当前模式：直接点击模式（绝对坐标）");
        badge.setTextColor(0xFF4ADE80);
        badge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        badge.setTypeface(Typeface.DEFAULT_BOLD);
        badge.setPadding(0, 0, 0, dp12);
        root.addView(badge);

        addSection(context, root, "触控板模式（推荐日常精细操作）", new String[][]{
                {"单指滑动", "相对移动鼠标指针（不遮挡目标）"},
                {"单指轻点", "鼠标左键点击"},
                {"单指轻点两次并按住", "左键拖拽 / 框选"},
                {"双指轻点", "鼠标右键点击"},
                {"双指上下 / 左右滑动", "鼠标滚轮垂直 / 水平滚动"},
                {"双指捏合", "放大 / 缩小远程画面"},
                {"画面放大后三指拖动", "平移缩放后的画布视角"}
        });

        addSection(context, root, "直接点击模式（指哪点哪）", new String[][]{
                {"单指轻点", "直接点击触碰位置（鼠标左键）"},
                {"单指长按", "在按住位置触发鼠标右键（含右下角托盘图标）"},
                {"单指按住拖动", "左键拖拽文件或窗口"},
                {"双指上下 / 左右滑动", "未放大时滚动滚轮；放大后平移画布"},
                {"双指捏合", "放大 / 缩小远程画面（弹出键盘时也可缩放）"}
        });

        addSection(context, root, "悬浮球、快捷栏与键盘技巧", new String[][]{
                {"左右悬浮按钮", "上下拖动调整位置；闲置自动半透明；可在菜单中隐藏"},
                {"底部快捷栏", "点左侧 ⌄ 一键收起/展开，上下拖动 ↕ 调位置，点 + 添加自定义快捷键"},
                {"组合键输入", "开启「PC 虚拟键盘」或底部修饰键芯片，点亮 Ctrl/Alt/Shift/Win 再点目标键"}
        });

        new AlertDialog.Builder(context)
                .setTitle("触控手势说明")
                .setView(scroll)
                .setPositiveButton("知道了", null)
                .show();
    }

    private static void addSection(Context ctx, LinearLayout parent, String title, String[][] rows) {
        LinearLayout card = new LinearLayout(ctx);
        card.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0x14FFFFFF);
        bg.setCornerRadius(dp(ctx, 10));
        card.setBackground(bg);
        int pad = dp(ctx, 12);
        card.setPadding(pad, pad, pad, dp(ctx, 8));

        LinearLayout.LayoutParams cardLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        cardLp.bottomMargin = dp(ctx, 10);

        TextView header = new TextView(ctx);
        header.setText(title);
        header.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        header.setTypeface(Typeface.DEFAULT_BOLD);
        header.setPadding(0, 0, 0, dp(ctx, 6));
        card.addView(header);

        for (String[] row : rows) {
            LinearLayout line = new LinearLayout(ctx);
            line.setOrientation(LinearLayout.HORIZONTAL);
            line.setGravity(Gravity.TOP);
            line.setPadding(0, dp(ctx, 3), 0, dp(ctx, 3));

            TextView left = new TextView(ctx);
            left.setText(row[0]);
            left.setTypeface(Typeface.DEFAULT_BOLD);
            left.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
            LinearLayout.LayoutParams leftLp = new LinearLayout.LayoutParams(dp(ctx, 118), LinearLayout.LayoutParams.WRAP_CONTENT);
            leftLp.setMarginEnd(dp(ctx, 8));
            line.addView(left, leftLp);

            TextView right = new TextView(ctx);
            right.setText(row[1]);
            right.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
            right.setAlpha(0.85f);
            line.addView(right, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));

            card.addView(line);
        }

        parent.addView(card, cardLp);
    }

    private static int dp(Context ctx, int value) {
        return Math.round(ctx.getResources().getDisplayMetrics().density * value);
    }
}
