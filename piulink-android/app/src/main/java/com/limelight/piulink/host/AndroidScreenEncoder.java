package com.limelight.piulink.host;

import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.MediaFormat;
import android.media.projection.MediaProjection;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.Process;
import android.util.Log;
import android.view.Surface;

import java.io.IOException;
import java.nio.ByteBuffer;

/**
 * Low-latency zero-copy screen encoder backed by {@link MediaProjection}, {@link VirtualDisplay},
 * and {@link MediaCodec} surface input (H.264 / HEVC Annex-B).
 */
public final class AndroidScreenEncoder {
    private static final String TAG = "AndroidScreenEncoder";
    private static final int DEFAULT_I_FRAME_INTERVAL_SEC = 1;
    private static final long REPEAT_PREVIOUS_FRAME_AFTER_US = 100_000L;
    private static final long DEQUEUE_TIMEOUT_US = 10_000L;
    private static final long THREAD_JOIN_TIMEOUT_MS = 1_500L;

    public interface FrameCallback {
        void onEncodedFrame(byte[] data, int offset, int length, boolean isKeyFrame, long ptsUs);
    }

    private final Object lock = new Object();
    private final MediaProjection mediaProjection;
    private final int densityDpi;
    private final String mimeType;
    private final int fps;
    private final FrameCallback frameCallback;

    private int maxWidth;
    private int maxHeight;
    private int sourceWidth;
    private int sourceHeight;
    private int encodedWidth;
    private int encodedHeight;
    private int bitrateBps;

    private MediaCodec mediaCodec;
    private Surface inputSurface;
    private VirtualDisplay virtualDisplay;
    private MediaProjection.Callback projectionCallback;
    private Thread drainThread;
    private volatile boolean running = false;

    private volatile byte[] cachedCodecConfig = null;

    public AndroidScreenEncoder(
            MediaProjection mediaProjection,
            int width,
            int height,
            int densityDpi,
            int fps,
            int bitrateBps,
            String codec,
            FrameCallback frameCallback) {
        this(
                mediaProjection,
                width,
                height,
                densityDpi,
                width,
                height,
                fps,
                bitrateBps,
                resolveMimeType(codec),
                frameCallback);
    }

    private static String resolveMimeType(String codec) {
        if (codec != null) {
            String lower = codec.trim().toLowerCase(java.util.Locale.ROOT);
            if ("hevc".equals(lower) || "h265".equals(lower) || MediaFormat.MIMETYPE_VIDEO_HEVC.equals(lower)) {
                return MediaFormat.MIMETYPE_VIDEO_HEVC;
            }
        }
        return MediaFormat.MIMETYPE_VIDEO_AVC;
    }

    public AndroidScreenEncoder(
            MediaProjection mediaProjection,
            int sourceWidth,
            int sourceHeight,
            int densityDpi,
            int maxWidth,
            int maxHeight,
            int fps,
            int bitrateBps,
            String mimeType,
            FrameCallback frameCallback) {
        this.mediaProjection = mediaProjection;
        this.sourceWidth = Math.max(16, sourceWidth);
        this.sourceHeight = Math.max(16, sourceHeight);
        this.densityDpi = densityDpi > 0 ? densityDpi : 320;
        this.maxWidth = maxWidth > 0 ? maxWidth : this.sourceWidth;
        this.maxHeight = maxHeight > 0 ? maxHeight : this.sourceHeight;
        this.fps = Math.max(1, fps);
        this.bitrateBps = Math.max(500_000, bitrateBps);
        this.mimeType = (mimeType != null && !mimeType.isEmpty())
                ? mimeType
                : MediaFormat.MIMETYPE_VIDEO_AVC;
        this.frameCallback = frameCallback;

        int[] dims = computeAlignedSize(this.sourceWidth, this.sourceHeight, this.maxWidth, this.maxHeight);
        this.encodedWidth = dims[0];
        this.encodedHeight = dims[1];
    }

    public boolean start() {
        synchronized (lock) {
            if (running) {
                return true;
            }
            if (mediaProjection == null) {
                Log.e(TAG, "Cannot start encoder: MediaProjection is null");
                return false;
            }
            registerProjectionCallbackLocked();
            return startPipelineLocked();
        }
    }

    public void stop() {
        Thread threadToJoin;
        synchronized (lock) {
            running = false;
            threadToJoin = drainThread;
            drainThread = null;
        }
        joinThreadQuietly(threadToJoin);

        synchronized (lock) {
            releasePipelineLocked();
            unregisterProjectionCallbackLocked();
            cachedCodecConfig = null;
        }
    }

    public boolean isRunning() {
        return running;
    }

    public int getEncodedWidth() {
        return encodedWidth;
    }

    public int getEncodedHeight() {
        return encodedHeight;
    }

    public String getMimeType() {
        return mimeType;
    }

    public void requestKeyFrame() {
        synchronized (lock) {
            if (!running || mediaCodec == null) {
                return;
            }
            try {
                Bundle params = new Bundle();
                params.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0);
                mediaCodec.setParameters(params);
            } catch (Throwable t) {
                Log.w(TAG, "requestKeyFrame failed", t);
            }
        }
    }

    public void updateBitrate(int newBitrateBps) {
        int clamped = Math.max(500_000, newBitrateBps);
        synchronized (lock) {
            this.bitrateBps = clamped;
            if (!running || mediaCodec == null) {
                return;
            }
            try {
                Bundle params = new Bundle();
                params.putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, clamped);
                mediaCodec.setParameters(params);
            } catch (Throwable t) {
                Log.w(TAG, "updateBitrate failed", t);
            }
        }
    }

    /**
     * Reconfigures encoder dimensions when orientation or requested resolution changes.
     * Reuses the live {@link VirtualDisplay} via {@link VirtualDisplay#resize} and
     * {@link VirtualDisplay#setSurface} so Android 14+ never revokes the single-use
     * {@link MediaProjection} token.
     */
    public boolean reconfigureSize(int newSourceWidth, int newSourceHeight) {
        if (newSourceWidth <= 0 || newSourceHeight <= 0) {
            return false;
        }
        Thread oldThread;
        int nextW;
        int nextH;
        synchronized (lock) {
            this.sourceWidth = newSourceWidth;
            this.sourceHeight = newSourceHeight;

            int boundW = maxWidth;
            int boundH = maxHeight;
            boolean sourcePortrait = newSourceHeight > newSourceWidth;
            boolean boundPortrait = boundH > boundW;
            if (sourcePortrait != boundPortrait) {
                int tmp = boundW;
                boundW = boundH;
                boundH = tmp;
            }

            int[] dims = computeAlignedSize(newSourceWidth, newSourceHeight, boundW, boundH);
            int[] clamped = clampToCodecCapabilities(mimeType, dims[0], dims[1]);
            nextW = clamped[0];
            nextH = clamped[1];

            if (nextW == encodedWidth && nextH == encodedHeight && running) {
                requestKeyFrame();
                return true;
            }

            if (!running || virtualDisplay == null) {
                this.encodedWidth = nextW;
                this.encodedHeight = nextH;
                return true;
            }

            running = false;
            oldThread = drainThread;
            drainThread = null;
        }

        joinThreadQuietly(oldThread);

        synchronized (lock) {
            Surface oldSurface = inputSurface;
            MediaCodec oldCodec = mediaCodec;
            inputSurface = null;
            mediaCodec = null;
            cachedCodecConfig = null;

            MediaCodec newCodec = null;
            Surface newSurface = null;
            try {
                this.encodedWidth = nextW;
                this.encodedHeight = nextH;
                newCodec = createAndConfigureCodec(mimeType, nextW, nextH, fps, bitrateBps);
                newSurface = newCodec.createInputSurface();
                if (virtualDisplay != null) {
                    virtualDisplay.resize(nextW, nextH, densityDpi);
                    virtualDisplay.setSurface(newSurface);
                } else {
                    virtualDisplay = mediaProjection.createVirtualDisplay(
                            "PiuLinkHostScreen",
                            nextW,
                            nextH,
                            densityDpi,
                            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                            newSurface,
                            null,
                            null);
                }
                if (oldSurface != null) {
                    try { oldSurface.release(); } catch (Throwable ignored) {}
                }
                if (oldCodec != null) {
                    try { oldCodec.stop(); } catch (Throwable ignored) {}
                    try { oldCodec.release(); } catch (Throwable ignored) {}
                }

                newCodec.start();
                this.mediaCodec = newCodec;
                this.inputSurface = newSurface;
                this.running = true;

                final MediaCodec started = newCodec;
                Thread worker = new Thread(() -> drainLoop(started), "PiuLink-VideoEncoder");
                this.drainThread = worker;
                worker.start();

                Log.i(TAG, "Hot-reconfigured screen encoder: " + mimeType + " "
                        + nextW + "x" + nextH + "@" + fps + "fps");
                return true;
            } catch (Throwable t) {
                Log.e(TAG, "Failed to hot-reconfigure screen encoder", t);
                if (newSurface != null) {
                    try { newSurface.release(); } catch (Throwable ignored) {}
                }
                if (newCodec != null) {
                    try { newCodec.stop(); } catch (Throwable ignored) {}
                    try { newCodec.release(); } catch (Throwable ignored) {}
                }
                if (oldSurface != null) {
                    try { oldSurface.release(); } catch (Throwable ignored) {}
                }
                if (oldCodec != null) {
                    try { oldCodec.stop(); } catch (Throwable ignored) {}
                    try { oldCodec.release(); } catch (Throwable ignored) {}
                }
                releasePipelineLocked();
                return false;
            }
        }
    }

    private boolean startPipelineLocked() {
        MediaCodec codec = null;
        Surface surface = null;
        VirtualDisplay display = null;
        try {
            int[] clamped = clampToCodecCapabilities(mimeType, encodedWidth, encodedHeight);
            this.encodedWidth = clamped[0];
            this.encodedHeight = clamped[1];
            codec = createAndConfigureCodec(mimeType, encodedWidth, encodedHeight, fps, bitrateBps);
            surface = codec.createInputSurface();
            display = mediaProjection.createVirtualDisplay(
                    "PiuLinkHostScreen",
                    encodedWidth,
                    encodedHeight,
                    densityDpi,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                    surface,
                    null,
                    null);
            if (display == null) {
                surface.release();
                codec.release();
                Log.e(TAG, "createVirtualDisplay returned null");
                return false;
            }

            codec.start();
            this.mediaCodec = codec;
            this.inputSurface = surface;
            this.virtualDisplay = display;
            this.running = true;

            final MediaCodec startedCodec = codec;
            Thread worker = new Thread(() -> drainLoop(startedCodec), "PiuLink-VideoEncoder");
            this.drainThread = worker;
            worker.start();

            Log.i(TAG, "Started screen encoder: " + mimeType + " "
                    + encodedWidth + "x" + encodedHeight + "@" + fps + "fps "
                    + (bitrateBps / 1000) + "kbps");
            return true;
        } catch (Throwable t) {
            Log.e(TAG, "Failed to start screen encoder pipeline", t);
            if (display != null && this.virtualDisplay != display) {
                try { display.release(); } catch (Throwable ignored) {}
            }
            if (surface != null && this.inputSurface != surface) {
                try { surface.release(); } catch (Throwable ignored) {}
            }
            if (codec != null && this.mediaCodec != codec) {
                try { codec.stop(); } catch (Throwable ignored) {}
                try { codec.release(); } catch (Throwable ignored) {}
            }
            releasePipelineLocked();
            return false;
        }
    }

    private void releasePipelineLocked() {
        if (virtualDisplay != null) {
            try {
                virtualDisplay.release();
            } catch (Throwable t) {
                Log.w(TAG, "Error releasing VirtualDisplay", t);
            }
            virtualDisplay = null;
        }
        if (inputSurface != null) {
            try {
                inputSurface.release();
            } catch (Throwable t) {
                Log.w(TAG, "Error releasing input Surface", t);
            }
            inputSurface = null;
        }
        if (mediaCodec != null) {
            try {
                mediaCodec.stop();
            } catch (Throwable ignored) {
            }
            try {
                mediaCodec.release();
            } catch (Throwable t) {
                Log.w(TAG, "Error releasing MediaCodec", t);
            }
            mediaCodec = null;
        }
    }

    private void registerProjectionCallbackLocked() {
        if (projectionCallback != null) {
            return;
        }
        projectionCallback = new MediaProjection.Callback() {
            @Override
            public void onStop() {
                Log.i(TAG, "MediaProjection stopped by system");
                new Thread(AndroidScreenEncoder.this::stop, "PiuLink-VideoEncoder-Stop").start();
            }
        };
        try {
            mediaProjection.registerCallback(projectionCallback, new Handler(Looper.getMainLooper()));
        } catch (Throwable t) {
            Log.w(TAG, "registerCallback failed", t);
        }
    }

    private void unregisterProjectionCallbackLocked() {
        if (projectionCallback == null) {
            return;
        }
        try {
            mediaProjection.unregisterCallback(projectionCallback);
        } catch (Throwable ignored) {
        }
        projectionCallback = null;
    }

    private MediaCodec createAndConfigureCodec(
            String mime,
            int width,
            int height,
            int frameRate,
            int bitrate) throws IOException {
        int[] bitrateModes = new int[] {
                MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR,
                MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_VBR,
                -1
        };

        String preferredEncoderName = selectBestEncoderName(mime);
        Throwable lastError = null;
        for (int mode : bitrateModes) {
            MediaCodec codec = null;
            try {
                codec = (preferredEncoderName != null)
                        ? MediaCodec.createByCodecName(preferredEncoderName)
                        : MediaCodec.createEncoderByType(mime);
                int safeBitrate = bitrate;
                try {
                    MediaCodecInfo.VideoCapabilities vc = codec.getCodecInfo()
                            .getCapabilitiesForType(mime).getVideoCapabilities();
                    if (vc != null && vc.getBitrateRange() != null) {
                        safeBitrate = vc.getBitrateRange().clamp(bitrate);
                    }
                } catch (Throwable ignored) {
                }
                MediaFormat format = MediaFormat.createVideoFormat(mime, width, height);
                format.setInteger(
                        MediaFormat.KEY_COLOR_FORMAT,
                        MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
                format.setInteger(MediaFormat.KEY_BIT_RATE, safeBitrate);
                format.setInteger(MediaFormat.KEY_FRAME_RATE, frameRate);
                format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, DEFAULT_I_FRAME_INTERVAL_SEC);
                format.setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, REPEAT_PREVIOUS_FRAME_AFTER_US);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                    format.setInteger(MediaFormat.KEY_PRIORITY, 0);
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    format.setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0);
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1);
                }
                if (mode >= 0) {
                    format.setInteger(MediaFormat.KEY_BITRATE_MODE, mode);
                }
                codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                return codec;
            } catch (Throwable t) {
                lastError = t;
                if (codec != null) {
                    try {
                        codec.release();
                    } catch (Throwable ignored) {
                    }
                }
            }
        }
        throw new IOException("Unable to configure video encoder for " + mime, lastError);
    }

    /**
     * Returns true when the device exposes an HEVC surface encoder supporting at least 1080p.
     * Devices/emulators with only AOSP software HEVC (capped at 512x512) return false so
     * clients automatically negotiate full-HD H.264 instead.
     */
    public static boolean supportsHighResHevc() {
        try {
            MediaCodecInfo best = selectBestEncoderInfo(MediaFormat.MIMETYPE_VIDEO_HEVC);
            if (best == null) {
                return false;
            }
            MediaCodecInfo.CodecCapabilities caps =
                    best.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_HEVC);
            MediaCodecInfo.VideoCapabilities vc = caps != null ? caps.getVideoCapabilities() : null;
            if (vc == null) {
                return false;
            }
            return vc.getSupportedWidths().getUpper() >= 1080
                    && vc.getSupportedHeights().getUpper() >= 1080;
        } catch (Throwable t) {
            return false;
        }
    }

    private static boolean isSoftwareEncoder(MediaCodecInfo info) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            return info.isSoftwareOnly();
        }
        String name = info.getName().toLowerCase(java.util.Locale.ROOT);
        return name.startsWith("c2.android.")
                || name.startsWith("omx.google.")
                || name.contains(".sw.");
    }

    private static MediaCodecInfo selectBestEncoderInfo(String mime) {
        try {
            MediaCodecInfo[] infos = new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos();
            MediaCodecInfo best = null;
            long bestScore = -1L;
            for (MediaCodecInfo info : infos) {
                if (!info.isEncoder()) {
                    continue;
                }
                boolean matchesMime = false;
                for (String type : info.getSupportedTypes()) {
                    if (mime.equalsIgnoreCase(type)) {
                        matchesMime = true;
                        break;
                    }
                }
                if (!matchesMime) {
                    continue;
                }
                try {
                    MediaCodecInfo.CodecCapabilities caps = info.getCapabilitiesForType(mime);
                    MediaCodecInfo.VideoCapabilities vc = caps != null ? caps.getVideoCapabilities() : null;
                    if (vc == null) {
                        continue;
                    }
                    long maxPixels = (long) vc.getSupportedWidths().getUpper()
                            * (long) vc.getSupportedHeights().getUpper();
                    long hwBonus = isSoftwareEncoder(info) ? 0L : 100_000_000_000L;
                    long score = hwBonus + maxPixels;
                    if (score > bestScore) {
                        bestScore = score;
                        best = info;
                    }
                } catch (Throwable ignored) {
                }
            }
            return best;
        } catch (Throwable t) {
            return null;
        }
    }

    private static String selectBestEncoderName(String mime) {
        MediaCodecInfo best = selectBestEncoderInfo(mime);
        return best != null ? best.getName() : null;
    }

    private static int[] clampToCodecCapabilities(String mime, int reqW, int reqH) {
        try {
            MediaCodecInfo best = selectBestEncoderInfo(mime);
            MediaCodecInfo.CodecCapabilities caps = (best != null)
                    ? best.getCapabilitiesForType(mime)
                    : null;
            MediaCodecInfo.VideoCapabilities vc = caps != null ? caps.getVideoCapabilities() : null;
            if (vc != null) {
                int upperW = vc.getSupportedWidths().getUpper();
                int upperH = vc.getSupportedHeights().getUpper();
                if (reqW > upperW || reqH > upperH) {
                    int[] fitted = computeAlignedSize(reqW, reqH, upperW, upperH);
                    Log.i(TAG, "Clamped encoder dimensions from " + reqW + "x" + reqH
                            + " to " + fitted[0] + "x" + fitted[1]
                            + " (codec=" + best.getName() + " upper=" + upperW + "x" + upperH + ")");
                    return fitted;
                }
            }
        } catch (Throwable ignored) {
        }
        return new int[] { reqW, reqH };
    }

    private void drainLoop(MediaCodec codec) {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_DISPLAY);
        } catch (Throwable ignored) {
        }

        MediaCodec.BufferInfo bufferInfo = new MediaCodec.BufferInfo();
        byte[] reusableBuf = new byte[256 * 1024];

        try {
            while (running) {
                int outputIndex;
                try {
                    outputIndex = codec.dequeueOutputBuffer(bufferInfo, DEQUEUE_TIMEOUT_US);
                } catch (IllegalStateException e) {
                    if (running) {
                        Log.w(TAG, "dequeueOutputBuffer stopped: " + e.getMessage());
                    }
                    break;
                } catch (Throwable t) {
                    Log.e(TAG, "Unexpected error in dequeueOutputBuffer", t);
                    break;
                }

                if (outputIndex == MediaCodec.INFO_TRY_AGAIN_LATER) {
                    continue;
                }
            if (outputIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                try {
                    cacheCodecConfigFromFormat(codec.getOutputFormat());
                } catch (Throwable t) {
                    Log.w(TAG, "Failed to extract codec config from output format", t);
                }
                continue;
            }
            if (outputIndex < 0) {
                continue;
            }

            try {
                ByteBuffer outputBuffer = codec.getOutputBuffer(outputIndex);
                if (outputBuffer != null && bufferInfo.size > 0) {
                    outputBuffer.position(bufferInfo.offset);
                    outputBuffer.limit(bufferInfo.offset + bufferInfo.size);

                    boolean isCodecConfig = (bufferInfo.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0;
                    if (isCodecConfig) {
                        byte[] config = new byte[bufferInfo.size];
                        outputBuffer.get(config);
                        cachedCodecConfig = config;
                    } else {
                        boolean isKeyFrame = (bufferInfo.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0;
                        byte[] csd = isKeyFrame ? cachedCodecConfig : null;

                        int frameSize = bufferInfo.size;
                        boolean needsPrepend = isKeyFrame && csd != null && csd.length > 0;

                        if (needsPrepend) {
                            if (reusableBuf.length < frameSize) {
                                reusableBuf = new byte[frameSize];
                            }
                            outputBuffer.get(reusableBuf, 0, frameSize);
                            if (startsWithBytes(reusableBuf, frameSize, csd)) {
                                deliverFrame(reusableBuf, 0, frameSize, true, bufferInfo.presentationTimeUs);
                            } else {
                                int totalSize = csd.length + frameSize;
                                byte[] combined = new byte[totalSize];
                                System.arraycopy(csd, 0, combined, 0, csd.length);
                                System.arraycopy(reusableBuf, 0, combined, csd.length, frameSize);
                                deliverFrame(combined, 0, totalSize, true, bufferInfo.presentationTimeUs);
                            }
                        } else {
                            if (reusableBuf.length < frameSize) {
                                reusableBuf = new byte[frameSize];
                            }
                            outputBuffer.get(reusableBuf, 0, frameSize);
                            deliverFrame(reusableBuf, 0, frameSize, isKeyFrame, bufferInfo.presentationTimeUs);
                        }
                    }
                }
            } catch (Throwable t) {
                if (running) {
                    Log.w(TAG, "Error draining encoded video frame", t);
                }
                } finally {
                    try {
                        codec.releaseOutputBuffer(outputIndex, false);
                    } catch (Throwable ignored) {
                    }
                }
            }
        } finally {
            running = false;
        }
    }

    private void deliverFrame(byte[] data, int offset, int length, boolean isKeyFrame, long ptsUs) {
        if (frameCallback != null && running) {
            frameCallback.onEncodedFrame(data, offset, length, isKeyFrame, ptsUs);
        }
    }

    private void cacheCodecConfigFromFormat(MediaFormat format) {
        if (format == null) {
            return;
        }
        ByteBuffer csd0 = format.getByteBuffer("csd-0");
        ByteBuffer csd1 = format.getByteBuffer("csd-1");
        int len0 = csd0 != null ? csd0.remaining() : 0;
        int len1 = csd1 != null ? csd1.remaining() : 0;
        if (len0 + len1 <= 0) {
            return;
        }
        byte[] config = new byte[len0 + len1];
        if (len0 > 0) {
            csd0.duplicate().get(config, 0, len0);
        }
        if (len1 > 0) {
            csd1.duplicate().get(config, len0, len1);
        }
        cachedCodecConfig = config;
    }

    private static boolean startsWithBytes(byte[] data, int dataLen, byte[] prefix) {
        if (data == null || prefix == null || dataLen < prefix.length) {
            return false;
        }
        for (int i = 0; i < prefix.length; i++) {
            if (data[i] != prefix[i]) {
                return false;
            }
        }
        return true;
    }

    public static int[] computeAlignedSize(int srcW, int srcH, int maxW, int maxH) {
        int safeSrcW = Math.max(16, srcW);
        int safeSrcH = Math.max(16, srcH);
        int safeMaxW = maxW > 0 ? maxW : safeSrcW;
        int safeMaxH = maxH > 0 ? maxH : safeSrcH;

        double scale = Math.min(1.0, Math.min((double) safeMaxW / safeSrcW, (double) safeMaxH / safeSrcH));
        int scaledW = (int) Math.round(safeSrcW * scale);
        int scaledH = (int) Math.round(safeSrcH * scale);

        int alignedW = alignDown16(Math.min(scaledW, safeMaxW));
        int alignedH = alignDown16(Math.min(scaledH, safeMaxH));
        return new int[] { alignedW, alignedH };
    }

    private static int alignDown16(int value) {
        int aligned = (value / 16) * 16;
        return Math.max(16, aligned);
    }

    private static void joinThreadQuietly(Thread thread) {
        if (thread == null) {
            return;
        }
        try {
            thread.join(THREAD_JOIN_TIMEOUT_MS);
            if (thread.isAlive()) {
                thread.interrupt();
                thread.join(300L);
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }
}
