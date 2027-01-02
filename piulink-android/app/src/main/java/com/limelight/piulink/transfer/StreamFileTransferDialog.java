package com.limelight.piulink.transfer;

import android.app.Activity;
import android.app.AlertDialog;
import android.graphics.Typeface;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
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

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

/**
 * In-stream bidirectional file transfer dialog:
 * - Upload local Android files directly to the currently connected PC
 * - Browse PC folders (Desktop, Downloads, Documents, Drives) and download files to Download/PiuLink
 */
public final class StreamFileTransferDialog {


    private StreamFileTransferDialog() {}

    public static void show(
            Activity activity,
            String host,
            ComputerDetails computer,
            Runnable onPickUploadFile
    ) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) return;
        Handler main = new Handler(Looper.getMainLooper());
        AtomicBoolean closed = new AtomicBoolean(false);
        AtomicReference<Future<?>> activeTask = new AtomicReference<>();
        AtomicReference<android.os.CancellationSignal> activeSignal = new AtomicReference<>();
        ExecutorService io = Executors.newSingleThreadExecutor();
        int dp8 = dp(activity, 8);
        int dp12 = dp(activity, 12);

        LinearLayout root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp12, dp8, dp12, dp8);

        LinearLayout topActions = new LinearLayout(activity);
        topActions.setOrientation(LinearLayout.HORIZONTAL);
        topActions.setGravity(Gravity.CENTER_VERTICAL);

        Button uploadBtn = new Button(activity);
        uploadBtn.setText(R.string.stream_transfer_send_btn);
        uploadBtn.setAllCaps(false);
        LinearLayout.LayoutParams upLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        upLp.setMarginEnd(dp8);
        topActions.addView(uploadBtn, upLp);

        Button rootsBtn = new Button(activity);
        rootsBtn.setText(R.string.stream_transfer_roots_btn);
        rootsBtn.setAllCaps(false);
        topActions.addView(rootsBtn, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        root.addView(topActions);

        TextView pathView = new TextView(activity);
        pathView.setText(R.string.stream_transfer_loading_dirs);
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

        int screenHeightPx = activity.getResources().getDisplayMetrics().heightPixels;
        int adaptiveListHeight = Math.min(dp(activity, 280), Math.max(dp(activity, 120), Math.round(screenHeightPx * 0.42f)));
        ListView listView = new ListView(activity);
        LinearLayout.LayoutParams listLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, adaptiveListHeight);
        root.addView(listView, listLp);

        final List<String> displayItems = new ArrayList<>();
        final List<Object> rowPayloads = new ArrayList<>();
        final ArrayAdapter<String> adapter = new ArrayAdapter<>(activity, android.R.layout.simple_list_item_1, displayItems);
        listView.setAdapter(adapter);

        final String[] currentParent = {null};
        Runnable cancelActive = () -> {
            android.os.CancellationSignal signal = activeSignal.getAndSet(null);
            if (signal != null) signal.cancel();
            Future<?> prev = activeTask.getAndSet(null);
            if (prev != null) prev.cancel(true);
        };
        java.util.function.Consumer<java.util.function.Consumer<android.os.CancellationSignal>> submitIo = task -> {
            cancelActive.run();
            if (closed.get()) return;
            android.os.CancellationSignal signal = new android.os.CancellationSignal();
            activeSignal.set(signal);
            activeTask.set(io.submit(() -> task.accept(signal)));
        };
        java.util.function.BiConsumer<android.os.CancellationSignal, Runnable> postUi =
                (signal, task) -> main.post(() -> {
                    if (!signal.isCanceled() && !closed.get() && !activity.isFinishing() && !activity.isDestroyed()) {
                        task.run();
                    }
                });

        final Runnable loadRoots = () -> {
            pathView.setText(R.string.stream_transfer_roots_hint);
            statusView.setVisibility(View.VISIBLE);
            statusView.setText(R.string.stream_transfer_connecting);
            submitIo.accept(signal -> {
                try {
                    List<RemoteFileBrowserClient.RootItem> roots = RemoteFileBrowserClient.listRoots(activity, host, computer);
                    postUi.accept(signal, () -> {
                        displayItems.clear();
                        rowPayloads.clear();
                        currentParent[0] = null;
                        for (RemoteFileBrowserClient.RootItem r : roots) {
                            displayItems.add("📁 " + r.label + "   (" + r.path + ")");
                            rowPayloads.add(r);
                        }
                        adapter.notifyDataSetChanged();
                        statusView.setVisibility(roots.isEmpty() ? View.VISIBLE : View.GONE);
                        if (roots.isEmpty()) statusView.setText(R.string.stream_transfer_no_roots);
                    });
                } catch (Exception e) {
                    postUi.accept(signal, () -> {
                        statusView.setVisibility(View.VISIBLE);
                        statusView.setText(activity.getString(R.string.stream_transfer_load_roots_failed, e.getMessage()));
                    });
                }
            });
        };

        final java.util.function.Consumer<String>[] loadDirHolder = new java.util.function.Consumer[1];
        loadDirHolder[0] = dirPath -> {
            pathView.setText(dirPath);
            statusView.setVisibility(View.VISIBLE);
            statusView.setText(R.string.stream_transfer_loading_dir);
            submitIo.accept(signal -> {
                try {
                    RemoteFileBrowserClient.DirectoryListing listing =
                            RemoteFileBrowserClient.listDirectory(activity, host, computer, dirPath);
                    postUi.accept(signal, () -> {
                        displayItems.clear();
                        rowPayloads.clear();
                        currentParent[0] = listing.parent;
                        pathView.setText(listing.path);
                        displayItems.add(activity.getString(listing.parent != null
                                ? R.string.stream_transfer_back_parent
                                : R.string.stream_transfer_back_roots));
                        rowPayloads.add(listing.parent != null ? listing.parent : "__ROOTS__");
                        for (RemoteFileBrowserClient.FileEntry entry : listing.entries) {
                            String icon = entry.isDir ? "📁 " : "📄 ";
                            String meta = entry.isDir ? "" : "  (" + formatSize(entry.size) + ")";
                            displayItems.add(icon + entry.name + meta);
                            rowPayloads.add(entry);
                        }
                        adapter.notifyDataSetChanged();
                        statusView.setVisibility(listing.entries.isEmpty() ? View.VISIBLE : View.GONE);
                        if (listing.entries.isEmpty()) statusView.setText(R.string.stream_transfer_empty_dir);
                    });
                } catch (Exception e) {
                    postUi.accept(signal, () -> {
                        statusView.setVisibility(View.VISIBLE);
                        statusView.setText(activity.getString(R.string.stream_transfer_open_dir_failed, e.getMessage()));
                    });
                }
            });
        };

        AlertDialog dialog = new AlertDialog.Builder(activity)
                .setTitle(R.string.stream_transfer_title)
                .setView(root)
                .setNegativeButton(R.string.transfer_close, null)
                .create();
        dialog.setOnDismissListener(d -> {
            closed.set(true);
            cancelActive.run();
            io.shutdownNow();
        });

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
                    statusView.setText(activity.getString(R.string.stream_transfer_downloading, fe.name));
                    final long[] lastProgressPostMs = {0L};
                    submitIo.accept(signal -> {
                        try {
                            String saved = RemoteFileBrowserClient.downloadToDownloads(
                                    activity, host, computer, fe.path, fe.name,
                                    (done, total) -> {
                                        if (closed.get()) return;
                                        long now = SystemClock.elapsedRealtime();
                                        if (done < total && now - lastProgressPostMs[0] < 100L) {
                                            return;
                                        }
                                        lastProgressPostMs[0] = now;
                                        postUi.accept(signal, () -> {
                                            if (total > 0) {
                                                int pct = (int) Math.min(100, (done * 100L) / total);
                                                statusView.setText(activity.getString(
                                                        R.string.stream_transfer_downloading_pct, fe.name, pct));
                                            } else {
                                                statusView.setText(activity.getString(
                                                        R.string.stream_transfer_downloading_size, fe.name, formatSize(done)));
                                            }
                                        });
                                    }, signal);
                            postUi.accept(signal, () -> {
                                statusView.setText(activity.getString(R.string.stream_transfer_saved, saved));
                                Toast.makeText(activity,
                                        activity.getString(R.string.stream_transfer_downloaded_toast, saved),
                                        Toast.LENGTH_LONG).show();
                            });
                        } catch (Exception e) {
                            postUi.accept(signal, () -> {
                                statusView.setText(activity.getString(R.string.stream_transfer_download_failed, e.getMessage()));
                                Toast.makeText(activity,
                                        activity.getString(R.string.stream_transfer_download_failed_toast, e.getMessage()),
                                        Toast.LENGTH_LONG).show();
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
