package com.limelight.piulink.transfer;

import android.app.Activity;
import android.app.AlertDialog;
import android.graphics.Typeface;
import android.os.Handler;
import android.os.Looper;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.ArrayAdapter;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.nvstream.http.ComputerDetails;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * In-stream bidirectional file transfer dialog:
 * - Upload local Android files directly to the currently connected PC
 * - Browse PC folders (Desktop, Downloads, Documents, Drives) and download files to Download/PiuLink
 */
public final class StreamFileTransferDialog {
    private static final ExecutorService IO_EXEC = Executors.newSingleThreadExecutor();

    private StreamFileTransferDialog() {}

    public static void show(
            Activity activity,
            String host,
            ComputerDetails computer,
            Runnable onPickUploadFile
    ) {
        Handler main = new Handler(Looper.getMainLooper());
        int dp8 = dp(activity, 8);
        int dp12 = dp(activity, 12);

        LinearLayout root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp12, dp8, dp12, dp8);

        LinearLayout topActions = new LinearLayout(activity);
        topActions.setOrientation(LinearLayout.HORIZONTAL);
        topActions.setGravity(Gravity.CENTER_VERTICAL);

        Button uploadBtn = new Button(activity);
        uploadBtn.setText("📤 发送文件到电脑");
        uploadBtn.setAllCaps(false);
        LinearLayout.LayoutParams upLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        upLp.setMarginEnd(dp8);
        topActions.addView(uploadBtn, upLp);

        Button rootsBtn = new Button(activity);
        rootsBtn.setText("📁 电脑快捷目录");
        rootsBtn.setAllCaps(false);
        topActions.addView(rootsBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        root.addView(topActions);

        TextView pathView = new TextView(activity);
        pathView.setText("正在加载电脑目录...");
        pathView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        pathView.setTypeface(Typeface.DEFAULT_BOLD);
        pathView.setSingleLine(true);
        pathView.setEllipsize(TextUtils.TruncateAt.START);
        pathView.setPadding(0, dp8, 0, dp8);
        root.addView(pathView);

        TextView statusView = new TextView(activity);
        statusView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        statusView.setVisibility(View.GONE);
        statusView.setPadding(0, 0, 0, dp8);
        root.addView(statusView);

        ListView listView = new ListView(activity);
        LinearLayout.LayoutParams listLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, dp(activity, 280));
        root.addView(listView, listLp);

        final List<String> displayItems = new ArrayList<>();
        final List<Object> rowPayloads = new ArrayList<>();
        final ArrayAdapter<String> adapter = new ArrayAdapter<>(activity, android.R.layout.simple_list_item_1, displayItems);
        listView.setAdapter(adapter);

        final String[] currentParent = {null};

        final Runnable loadRoots = () -> {
            pathView.setText("电脑快捷目录（点击进入，点文件即可下载到手机）");
            statusView.setVisibility(View.VISIBLE);
            statusView.setText("正在连接电脑目录服务...");
            IO_EXEC.execute(() -> {
                try {
                    List<RemoteFileBrowserClient.RootItem> roots = RemoteFileBrowserClient.listRoots(activity, host, computer);
                    main.post(() -> {
                        displayItems.clear();
                        rowPayloads.clear();
                        currentParent[0] = null;
                        for (RemoteFileBrowserClient.RootItem r : roots) {
                            displayItems.add("📁 " + r.label + "   (" + r.path + ")");
                            rowPayloads.add(r);
                        }
                        adapter.notifyDataSetChanged();
                        statusView.setVisibility(roots.isEmpty() ? View.VISIBLE : View.GONE);
                        if (roots.isEmpty()) statusView.setText("未发现可访问的电脑目录");
                    });
                } catch (Exception e) {
                    main.post(() -> {
                        statusView.setVisibility(View.VISIBLE);
                        statusView.setText("无法读取电脑目录：" + e.getMessage());
                    });
                }
            });
        };

        final java.util.function.Consumer<String>[] loadDirHolder = new java.util.function.Consumer[1];
        loadDirHolder[0] = dirPath -> {
            pathView.setText(dirPath);
            statusView.setVisibility(View.VISIBLE);
            statusView.setText("正在加载目录...");
            IO_EXEC.execute(() -> {
                try {
                    RemoteFileBrowserClient.DirectoryListing listing =
                            RemoteFileBrowserClient.listDirectory(activity, host, computer, dirPath);
                    main.post(() -> {
                        displayItems.clear();
                        rowPayloads.clear();
                        currentParent[0] = listing.parent;
                        pathView.setText(listing.path);
                        displayItems.add(listing.parent != null ? "⬆ 返回上级目录" : "⬆ 返回快捷目录");
                        rowPayloads.add(listing.parent != null ? listing.parent : "__ROOTS__");
                        for (RemoteFileBrowserClient.FileEntry entry : listing.entries) {
                            String icon = entry.isDir ? "📁 " : "📄 ";
                            String meta = entry.isDir ? "" : "  (" + formatSize(entry.size) + ")";
                            displayItems.add(icon + entry.name + meta);
                            rowPayloads.add(entry);
                        }
                        adapter.notifyDataSetChanged();
                        statusView.setVisibility(listing.entries.isEmpty() ? View.VISIBLE : View.GONE);
                        if (listing.entries.isEmpty()) statusView.setText("此文件夹为空");
                    });
                } catch (Exception e) {
                    main.post(() -> {
                        statusView.setVisibility(View.VISIBLE);
                        statusView.setText("打开目录失败：" + e.getMessage());
                    });
                }
            });
        };

        AlertDialog dialog = new AlertDialog.Builder(activity)
                .setTitle("文件传输（当前电脑）")
                .setView(root)
                .setNegativeButton("关闭", null)
                .create();

        uploadBtn.setOnClickListener(v -> {
            dialog.dismiss();
            if (onPickUploadFile != null) onPickUploadFile.run();
        });
        rootsBtn.setOnClickListener(v -> loadRoots.run());

        listView.setOnItemClickListener((parent, view, position, id) -> {
            if (position < 0 || position >= rowPayloads.size()) return;
            Object item = rowPayloads.get(position);
            if ("__ROOTS__".equals(item)) {
                loadRoots.run();
            } else if (item instanceof String) {
                loadDirHolder[0].accept((String) item);
            } else if (item instanceof RemoteFileBrowserClient.RootItem) {
                loadDirHolder[0].accept(((RemoteFileBrowserClient.RootItem) item).path);
            } else if (item instanceof RemoteFileBrowserClient.FileEntry) {
                RemoteFileBrowserClient.FileEntry fe = (RemoteFileBrowserClient.FileEntry) item;
                if (fe.isDir) {
                    loadDirHolder[0].accept(fe.path);
                } else {
                    statusView.setVisibility(View.VISIBLE);
                    statusView.setText("正在下载：" + fe.name + " ...");
                    IO_EXEC.execute(() -> {
                        try {
                            String saved = RemoteFileBrowserClient.downloadToDownloads(
                                    activity, host, computer, fe.path, fe.name,
                                    (done, total) -> main.post(() -> {
                                        if (total > 0) {
                                            int pct = (int) Math.min(100, (done * 100L) / total);
                                            statusView.setText("正在下载 " + fe.name + " (" + pct + "%)");
                                        } else {
                                            statusView.setText("正在下载 " + fe.name + " (" + formatSize(done) + ")");
                                        }
                                    }));
                            main.post(() -> {
                                statusView.setText("已保存到 " + saved);
                                Toast.makeText(activity, "已下载：" + saved, Toast.LENGTH_LONG).show();
                            });
                        } catch (Exception e) {
                            main.post(() -> {
                                statusView.setText("下载失败：" + e.getMessage());
                                Toast.makeText(activity, "下载失败：" + e.getMessage(), Toast.LENGTH_LONG).show();
                            });
                        }
                    });
                }
            }
        });

        dialog.show();
        loadRoots.run();
    }

    private static String formatSize(long bytes) {
        if (bytes < 1024) return bytes + " B";
        if (bytes < 1024 * 1024) return String.format(Locale.US, "%.1f KB", bytes / 1024.0);
        if (bytes < 1024L * 1024 * 1024) return String.format(Locale.US, "%.1f MB", bytes / (1024.0 * 1024.0));
        return String.format(Locale.US, "%.2f GB", bytes / (1024.0 * 1024.0 * 1024.0));
    }

    private static int dp(Activity act, int v) {
        return Math.round(act.getResources().getDisplayMetrics().density * v);
    }
}
