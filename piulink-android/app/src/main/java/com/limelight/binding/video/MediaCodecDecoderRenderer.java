package com.limelight.binding.video;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.IntPredicate;


import com.limelight.BuildConfig;
import com.limelight.DiagnosticReport;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;

import android.annotation.TargetApi;
import android.app.Activity;
import android.content.Context;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.net.ConnectivityManager;
import android.media.MediaCodec.BufferInfo;
import android.media.MediaCodec.CodecException;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;
import android.os.SystemClock;
import android.util.Range;
import android.view.Choreographer;
import android.view.SurfaceHolder;

public class MediaCodecDecoderRenderer extends VideoDecoderRenderer implements Choreographer.FrameCallback {

    // Used on versions < 5.0
    private ByteBuffer[] legacyInputBuffers;

    private MediaCodecInfo avcDecoder;
    private MediaCodecInfo hevcDecoder;
    private MediaCodecInfo av1Decoder;

    private final ArrayList<byte[]> vpsBuffers = new ArrayList<>();
    private final ArrayList<byte[]> spsBuffers = new ArrayList<>();
    private final ArrayList<byte[]> ppsBuffers = new ArrayList<>();
    private boolean submittedCsd;
    private byte[] currentHdrMetadata;

    private int nextInputBufferIndex = -1;
    private ByteBuffer nextInputBuffer;

    private Context context;
    private Activity activity;
    private volatile MediaCodec videoDecoder;
    private volatile boolean decoderReleased;
    private Thread rendererThread;
    private boolean needsSpsBitstreamFixup, isExynos4;
    private boolean adaptivePlayback, directSubmit, fusedIdrFrame;
    private boolean constrainedHighProfile;
    private boolean refFrameInvalidationAvc, refFrameInvalidationHevc, refFrameInvalidationAv1;
    private byte optimalSlicesPerFrame;
    private boolean refFrameInvalidationActive;
    private int initialWidth, initialHeight;
    private int maxDecodeWidth, maxDecodeHeight;
    private volatile MediaCodecInfo.VideoCapabilities liveVideoCaps, frameRateCaps;
    private volatile android.util.Size decodedSize;
    private volatile int outputTransfer = -1;
    private volatile long firstSizePts = Long.MAX_VALUE;
    private android.util.Size nextOutputSize;

    public boolean supportsLiveMode(int width, int height, int fps) {
        if (width <= 0 || height <= 0 || fps <= 0 || (width & 1) != 0 || (height & 1) != 0) {
            return false;
        }
        MediaCodecInfo.VideoCapabilities caps = liveVideoCaps;
        if (caps == null && width == initialWidth && height == initialHeight) caps = frameRateCaps;
        if (caps != null) {
            return width <= maxDecodeWidth && height <= maxDecodeHeight &&
                    caps.areSizeAndRateSupported(width, height, fps);
        }
        if (com.limelight.piulink.PiuLinkRustBridge.nativeIsNdkVideoActive()) {
            MediaCodecInfo.VideoCapabilities ndkCaps = resolveNdkVideoCapabilities(width, height);
            return ndkCaps != null && ndkCaps.areSizeAndRateSupported(width, height, fps);
        }
        return false;
    }

    public void onExternalNdkSetup(int format, int width, int height, int redrawRate) {
        this.videoFormat = format;
        this.initialWidth = width;
        this.initialHeight = height;
        this.refreshRate = redrawRate;
        MediaCodecInfo.VideoCapabilities caps = resolveNdkVideoCapabilities(width, height);
        if (caps != null) {
            this.frameRateCaps = caps;
            this.liveVideoCaps = caps;
            Range<Integer> widths = caps.getSupportedWidths();
            Range<Integer> heights = caps.getSupportedHeights();
            this.maxDecodeWidth = Math.max(width, widths != null ? Math.min(4096, widths.getUpper()) : 3840);
            this.maxDecodeHeight = Math.max(height, heights != null ? Math.min(4096, heights.getUpper()) : 3840);
        }
    }

    private MediaCodecInfo.VideoCapabilities resolveNdkVideoCapabilities(int width, int height) {
        try {
            String mimeType = null;
            MediaCodecInfo info = null;
            if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) {
                mimeType = "video/av01";
                info = av1Decoder != null ? av1Decoder : MediaCodecHelper.findProbableSafeDecoder(mimeType, -1);
            } else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) {
                mimeType = "video/hevc";
                info = hevcDecoder != null ? hevcDecoder : MediaCodecHelper.findProbableSafeDecoder(mimeType, -1);
            } else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) {
                mimeType = "video/avc";
                info = avcDecoder != null ? avcDecoder : findAvcDecoder();
            }
            if (info == null && activity != null && prefs != null) {
                DecoderChoice choice = findSettingsLiveDecoder(activity, prefs, width, height);
                if (choice != null) {
                    info = choice.decoder;
                    mimeType = choice.mimeType;
                }
            }
            if (info != null && mimeType != null) {
                return info.getCapabilitiesForType(mimeType).getVideoCapabilities();
            }
        } catch (RuntimeException | LinkageError ignored) {
        }
        return null;
    }

    /** Decoder capability check used before a stream exists, matching the live-mode gate. */
    public static IntPredicate settingsLiveFrameRateSupport(Activity activity,
                                                            PreferenceConfiguration prefs,
                                                            int width, int height) {
        if (activity == null || prefs == null || width <= 0 || height <= 0 ||
                (width & 1) != 0 || (height & 1) != 0) {
            return fps -> false;
        }
        try {
            MediaCodecHelper.initialize(activity, GlPreferences.readPreferences(activity).glRenderer);
            DecoderChoice choice = findSettingsLiveDecoder(activity, prefs, width, height);
            if (choice == null || choice.decoder == null) {
                return fps -> false;
            }
            MediaCodecInfo.VideoCapabilities caps =
                    choice.decoder.getCapabilitiesForType(choice.mimeType).getVideoCapabilities();
            return fps -> fps > 0 && caps.areSizeAndRateSupported(width, height, fps);
        } catch (RuntimeException | LinkageError ignored) {
            return fps -> false;
        }
    }

    private static final class DecoderChoice {
        final MediaCodecInfo decoder;
        final String mimeType;

        DecoderChoice(MediaCodecInfo decoder, String mimeType) {
            this.decoder = decoder;
            this.mimeType = mimeType;
        }
    }

    private static DecoderChoice findSettingsLiveDecoder(Activity activity, PreferenceConfiguration prefs,
                                                         int width, int height) {
        boolean metered = false;
        try {
            ConnectivityManager cm = (ConnectivityManager) activity.getSystemService(Context.CONNECTIVITY_SERVICE);
            metered = cm != null && cm.isActiveNetworkMetered();
        } catch (RuntimeException ignored) {
        }
        PreferenceConfiguration.FormatOption format = prefs.videoFormat;
        boolean preferAv1 = format == PreferenceConfiguration.FormatOption.FORCE_AV1 ||
                (format == PreferenceConfiguration.FormatOption.AUTO &&
                        (metered || (long) width * height > 1920L * 1080L));

        if (format == PreferenceConfiguration.FormatOption.FORCE_AV1) {
            MediaCodecInfo av1 = MediaCodecHelper.findProbableSafeDecoder("video/av01", -1);
            if (av1 != null) return new DecoderChoice(av1, "video/av01");
        }
        if (preferAv1 && format == PreferenceConfiguration.FormatOption.AUTO) {
            MediaCodecInfo av1 = MediaCodecHelper.findProbableSafeDecoder("video/av01", -1);
            if (av1 != null && MediaCodecHelper.isDecoderWhitelistedForAv1(av1)) {
                return new DecoderChoice(av1, "video/av01");
            }
        }
        if (format != PreferenceConfiguration.FormatOption.FORCE_H264 &&
                format != PreferenceConfiguration.FormatOption.FORCE_AV1) {
            MediaCodecInfo hevc = MediaCodecHelper.findProbableSafeDecoder("video/hevc", -1);
            if (hevc != null && (format == PreferenceConfiguration.FormatOption.FORCE_HEVC ||
                    MediaCodecHelper.decoderIsWhitelistedForHevc(hevc))) {
                return new DecoderChoice(hevc, "video/hevc");
            }
        }
        MediaCodecInfo avc = MediaCodecHelper.findProbableSafeDecoder(
                "video/avc", MediaCodecInfo.CodecProfileLevel.AVCProfileHigh);
        if (avc == null) {
            avc = MediaCodecHelper.findFirstDecoder("video/avc");
        }
        return avc == null ? null : new DecoderChoice(avc, "video/avc");
    }

    private void readOutputSize() {
        MediaCodec codec = videoDecoder;
        if (stopping || decoderReleased || codec == null) {
            return;
        }
        outputFormat = codec.getOutputFormat();
        int w = outputFormat.getInteger(MediaFormat.KEY_WIDTH), h = outputFormat.getInteger(MediaFormat.KEY_HEIGHT);
        if (outputFormat.containsKey("crop-left") && outputFormat.containsKey("crop-right") &&
                outputFormat.containsKey("crop-top") && outputFormat.containsKey("crop-bottom")) {
            w = outputFormat.getInteger("crop-right") - outputFormat.getInteger("crop-left") + 1;
            h = outputFormat.getInteger("crop-bottom") - outputFormat.getInteger("crop-top") + 1;
        }
        nextOutputSize = new android.util.Size(w, h);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            int standard = outputFormatInteger(MediaFormat.KEY_COLOR_STANDARD);
            int range = outputFormatInteger(MediaFormat.KEY_COLOR_RANGE);
            outputTransfer = outputFormatInteger(MediaFormat.KEY_COLOR_TRANSFER);
            DiagnosticReport.playbackEvent("stream.android.video_transfer",
                    "PiuLink decoder output " + nextOutputSize + ", color-standard=" + standard +
                            ", color-range=" + range + ", color-transfer=" + outputTransfer, outputTransfer);
        } else {
            LimeLog.info("PiuLink decoder output " + nextOutputSize);
        }
    }

    private int outputFormatInteger(String name) {
        return outputFormat.containsKey(name) ? outputFormat.getInteger(name) : -1;
    }
    private int videoFormat;
    private volatile SurfaceHolder renderTarget;
    private volatile boolean stopping;
    private CrashListener crashListener;
    private boolean reportedCrash;
    private int consecutiveCrashCount;
    private String glRenderer;
    private boolean foreground = true;
    private PerfOverlayListener perfListener;

    private static final int CR_MAX_TRIES = 10;
    private static final int CR_RECOVERY_TYPE_NONE = 0;
    private static final int CR_RECOVERY_TYPE_FLUSH = 1;
    private static final int CR_RECOVERY_TYPE_RESTART = 2;
    private static final int CR_RECOVERY_TYPE_RESET = 3;
    private AtomicInteger codecRecoveryType = new AtomicInteger(CR_RECOVERY_TYPE_NONE);
    private final Object codecRecoveryMonitor = new Object();

    // Each thread that touches the MediaCodec object or any associated buffers must have a flag
    // here and must call doCodecRecoveryIfRequired() on a regular basis.
    private static final int CR_FLAG_INPUT_THREAD = 0x1;
    private static final int CR_FLAG_RENDER_THREAD = 0x2;
    private static final int CR_FLAG_CHOREOGRAPHER = 0x4;
    private static final int CR_FLAG_ALL = CR_FLAG_INPUT_THREAD | CR_FLAG_RENDER_THREAD | CR_FLAG_CHOREOGRAPHER;
    private int codecRecoveryThreadQuiescedFlags = 0;
    private int codecRecoveryAttempts = 0;
    private static final int MAX_STALL_RECOVERIES_PER_EPISODE = 3;
    private int stallRecoveryCount = 0;
    private final DecoderOperatingRatePolicy operatingRatePolicy = new DecoderOperatingRatePolicy();
    private volatile boolean pendingHdrRestart = false;
    private MediaCodecInfo activeDecoderInfo;
    private String activeMimeType;

    private MediaFormat inputFormat;
    private MediaFormat outputFormat;
    private MediaFormat configuredFormat;

    private boolean needsBaselineSpsHack;

    private RendererException initialException;
    private long initialExceptionTimestamp;
    private static final int EXCEPTION_REPORT_DELAY_MS = 3000;

    private VideoStats activeWindowVideoStats;
    private VideoStats lastWindowVideoStats;
    private VideoStats globalVideoStats;
    private volatile int recentReceivedVideoKbps;
    private volatile long recentVideoSampleAtMs;
    private volatile long lastDecodeUnitAtMs;
    private final VideoRenderWatchdog renderWatchdog =
            new VideoRenderWatchdog(Build.VERSION.SDK_INT >= Build.VERSION_CODES.M);
    private boolean firstFrameSubmitted;

    private long lastTimestampUs;
    private int lastFrameNumber;
    private volatile int refreshRate;

    public void setLiveFrameRate(int fps) { refreshRate = fps; }
    private PreferenceConfiguration prefs;

    private final ByteBuffer outputBufferQueue = ByteBuffer.allocateDirect(12);
    private int updateOutputQueue(int operation, int index, long timestamp) {
        synchronized (outputBufferQueue) {
            return MoonBridge.rustBalancedFrame(outputBufferQueue, operation, index, timestamp,
                                                 lastRenderedFrameTimeNanos, refreshRate);
        }
    }
    private long lastRenderedFrameTimeNanos;
    private static final long DISPLAY_REFRESH_QUERY_INTERVAL_NS = 1_000_000_000L;
    private boolean hasLastMinLatencyPresent;
    private long lastMinLatencyPresentNs;
    private long lastDisplayRefreshQueryNs;
    private float cachedDisplayRefreshHz;
    private long cachedVsyncPeriodNs;
    private HandlerThread choreographerHandlerThread;
    private Handler choreographerHandler;

    private int numSpsIn;
    private int numPpsIn;
    private int numVpsIn;
    private int numFramesIn;
    private int numFramesOut;

    private MediaCodecInfo findAvcDecoder() {
        MediaCodecInfo decoder = MediaCodecHelper.findProbableSafeDecoder("video/avc", MediaCodecInfo.CodecProfileLevel.AVCProfileHigh);
        if (decoder == null) {
            decoder = MediaCodecHelper.findFirstDecoder("video/avc");
        }
        return decoder;
    }

    @TargetApi(Build.VERSION_CODES.LOLLIPOP)
    private boolean decoderCanMeetPerformancePoint(MediaCodecInfo.VideoCapabilities caps, PreferenceConfiguration prefs) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            MediaCodecInfo.VideoCapabilities.PerformancePoint targetPerfPoint = new MediaCodecInfo.VideoCapabilities.PerformancePoint(prefs.width, prefs.height, prefs.fps);
            List<MediaCodecInfo.VideoCapabilities.PerformancePoint> perfPoints = caps.getSupportedPerformancePoints();
            if (perfPoints != null) {
                for (MediaCodecInfo.VideoCapabilities.PerformancePoint perfPoint : perfPoints) {
                    // If we find a performance point that covers our target, we're good to go
                    if (perfPoint.covers(targetPerfPoint)) {
                        return true;
                    }
                }

                // We had performance point data but none met the specified streaming settings
                return false;
            }

            // Fall-through to try the Android M API if there's no performance point data
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            try {
                // We'll ask the decoder what it can do for us at this resolution and see if our
                // requested frame rate falls below or inside the range of achievable frame rates.
                Range<Double> fpsRange = caps.getAchievableFrameRatesFor(prefs.width, prefs.height);
                if (fpsRange != null) {
                    return prefs.fps <= fpsRange.getUpper();
                }

                // Fall-through to try the Android L API if there's no performance point data
            } catch (IllegalArgumentException e) {
                // Video size not supported at any frame rate
                return false;
            }
        }

        // As a last resort, we will use areSizeAndRateSupported() which is explicitly NOT a
        // performance metric, but it can work at least for the purpose of determining if
        // the codec is going to die when given a stream with the specified settings.
        return caps.areSizeAndRateSupported(prefs.width, prefs.height, prefs.fps);
    }

    private boolean decoderCanMeetPerformancePointWithHevcAndNotAvc(MediaCodecInfo hevcDecoderInfo, MediaCodecInfo avcDecoderInfo, PreferenceConfiguration prefs) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            MediaCodecInfo.VideoCapabilities avcCaps = avcDecoderInfo.getCapabilitiesForType("video/avc").getVideoCapabilities();
            MediaCodecInfo.VideoCapabilities hevcCaps = hevcDecoderInfo.getCapabilitiesForType("video/hevc").getVideoCapabilities();

            return !decoderCanMeetPerformancePoint(avcCaps, prefs) && decoderCanMeetPerformancePoint(hevcCaps, prefs);
        }
        else {
            // No performance data
            return false;
        }
    }

    private boolean decoderCanMeetPerformancePointWithAv1AndNotHevc(MediaCodecInfo av1DecoderInfo, MediaCodecInfo hevcDecoderInfo, PreferenceConfiguration prefs) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            MediaCodecInfo.VideoCapabilities av1Caps = av1DecoderInfo.getCapabilitiesForType("video/av01").getVideoCapabilities();
            MediaCodecInfo.VideoCapabilities hevcCaps = hevcDecoderInfo.getCapabilitiesForType("video/hevc").getVideoCapabilities();

            return !decoderCanMeetPerformancePoint(hevcCaps, prefs) && decoderCanMeetPerformancePoint(av1Caps, prefs);
        }
        else {
            // No performance data
            return false;
        }
    }

    private boolean decoderCanMeetPerformancePointWithAv1AndNotAvc(MediaCodecInfo av1DecoderInfo, MediaCodecInfo avcDecoderInfo, PreferenceConfiguration prefs) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            MediaCodecInfo.VideoCapabilities avcCaps = avcDecoderInfo.getCapabilitiesForType("video/avc").getVideoCapabilities();
            MediaCodecInfo.VideoCapabilities av1Caps = av1DecoderInfo.getCapabilitiesForType("video/av01").getVideoCapabilities();

            return !decoderCanMeetPerformancePoint(avcCaps, prefs) && decoderCanMeetPerformancePoint(av1Caps, prefs);
        }
        else {
            // No performance data
            return false;
        }
    }

    private MediaCodecInfo findHevcDecoder(PreferenceConfiguration prefs, boolean meteredNetwork, boolean requestedHdr) {
        // Don't return anything if H.264 is forced
        if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_H264) {
            return null;
        }

        // We don't try the first HEVC decoder. We'd rather fall back to hardware accelerated AVC instead
        //
        // We need HEVC Main profile, so we could pass that constant to findProbableSafeDecoder, however
        // some decoders (at least Qualcomm's Snapdragon 805) don't properly report support
        // for even required levels of HEVC.
        MediaCodecInfo hevcDecoderInfo = MediaCodecHelper.findProbableSafeDecoder("video/hevc", -1);
        if (hevcDecoderInfo != null) {
            if (!MediaCodecHelper.decoderIsWhitelistedForHevc(hevcDecoderInfo)) {
                LimeLog.info("Found HEVC decoder, but it's not whitelisted - "+hevcDecoderInfo.getName());

                // Force HEVC enabled if the user asked for it
                if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_HEVC) {
                    LimeLog.info("Forcing HEVC enabled despite non-whitelisted decoder");
                }
                // HDR implies HEVC forced on, since HEVCMain10HDR10 is required for HDR.
                else if (requestedHdr) {
                    LimeLog.info("Forcing HEVC enabled for HDR streaming");
                }
                // > 4K streaming also requires HEVC, so force it on there too.
                else if (prefs.width > 4096 || prefs.height > 4096) {
                    LimeLog.info("Forcing HEVC enabled for over 4K streaming");
                }
                // Use HEVC if the H.264 decoder is unable to meet the performance point
                else if (avcDecoder != null && decoderCanMeetPerformancePointWithHevcAndNotAvc(hevcDecoderInfo, avcDecoder, prefs)) {
                    LimeLog.info("Using non-whitelisted HEVC decoder to meet performance point");
                }
                else {
                    return null;
                }
            }
        }

        return hevcDecoderInfo;
    }

    private MediaCodecInfo findAv1Decoder(PreferenceConfiguration prefs) {
        if (prefs.videoFormat != PreferenceConfiguration.FormatOption.FORCE_AV1 &&
                !(prefs.videoFormat == PreferenceConfiguration.FormatOption.AUTO && prefs.preferAv1ForAuto)) {
            return null;
        }

        MediaCodecInfo decoderInfo = MediaCodecHelper.findProbableSafeDecoder("video/av01", -1);
        if (decoderInfo != null) {
            if (!MediaCodecHelper.isDecoderWhitelistedForAv1(decoderInfo)) {
                LimeLog.info("Found AV1 decoder, but it's not whitelisted - "+decoderInfo.getName());

                // Force HEVC enabled if the user asked for it
                if (prefs.videoFormat == PreferenceConfiguration.FormatOption.FORCE_AV1) {
                    LimeLog.info("Forcing AV1 enabled despite non-whitelisted decoder");
                }
                // Use AV1 if the HEVC decoder is unable to meet the performance point
                else if (hevcDecoder != null && decoderCanMeetPerformancePointWithAv1AndNotHevc(decoderInfo, hevcDecoder, prefs)) {
                    LimeLog.info("Using non-whitelisted AV1 decoder to meet performance point");
                }
                // Use AV1 if the H.264 decoder is unable to meet the performance point and we have no HEVC decoder
                else if (hevcDecoder == null && decoderCanMeetPerformancePointWithAv1AndNotAvc(decoderInfo, avcDecoder, prefs)) {
                    LimeLog.info("Using non-whitelisted AV1 decoder to meet performance point");
                }
                else {
                    return null;
                }
            }

            // Automatic mode must never select AV1 through software decoding or
            // a decoder that cannot sustain the requested resolution and FPS.
            if (prefs.videoFormat == PreferenceConfiguration.FormatOption.AUTO &&
                    !decoderCanMeetPerformancePoint(
                            decoderInfo.getCapabilitiesForType("video/av01").getVideoCapabilities(), prefs)) {
                LimeLog.info("AV1 decoder cannot meet the requested automatic codec performance point");
                return null;
            }
        }

        return decoderInfo;
    }

    public void setRenderTarget(SurfaceHolder renderTarget) {
        SurfaceHolder previous = this.renderTarget;
        this.renderTarget = renderTarget;
        if (previous == null && renderTarget != null && videoDecoder != null && !stopping && !decoderReleased) {
            // The Java fallback codec is still bound to the old surface. The normal
            // recovery path synchronizes the input/output threads and requests an IDR.
            codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_NONE, CR_RECOVERY_TYPE_RESTART);
        }
    }

    public MediaCodecDecoderRenderer(Activity activity, PreferenceConfiguration prefs,
                                     CrashListener crashListener, int consecutiveCrashCount,
                                     boolean meteredData, boolean requestedHdr,
                                     String glRenderer, PerfOverlayListener perfListener) {
        //dumpDecoders();

        this.context = activity;
        this.activity = activity;
        this.prefs = prefs;
        this.crashListener = crashListener;
        this.consecutiveCrashCount = consecutiveCrashCount;
        this.glRenderer = glRenderer;
        this.perfListener = perfListener;

        this.activeWindowVideoStats = new VideoStats();
        this.lastWindowVideoStats = new VideoStats();
        this.globalVideoStats = new VideoStats();

        avcDecoder = findAvcDecoder();
        if (avcDecoder != null) {
            LimeLog.info("Selected AVC decoder: "+avcDecoder.getName());
        }
        else {
            LimeLog.warning("No AVC decoder found");
        }

        hevcDecoder = findHevcDecoder(prefs, meteredData, requestedHdr);
        if (hevcDecoder != null) {
            LimeLog.info("Selected HEVC decoder: "+hevcDecoder.getName());
        }
        else {
            LimeLog.info("No HEVC decoder found");
        }

        av1Decoder = findAv1Decoder(prefs);
        if (av1Decoder != null) {
            LimeLog.info("Selected AV1 decoder: "+av1Decoder.getName());
        }
        else {
            LimeLog.info("No AV1 decoder found");
        }

        // Set attributes that are queried in getCapabilities(). This must be done here
        // because getCapabilities() may be called before setup() in current versions of the common
        // library. The limitation of this is that we don't know whether we're using HEVC or AVC.
        int avcOptimalSlicesPerFrame = 0;
        int hevcOptimalSlicesPerFrame = 0;
        if (avcDecoder != null) {
            directSubmit = MediaCodecHelper.decoderCanDirectSubmit(avcDecoder.getName());
            refFrameInvalidationAvc = MediaCodecHelper.decoderSupportsRefFrameInvalidationAvc(avcDecoder.getName(), prefs.height);
            avcOptimalSlicesPerFrame = MediaCodecHelper.getDecoderOptimalSlicesPerFrame(avcDecoder.getName());

            if (directSubmit) {
                LimeLog.info("Decoder "+avcDecoder.getName()+" will use direct submit");
            }
            if (refFrameInvalidationAvc) {
                LimeLog.info("Decoder "+avcDecoder.getName()+" will use reference frame invalidation for AVC");
            }
            LimeLog.info("Decoder "+avcDecoder.getName()+" wants "+avcOptimalSlicesPerFrame+" slices per frame");
        }

        if (hevcDecoder != null) {
            refFrameInvalidationHevc = MediaCodecHelper.decoderSupportsRefFrameInvalidationHevc(hevcDecoder);
            hevcOptimalSlicesPerFrame = MediaCodecHelper.getDecoderOptimalSlicesPerFrame(hevcDecoder.getName());

            if (refFrameInvalidationHevc) {
                LimeLog.info("Decoder "+hevcDecoder.getName()+" will use reference frame invalidation for HEVC");
            }

            LimeLog.info("Decoder "+hevcDecoder.getName()+" wants "+hevcOptimalSlicesPerFrame+" slices per frame");
        }

        if (av1Decoder != null) {
            refFrameInvalidationAv1 = MediaCodecHelper.decoderSupportsRefFrameInvalidationAv1(av1Decoder);

            if (refFrameInvalidationAv1) {
                LimeLog.info("Decoder "+av1Decoder.getName()+" will use reference frame invalidation for AV1");
            }
        }

        // Use the larger of the two slices per frame preferences
        optimalSlicesPerFrame = (byte)Math.max(avcOptimalSlicesPerFrame, hevcOptimalSlicesPerFrame);
        LimeLog.info("Requesting "+optimalSlicesPerFrame+" slices per frame");

        if (consecutiveCrashCount % 2 == 1) {
            refFrameInvalidationAvc = refFrameInvalidationHevc = false;
            LimeLog.warning("Disabling RFI due to previous crash");
        }
    }

    public boolean isHevcSupported() {
        return hevcDecoder != null;
    }

    public boolean isAvcSupported() {
        return avcDecoder != null;
    }

    public boolean isHevcMain10Hdr10Supported() {
        if (hevcDecoder == null) {
            return false;
        }

        for (MediaCodecInfo.CodecProfileLevel profileLevel : hevcDecoder.getCapabilitiesForType("video/hevc").profileLevels) {
            if (profileLevel.profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10HDR10) {
                LimeLog.info("HEVC decoder "+hevcDecoder.getName()+" supports HEVC Main10 HDR10");
                return true;
            }
        }

        return false;
    }

    public boolean isAv1Supported() {
        return av1Decoder != null;
    }

    public boolean isAv1Main10Supported() {
        if (av1Decoder == null) {
            return false;
        }

        for (MediaCodecInfo.CodecProfileLevel profileLevel : av1Decoder.getCapabilitiesForType("video/av01").profileLevels) {
            if (profileLevel.profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10) {
                LimeLog.info("AV1 decoder "+av1Decoder.getName()+" supports AV1 Main 10 HDR10");
                return true;
            }
        }

        return false;
    }

    public int getPreferredColorSpace() {
        // Default to Rec 709 which is probably better supported on modern devices.
        //
        // We are sticking to Rec 601 on older devices unless the device has an HEVC decoder
        // to avoid possible regressions (and they are < 5% of installed devices). If we have
        // an HEVC decoder, we will use Rec 709 (even for H.264) since we can't choose a
        // colorspace by codec (and it's probably safe to say a SoC with HEVC decoding is
        // plenty modern enough to handle H.264 VUI colorspace info).
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O || hevcDecoder != null || av1Decoder != null) {
            return MoonBridge.COLORSPACE_REC_709;
        }
        else {
            return MoonBridge.COLORSPACE_REC_601;
        }
    }

    public int getPreferredColorRange() {
        if (prefs.fullRange) {
            return MoonBridge.COLOR_RANGE_FULL;
        }
        else {
            return MoonBridge.COLOR_RANGE_LIMITED;
        }
    }

    public void notifyVideoForeground() {
        foreground = true;
    }

    public void notifyVideoBackground() {
        foreground = false;
    }

    public int getActiveVideoFormat() {
        return this.videoFormat;
    }

    private MediaFormat createBaseMediaFormat(String mimeType) {
        MediaFormat videoFormat = MediaFormat.createVideoFormat(mimeType, initialWidth, initialHeight);

        // Avoid setting KEY_FRAME_RATE on Lollipop and earlier to reduce compatibility risk
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            videoFormat.setInteger(MediaFormat.KEY_FRAME_RATE, refreshRate);
        }

        // Populate keys for adaptive playback
        if (adaptivePlayback) {
            videoFormat.setInteger(MediaFormat.KEY_MAX_WIDTH, maxDecodeWidth);
            videoFormat.setInteger(MediaFormat.KEY_MAX_HEIGHT, maxDecodeHeight);
        }

        // Android 7.0 adds color options to the MediaFormat
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            videoFormat.setInteger(MediaFormat.KEY_COLOR_RANGE,
                    getPreferredColorRange() == MoonBridge.COLOR_RANGE_FULL ?
                    MediaFormat.COLOR_RANGE_FULL : MediaFormat.COLOR_RANGE_LIMITED);

            // If the stream is HDR-capable, the decoder will detect transitions in color standards
            // rather than us hardcoding them into the MediaFormat.
            if ((getActiveVideoFormat() & MoonBridge.VIDEO_FORMAT_MASK_10BIT) == 0) {
                // Set color format keys when not in HDR mode, since we know they won't change
                videoFormat.setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
                switch (getPreferredColorSpace()) {
                    case MoonBridge.COLORSPACE_REC_601:
                        videoFormat.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT601_NTSC);
                        break;
                    case MoonBridge.COLORSPACE_REC_709:
                        videoFormat.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709);
                        break;
                    case MoonBridge.COLORSPACE_REC_2020:
                        videoFormat.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT2020);
                        break;
                }
            }
        }

        return videoFormat;
    }

    private void configureAndStartDecoder(MediaCodec decoder, MediaFormat format) {
        // Set HDR metadata if present
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            if (currentHdrMetadata != null) {
                ByteBuffer hdrStaticInfo = ByteBuffer.allocate(25).order(ByteOrder.LITTLE_ENDIAN);
                ByteBuffer hdrMetadata = ByteBuffer.wrap(currentHdrMetadata).order(ByteOrder.LITTLE_ENDIAN);

                // Create a HDMI Dynamic Range and Mastering InfoFrame as defined by CTA-861.3
                hdrStaticInfo.put((byte) 0); // Metadata type
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // RX
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // RY
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // GX
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // GY
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // BX
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // BY
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // White X
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // White Y
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // Max mastering luminance
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // Min mastering luminance
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // Max content luminance
                hdrStaticInfo.putShort(hdrMetadata.getShort()); // Max frame average luminance

                hdrStaticInfo.rewind();
                format.setByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO, hdrStaticInfo);
            }
            else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                format.removeKey(MediaFormat.KEY_HDR_STATIC_INFO);
            }
        }

        SurfaceHolder target = renderTarget;
        if (target == null || target.getSurface() == null || !target.getSurface().isValid()) {
            throw new IllegalArgumentException("Render target surface is invalid");
        }

        LimeLog.info("Configuring with format: "+format);

        decoder.configure(format, target.getSurface(), null, 0);

        configuredFormat = format;

        // After reconfiguration, we must resubmit CSD buffers
        submittedCsd = false;
        vpsBuffers.clear();
        spsBuffers.clear();
        ppsBuffers.clear();

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            // This will contain the actual accepted input format attributes
            inputFormat = decoder.getInputFormat();
            LimeLog.info("Input format: "+inputFormat);
        }

        decoder.setVideoScalingMode(MediaCodec.VIDEO_SCALING_MODE_SCALE_TO_FIT);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            decoder.setOnFrameRenderedListener(new MediaCodec.OnFrameRenderedListener() {
                private boolean reported;
                private android.util.Size renderedSize;
                @Override
                public void onFrameRendered(MediaCodec mediaCodec, long presentationTimeUs, long renderTimeNanos) {
                    if (presentationTimeUs != Long.MAX_VALUE) {
                        renderWatchdog.noteFrameRendered(SystemClock.elapsedRealtime());
                        stallRecoveryCount = 0;
                    }
                    if (!reported && presentationTimeUs != Long.MAX_VALUE) {
                        reported = true;
                        LimeLog.info("PiuLink desktop first frame monotonicMs=" + renderTimeNanos / 1000000L);
                        perfListener.onFirstVideoFrameRendered();
                    }
                    android.util.Size size = decodedSize;
                    if (size != null && !size.equals(renderedSize) && presentationTimeUs != Long.MAX_VALUE &&
                            presentationTimeUs >= firstSizePts) {
                        renderedSize = size;
                        LimeLog.info("PiuLink rendered " + size + " monotonicMs=" + renderTimeNanos / 1000000L);
                        perfListener.onVideoSizeRendered(size.getWidth(), size.getHeight());
                    }
                }
            }, null);
        }

        // Start the decoder
        decoder.start();

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.LOLLIPOP) {
            legacyInputBuffers = decoder.getInputBuffers();
        }
    }

    private boolean tryConfigureDecoder(MediaCodecInfo selectedDecoderInfo, MediaFormat format, boolean throwOnCodecError) {
        boolean configured = false;
        MediaCodec candidate = null;
        try {
            candidate = MediaCodec.createByCodecName(selectedDecoderInfo.getName());
            configureAndStartDecoder(candidate, format);
            videoDecoder = candidate;
            decoderReleased = false;
            LimeLog.info("Using codec " + selectedDecoderInfo.getName() + " for hardware decoding " + format.getString(MediaFormat.KEY_MIME));
            configured = true;
        } catch (IllegalArgumentException e) {
            e.printStackTrace();
            if (throwOnCodecError) {
                throw e;
            }
        } catch (IllegalStateException e) {
            e.printStackTrace();
            if (throwOnCodecError) {
                throw e;
            }
        } catch (IOException e) {
            e.printStackTrace();
            if (throwOnCodecError) {
                throw new RuntimeException(e);
            }
        } finally {
            if (!configured && candidate != null) {
                try {
                    candidate.release();
                } catch (RuntimeException ignored) {
                }
            }
        }
        return configured;
    }

    private int configureDecoderCandidate(MediaCodecInfo decoderInfo, String mimeType, boolean throwOnCodecError) {
        adaptivePlayback = MediaCodecHelper.decoderSupportsAdaptivePlayback(decoderInfo, mimeType);
        fusedIdrFrame = MediaCodecHelper.decoderSupportsFusedIdrFrame(decoderInfo, mimeType);
        maxDecodeWidth = initialWidth;
        maxDecodeHeight = initialHeight;
        liveVideoCaps = null;
        try {
            // Keep the active decoder's full capability profile for every stream, not only
            // display-preparation sessions. The in-stream resolution/FPS pickers and the
            // settings page must observe the same codec limits.
            frameRateCaps = decoderInfo.getCapabilitiesForType(mimeType).getVideoCapabilities();
        } catch (IllegalArgumentException ignored) {
            frameRateCaps = null;
        }
        boolean allowAdaptiveExpansion =
                activity.getIntent().hasExtra(com.limelight.Game.EXTRA_DISPLAY_PREPARATION);
        if (adaptivePlayback && frameRateCaps != null && allowAdaptiveExpansion) {
            MediaCodecInfo.VideoCapabilities caps = frameRateCaps;
            for (int[] size : new int[][] {{3840, 2160}, {2560, 1440}, {1920, 1080}}) {
                int w = initialWidth >= initialHeight ? size[0] : size[1];
                int h = initialWidth >= initialHeight ? size[1] : size[0];
                if (w >= initialWidth && h >= initialHeight && caps.areSizeAndRateSupported(w, h, refreshRate)) {
                    maxDecodeWidth = w;
                    maxDecodeHeight = h;
                    break;
                }
            }
            liveVideoCaps = caps;
        }

        int result = MoonBridge.rustCodec(0, 0, false, (operation, attempt) -> {
            if (operation == 1) {
                maxDecodeWidth = initialWidth;
                maxDecodeHeight = initialHeight;
                return 0;
            }
            MediaFormat format = createBaseMediaFormat(mimeType);
            boolean more = MediaCodecHelper.setDecoderLowLatencyOptions(
                    format, decoderInfo, attempt, operatingRatePolicy.isAllowed());
            boolean expanded = maxDecodeWidth != initialWidth || maxDecodeHeight != initialHeight;
            if (tryConfigureDecoder(decoderInfo, format, !expanded && !more && throwOnCodecError)) return 1;
            return more ? 2 : expanded ? 3 : 0;
        });
        if (result == 0) {
            activeDecoderInfo = decoderInfo;
            activeMimeType = mimeType;
        }
        return result;
    }

    public int initializeDecoder(boolean throwOnCodecError) {
        String mimeType;
        MediaCodecInfo selectedDecoderInfo;

        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) {
            mimeType = "video/avc";
            selectedDecoderInfo = avcDecoder;

            if (avcDecoder == null) {
                LimeLog.severe("No available AVC decoder!");
                return -1;
            }

            if (initialWidth > 4096 || initialHeight > 4096) {
                LimeLog.severe("> 4K streaming only supported on HEVC");
                return -1;
            }

            // These fixups only apply to H264 decoders
            needsSpsBitstreamFixup = MediaCodecHelper.decoderNeedsSpsBitstreamRestrictions(selectedDecoderInfo.getName());
            needsBaselineSpsHack = MediaCodecHelper.decoderNeedsBaselineSpsHack(selectedDecoderInfo.getName());
            constrainedHighProfile = MediaCodecHelper.decoderNeedsConstrainedHighProfile(selectedDecoderInfo.getName());
            isExynos4 = MediaCodecHelper.isExynos4Device();
            if (needsSpsBitstreamFixup) {
                LimeLog.info("Decoder "+selectedDecoderInfo.getName()+" needs SPS bitstream restrictions fixup");
            }
            if (needsBaselineSpsHack) {
                LimeLog.info("Decoder "+selectedDecoderInfo.getName()+" needs baseline SPS hack");
            }
            if (constrainedHighProfile) {
                LimeLog.info("Decoder "+selectedDecoderInfo.getName()+" needs constrained high profile");
            }
            if (isExynos4) {
                LimeLog.info("Decoder "+selectedDecoderInfo.getName()+" is on Exynos 4");
            }

            refFrameInvalidationActive = refFrameInvalidationAvc;
        }
        else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) {
            mimeType = "video/hevc";
            selectedDecoderInfo = hevcDecoder;

            if (hevcDecoder == null) {
                LimeLog.severe("No available HEVC decoder!");
                return -2;
            }

            refFrameInvalidationActive = refFrameInvalidationHevc;
        }
        else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) {
            mimeType = "video/av01";
            selectedDecoderInfo = av1Decoder;

            if (av1Decoder == null) {
                LimeLog.severe("No available AV1 decoder!");
                return -2;
            }

            refFrameInvalidationActive = refFrameInvalidationAv1;
        }
        else {
            // Unknown format
            LimeLog.severe("Unknown format");
            return -3;
        }

        int configuration = configureDecoderCandidate(selectedDecoderInfo, mimeType, false);
        if (configuration != 0) {
            java.util.List<MediaCodecInfo> fallbacks = MediaCodecHelper.findFallbackDecoders(mimeType, selectedDecoderInfo.getName());
            for (int i = 0; i < fallbacks.size(); i++) {
                MediaCodecInfo candidate = fallbacks.get(i);
                LimeLog.warning("Primary decoder " + selectedDecoderInfo.getName() + " failed configure(); trying fallback " + candidate.getName());
                if ("video/avc".equals(mimeType)) {
                    directSubmit = MediaCodecHelper.decoderCanDirectSubmit(candidate.getName());
                    needsSpsBitstreamFixup = MediaCodecHelper.decoderNeedsSpsBitstreamRestrictions(candidate.getName());
                    needsBaselineSpsHack = MediaCodecHelper.decoderNeedsBaselineSpsHack(candidate.getName());
                    constrainedHighProfile = MediaCodecHelper.decoderNeedsConstrainedHighProfile(candidate.getName());
                }
                boolean isLast = (i == fallbacks.size() - 1);
                configuration = configureDecoderCandidate(candidate, mimeType, isLast && throwOnCodecError);
                if (configuration == 0) {
                    selectedDecoderInfo = candidate;
                    break;
                }
            }
            if (configuration != 0) {
                if (throwOnCodecError && fallbacks.isEmpty()) {
                    return configureDecoderCandidate(selectedDecoderInfo, mimeType, true);
                }
                return configuration;
            }
        }

        renderWatchdog.reset();
        return 0;
    }

    @Override
    public int setup(int format, int width, int height, int redrawRate) {
        this.initialWidth = width;
        this.initialHeight = height;
        this.videoFormat = format;
        this.refreshRate = redrawRate;
        this.outputTransfer = -1;
        this.hasLastMinLatencyPresent = false;
        this.cachedVsyncPeriodNs = 0L;
        this.stallRecoveryCount = 0;
        this.firstFrameSubmitted = false;
        this.renderWatchdog.reset();
        this.operatingRatePolicy.reset();
        this.pendingHdrRestart = false;

        DiagnosticReport.playbackEvent("stream.android.video_format",
                "PiuLink negotiated video format=0x" + Integer.toHexString(format) +
                        ", requested decode size=" + width + "x" + height + "@" + redrawRate, format);

        return initializeDecoder(false);
    }

    // All threads that interact with the MediaCodec instance must call this function regularly!
    private boolean doCodecRecoveryIfRequired(int quiescenceFlag) {
        // NB: We cannot check 'stopping' here because we could end up bailing in a partially
        // quiesced state that will cause the quiesced threads to never wake up.
        if (codecRecoveryType.get() == CR_RECOVERY_TYPE_NONE) {
            // Common case
            return false;
        }

        // We need some sort of recovery, so quiesce all threads before starting that
        synchronized (codecRecoveryMonitor) {
            if (choreographerHandlerThread == null) {
                // If we have no choreographer thread, we can just mark that as quiesced right now.
                codecRecoveryThreadQuiescedFlags |= CR_FLAG_CHOREOGRAPHER;
            }

            codecRecoveryThreadQuiescedFlags |= quiescenceFlag;

            // This is the final thread to quiesce, so let's perform the codec recovery now.
            if (codecRecoveryThreadQuiescedFlags == CR_FLAG_ALL) {
                // Input and output buffers are invalidated by stop() and reset().
                nextInputBuffer = null;
                nextInputBufferIndex = -1;
                updateOutputQueue(0, -1, 0);
                hasLastMinLatencyPresent = false;
                cachedVsyncPeriodNs = 0L;

                boolean expectedHdrRestart = pendingHdrRestart;
                pendingHdrRestart = false;

                try {
                    int result = MoonBridge.rustCodec(1, codecRecoveryType.get(),
                            Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP, (stage, ignored) -> {
                        if (stage == 0) {
                            codecRecoveryAttempts++;
                            LimeLog.info("Codec recovery attempt: " + codecRecoveryAttempts);
                            return 0;
                        }
                        try {
                            if (stopping) {
                                return 2;
                            }
                            DiagnosticReport.playbackEvent("stream.android.decoder_recovery",
                                    "Decoder recovery step " + stage, stage);
                            if (stage >= 2 && operatingRatePolicy.onRuntimeRecovery(expectedHdrRestart)) {
                                LimeLog.warning("Disabling max operating rate for remainder of session after runtime decoder recovery (stage=" + stage + ")");
                                stripAggressiveOperatingRateFromConfiguredFormat();
                            }
                            MediaCodec activeCodec = videoDecoder;
                            if (stage < 4 && (activeCodec == null || decoderReleased)) {
                                return 1;
                            }
                            switch (stage) {
                                case 1: activeCodec.flush(); break;
                                case 2:
                                    activeCodec.stop();
                                    configureAndStartDecoder(activeCodec, configuredFormat);
                                    break;
                                case 3:
                                    activeCodec.reset();
                                    renderWatchdog.reset();
                                    configureAndStartDecoder(activeCodec, configuredFormat);
                                    break;
                                case 4:
                                    videoDecoder = null;
                                    decoderReleased = true;
                                    if (activeCodec != null) {
                                        try {
                                            activeCodec.release();
                                        } catch (RuntimeException releaseErr) {
                                        }
                                    }
                                    renderWatchdog.reset();
                                    SurfaceHolder target = renderTarget;
                                    if (stopping || target == null || target.getSurface() == null
                                            || !target.getSurface().isValid()) {
                                        return 2;
                                    }
                                    int err = initializeDecoder(false);
                                    if (err != 0 || videoDecoder == null) {
                                        if (!stopping && !reportedCrash) {
                                            reportedCrash = true;
                                            crashListener.notifyCrash(
                                                    new IllegalStateException("Decoder reset failed: " + err));
                                        }
                                        return 2;
                                    }
                                    break;
                                default: throw new AssertionError(stage);
                            }
                            return 0;
                        } catch (IllegalArgumentException e) {
                            if (stage == 1) throw e;
                            e.printStackTrace();
                            return 2;
                        } catch (IllegalStateException e) {
                            if (stage < 4) { e.printStackTrace(); return 1; }
                            if (!stopping && !reportedCrash) {
                                reportedCrash = true;
                                crashListener.notifyCrash(e);
                            }
                            return 2;
                        }
                    });
                    if (result != 0 || videoDecoder == null || decoderReleased) {
                        stopping = true;
                    }
                } finally {
                    codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
                    codecRecoveryThreadQuiescedFlags = 0;
                    codecRecoveryMonitor.notifyAll();
                }
            }
            else {
                // If we haven't quiesced all threads yet, wait to be signalled after recovery.
                // The final thread to be quiesced will handle the codec recovery.
                while (codecRecoveryType.get() != CR_RECOVERY_TYPE_NONE) {
                    try {
                        LimeLog.info("Waiting to quiesce decoder threads: "+codecRecoveryThreadQuiescedFlags);
                        codecRecoveryMonitor.wait(1000);
                    } catch (InterruptedException e) {
                        e.printStackTrace();

                        // InterruptedException clears the thread's interrupt status. Since we can't
                        // handle that here, we will re-interrupt the thread to set the interrupt
                        // status back to true.
                        Thread.currentThread().interrupt();

                        break;
                    }
                }
            }
        }

        return true;
    }

    private boolean scheduleDecoderRecovery(int exceptionKind, IllegalStateException e) {
        while (true) {
            int current = codecRecoveryType.get();
            int next = MoonBridge.rustDecoderRecovery(current, exceptionKind);
            if (next < 0) {
                throw new IllegalStateException("Unexpected codec recovery type: " + current);
            }
            if (next == current) return false;
            if (codecRecoveryType.compareAndSet(current, next)) {
                if (exceptionKind == 1) {
                    LimeLog.info(current == CR_RECOVERY_TYPE_FLUSH ?
                            "Decoder flush promoted to restart for recoverable CodecException" :
                            "Decoder requires restart for recoverable CodecException");
                } else if (exceptionKind == 2) {
                    LimeLog.info(current == CR_RECOVERY_TYPE_FLUSH ?
                            "Decoder flush promoted to reset for non-recoverable CodecException" :
                            current == CR_RECOVERY_TYPE_RESTART ?
                                    "Decoder restart promoted to reset for non-recoverable CodecException" :
                                    "Decoder requires reset for non-recoverable CodecException");
                } else {
                    LimeLog.info(current == CR_RECOVERY_TYPE_FLUSH ?
                            "Decoder flush promoted to reset for IllegalStateException" :
                            current == CR_RECOVERY_TYPE_RESTART ?
                                    "Decoder restart promoted to reset for IllegalStateException" :
                                    "Decoder requires reset for IllegalStateException");
                }
                e.printStackTrace();
                return false;
            }
        }
    }

    /**
     * Schedules a bounded decoder flush/restart/reset when decode units are arriving
     * but the codec is not producing rendered frames (e.g. wedged AV1/HEVC hardware decoder).
     * Recovery automatically triggers {@link MoonBridge#DR_NEED_IDR} on the input thread.
     */
    public boolean requestStallRecovery() {
        if (stopping || videoDecoder == null ||
                codecRecoveryAttempts >= CR_MAX_TRIES ||
                stallRecoveryCount >= MAX_STALL_RECOVERIES_PER_EPISODE) {
            return false;
        }
        int targetType;
        if (stallRecoveryCount == 0) {
            targetType = CR_RECOVERY_TYPE_FLUSH;
        } else if (stallRecoveryCount == 1) {
            targetType = CR_RECOVERY_TYPE_RESTART;
        } else {
            targetType = CR_RECOVERY_TYPE_RESET;
        }
        if (!codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_NONE, targetType)) {
            return false;
        }
        stallRecoveryCount++;
        LimeLog.warning("Video render stalled while receiving decode units; scheduling decoder recovery level=" +
                targetType + " (attempt " + stallRecoveryCount + "/" + MAX_STALL_RECOVERIES_PER_EPISODE + ")");
        return true;
    }

    // Returns true if the exception is transient
    private boolean handleDecoderException(IllegalStateException e) {
        // Eat decoder exceptions if we're in the process of stopping
        if (stopping) {
            return false;
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && e instanceof CodecException) {
            CodecException codecExc = (CodecException) e;

            if (codecExc.isTransient()) {
                // We'll let transient exceptions go
                LimeLog.warning(codecExc.getDiagnosticInfo());
                return true;
            }

            LimeLog.severe(codecExc.getDiagnosticInfo());
            if (codecRecoveryAttempts < CR_MAX_TRIES) {
                return scheduleDecoderRecovery(codecExc.isRecoverable() ? 1 : 2, e);
            }
        } else if (codecRecoveryAttempts < CR_MAX_TRIES) {
            // CodecException is an IllegalStateException, so retain the legacy branch for all
            // other failures and for Android versions without CodecException support.
            return scheduleDecoderRecovery(0, e);
        }

        // Only throw if we're not in the middle of codec recovery
        if (codecRecoveryType.get() == CR_RECOVERY_TYPE_NONE) {
            //
            // There seems to be a race condition with decoder/surface teardown causing some
            // decoders to to throw IllegalStateExceptions even before 'stopping' is set.
            // To workaround this while allowing real exceptions to propagate, we will eat the
            // first exception. If we are still receiving exceptions 3 seconds later, we will
            // throw the original exception again.
            //
            if (initialException != null) {
                // This isn't the first time we've had an exception processing video
                if (SystemClock.uptimeMillis() - initialExceptionTimestamp >= EXCEPTION_REPORT_DELAY_MS) {
                    // It's been over 3 seconds and we're still getting exceptions. Throw the original now.
                    if (!reportedCrash) {
                        reportedCrash = true;
                        crashListener.notifyCrash(initialException);
                    }
                    throw initialException;
                }
            }
            else {
                // This is the first exception we've hit
                initialException = new RendererException(this, e);
                initialExceptionTimestamp = SystemClock.uptimeMillis();
            }
        }

        // Not transient
        return false;
    }

    private void stripAggressiveOperatingRateFromConfiguredFormat() {
        if (configuredFormat == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.M ||
                !configuredFormat.containsKey(MediaFormat.KEY_OPERATING_RATE)) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            configuredFormat.removeKey(MediaFormat.KEY_OPERATING_RATE);
        } else if (activeMimeType != null && activeDecoderInfo != null) {
            MediaFormat fallback = createBaseMediaFormat(activeMimeType);
            MediaCodecHelper.setDecoderLowLatencyOptions(fallback, activeDecoderInfo, 0, false);
            configuredFormat = fallback;
        }
    }

    private void noteFrameSubmitted() {
        boolean first = !firstFrameSubmitted;
        firstFrameSubmitted = true;
        if (renderWatchdog.noteFrameSubmitted(SystemClock.elapsedRealtime())) {
            stallRecoveryCount = 0;
        }
        activeWindowVideoStats.totalFramesRendered++;
        // Lollipop has no MediaCodec.OnFrameRenderedListener. A successful
        // release to the Surface is the earliest available confirmation.
        if (first && Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            perfListener.onFirstVideoFrameRendered();
        }
    }

    @Override
    public void doFrame(long frameTimeNanos) {
        // Do nothing if we're stopping
        MediaCodec codec = videoDecoder;
        if (stopping || decoderReleased || codec == null) {
            return;
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            frameTimeNanos -= activity.getWindowManager().getDefaultDisplay().getAppVsyncOffsetNanos();
        }

        // Don't render unless a new frame is due. This prevents microstutter when streaming
        // at a frame rate that doesn't match the display (such as 60 FPS on 120 Hz).
        {
            int nextOutputBuffer = updateOutputQueue(2, -1, frameTimeNanos);
            if (nextOutputBuffer >= 0) {
                try {
                    if (renderTarget == null) {
                        codec.releaseOutputBuffer(nextOutputBuffer, false);
                        return;
                    }
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                        codec.releaseOutputBuffer(nextOutputBuffer, frameTimeNanos);
                    }
                    else {
                        codec.releaseOutputBuffer(nextOutputBuffer, true);
                    }

                    lastRenderedFrameTimeNanos = frameTimeNanos;
                    noteFrameSubmitted();
                } catch (IllegalStateException ignored) {
                    try {
                        // Try to avoid leaking the output buffer by releasing it without rendering
                        if (!stopping && !decoderReleased) {
                            codec.releaseOutputBuffer(nextOutputBuffer, false);
                        }
                    } catch (IllegalStateException e) {
                        // This will leak nextOutputBuffer, but there's really nothing else we can do
                        e.printStackTrace();
                        handleDecoderException(e);
                    }
                }
            }
        }

        // Attempt codec recovery even if we have nothing to render right now. Recovery can still
        // be required even if the codec died before giving any output.
        doCodecRecoveryIfRequired(CR_FLAG_CHOREOGRAPHER);

        // Request another callback for next frame
        Choreographer.getInstance().postFrameCallback(this);
    }

    private void startChoreographerThread() {
        if (prefs.framePacing != PreferenceConfiguration.FRAME_PACING_BALANCED) {
            // Not using Choreographer in this pacing mode
            return;
        }

        // We use a separate thread to avoid any main thread delays from delaying rendering
        choreographerHandlerThread = new HandlerThread("Video - Choreographer", Process.THREAD_PRIORITY_DEFAULT + Process.THREAD_PRIORITY_MORE_FAVORABLE);
        choreographerHandlerThread.start();

        // Start the frame callbacks
        choreographerHandler = new Handler(choreographerHandlerThread.getLooper());
        choreographerHandler.post(new Runnable() {
            @Override
            public void run() {
                Choreographer.getInstance().postFrameCallback(MediaCodecDecoderRenderer.this);
            }
        });
    }

    private void refreshDisplayVsyncPeriodIfNeeded(long nowNs) {
        if (cachedVsyncPeriodNs > 0L && (nowNs - lastDisplayRefreshQueryNs) < DISPLAY_REFRESH_QUERY_INTERVAL_NS) {
            return;
        }
        lastDisplayRefreshQueryNs = nowNs;
        float displayHz = 0f;
        try {
            if (activity != null && activity.getWindowManager() != null) {
                android.view.Display display = activity.getWindowManager().getDefaultDisplay();
                if (display != null) {
                    displayHz = display.getRefreshRate();
                }
            }
        } catch (RuntimeException ignored) {
            // Fall back to stream refresh rate below.
        }
        if (displayHz < 24f || displayHz > 480f || Float.isNaN(displayHz)) {
            displayHz = refreshRate > 0 ? (float) refreshRate : 60f;
        }
        cachedDisplayRefreshHz = displayHz;
        cachedVsyncPeriodNs = Math.round(1_000_000_000.0 / displayHz);
    }

    // Prevents two decoded frames from colliding in the same SurfaceFlinger VSync slot under
    // FRAME_PACING_MIN_LATENCY (e.g. 120 FPS with arrival/decode jitter) without adding steady-state
    // latency: normal frames pass through at nowNs, while closely-spaced bursts are spaced by
    // 0.85 * vsyncPeriodNs and clamped to at most 1 VSync ahead of nowNs so any lead self-heals.
    private long computeMinLatencyPresentTimeNs(long nowNs) {
        refreshDisplayVsyncPeriodIfNeeded(nowNs);
        long vsyncPeriodNs = cachedVsyncPeriodNs;
        if (vsyncPeriodNs <= 0L || !hasLastMinLatencyPresent || refreshRate > cachedDisplayRefreshHz + 1.0f) {
            lastMinLatencyPresentNs = nowNs;
            hasLastMinLatencyPresent = true;
            return nowNs;
        }

        long minSpacingNs = (vsyncPeriodNs * 85L) / 100L;
        long elapsedNs = nowNs - lastMinLatencyPresentNs;
        long targetNs = nowNs;
        if (elapsedNs < minSpacingNs) {
            long deferredNs = lastMinLatencyPresentNs + minSpacingNs;
            long maxLeadNs = nowNs + vsyncPeriodNs;
            targetNs = (deferredNs - maxLeadNs <= 0L) ? deferredNs : maxLeadNs;
        }
        lastMinLatencyPresentNs = targetNs;
        return targetNs;
    }

    private void startRendererThread()
    {
        rendererThread = new Thread() {
            @Override
            public void run() {
                BufferInfo info = new BufferInfo();
                while (!stopping) {
                    MediaCodec codec = videoDecoder;
                    if (codec == null || decoderReleased) {
                        if (codecRecoveryType.get() != CR_RECOVERY_TYPE_NONE) {
                            doCodecRecoveryIfRequired(CR_FLAG_RENDER_THREAD);
                            continue;
                        }
                        break;
                    }
                    try {
                        // Try to output a frame
                        int outIndex = codec.dequeueOutputBuffer(info, 50000);
                        if (outIndex >= 0) {
                            if (renderTarget == null) {
                                codec.releaseOutputBuffer(outIndex, false);
                                continue;
                            }
                            long presentationTimeUs = info.presentationTimeUs;
                            if (nextOutputSize != null && !nextOutputSize.equals(decodedSize)) {
                                firstSizePts = presentationTimeUs;
                                decodedSize = nextOutputSize;
                            }
                            int lastIndex = outIndex;

                            numFramesOut++;

                            // Render the latest frame now if frame pacing isn't in balanced mode
                            if (prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY) {
                                int nextIndex;
                                do {
                                    nextIndex = codec.dequeueOutputBuffer(info, 0);
                                    if (nextIndex >= 0) {
                                        codec.releaseOutputBuffer(lastIndex, false);
                                        lastIndex = nextIndex;
                                        presentationTimeUs = info.presentationTimeUs;
                                        numFramesOut++;
                                    } else if (nextIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                                        readOutputSize();
                                    }
                                } while (nextIndex >= 0 && !stopping && !decoderReleased);

                                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                                    codec.releaseOutputBuffer(lastIndex, computeMinLatencyPresentTimeNs(System.nanoTime()));
                                } else {
                                    codec.releaseOutputBuffer(lastIndex, true);
                                }

                                noteFrameSubmitted();
                            }
                            else if (prefs.framePacing != PreferenceConfiguration.FRAME_PACING_BALANCED) {
                                long result = MoonBridge.rustPresentLatest(codec, info, lastIndex, true);
                                numFramesOut += (int)(result >>> 32) - 1;
                                presentationTimeUs = info.presentationTimeUs;
                                if ((int)result == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) readOutputSize();

                                noteFrameSubmitted();
                            }
                            else {
                                int displaced = updateOutputQueue(1, lastIndex, 0);
                                if (displaced >= 0) codec.releaseOutputBuffer(displaced, false);
                            }

                            // Add delta time to the totals (excluding probable outliers)
                            long delta = SystemClock.uptimeMillis() - (presentationTimeUs / 1000);
                            if (delta >= 0 && delta < 1000) {
                                activeWindowVideoStats.decoderTimeMs += delta;
                                activeWindowVideoStats.totalTimeMs += delta;
                            }
                        } else {
                            switch (outIndex) {
                                case MediaCodec.INFO_TRY_AGAIN_LATER:
                                    break;
                                case MediaCodec.INFO_OUTPUT_FORMAT_CHANGED:
                                    readOutputSize();
                                    break;
                                default:
                                    break;
                            }
                        }
                    } catch (IllegalStateException e) {
                        handleDecoderException(e);
                    } finally {
                        doCodecRecoveryIfRequired(CR_FLAG_RENDER_THREAD);
                    }
                }
            }
        };
        rendererThread.setName("Video - Renderer (MediaCodec)");
        rendererThread.setPriority(Thread.NORM_PRIORITY + 2);
        rendererThread.start();
    }

    private boolean fetchNextInputBuffer() {
        long startTime;
        boolean codecRecovered;

        if (nextInputBuffer != null) {
            // We already have an input buffer
            return true;
        }

        startTime = SystemClock.uptimeMillis();

        try {
            nextInputBufferIndex = MoonBridge.rustCodec(2, nextInputBufferIndex, false, (op, index) -> {
                MediaCodec codec = videoDecoder;
                switch (op) {
                    case 0: return (stopping || decoderReleased || codec == null) ? 1 : 0;
                    case 1:
                        if (stopping || decoderReleased || codec == null) return -1;
                        return codec.dequeueInputBuffer(10000);
                    case 2:
                        if (stopping || decoderReleased || codec == null) return 0;
                        nextInputBufferIndex = index;
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                            nextInputBuffer = codec.getInputBuffer(index);
                        } else {
                            nextInputBuffer = legacyInputBuffers[index];
                            nextInputBuffer.clear();
                        }
                        return nextInputBuffer == null ? 0 : 1;
                    default: throw new AssertionError(op);
                }
            });
        } catch (IllegalStateException e) {
            handleDecoderException(e);
            return false;
        } finally {
            codecRecovered = doCodecRecoveryIfRequired(CR_FLAG_INPUT_THREAD);
        }

        // If codec recovery is required, always return false to ensure the caller will request
        // an IDR frame to complete the codec recovery.
        if (codecRecovered) {
            return false;
        }

        int deltaMs = (int)(SystemClock.uptimeMillis() - startTime);

        if (deltaMs >= 20) {
            LimeLog.warning("Dequeue input buffer ran long: " + deltaMs + " ms");
        }

        if (nextInputBuffer == null) {
            // We've been hung for 5 seconds and no other exception was reported,
            // so generate a decoder hung exception
            if (deltaMs >= 5000 && initialException == null) {
                DecoderHungException decoderHungException = new DecoderHungException(deltaMs);
                if (!reportedCrash) {
                    reportedCrash = true;
                    crashListener.notifyCrash(decoderHungException);
                }
                throw new RendererException(this, decoderHungException);
            }

            return false;
        }

        return true;
    }

    @Override
    public void start() {
        startRendererThread();
        startChoreographerThread();
    }

    // !!! May be called even if setup()/start() fails !!!
    public void prepareForStop() {
        // Let the decoding code know to ignore codec exceptions now
        stopping = true;

        // Halt the rendering thread
        if (rendererThread != null) {
            rendererThread.interrupt();
        }

        // Stop any active codec recovery operations
        synchronized (codecRecoveryMonitor) {
            codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
            codecRecoveryMonitor.notifyAll();
        }

        // Post a quit message to the Choreographer looper (if we have one)
        if (choreographerHandler != null) {
            choreographerHandler.post(new Runnable() {
                @Override
                public void run() {
                    // Don't allow any further messages to be queued
                    choreographerHandlerThread.quit();

                    // Deregister the frame callback (if registered)
                    Choreographer.getInstance().removeFrameCallback(MediaCodecDecoderRenderer.this);
                }
            });
        }
    }

    @Override
    public void stop() {
        // May be called already, but we'll call it now to be safe
        prepareForStop();

        // Wait for the Choreographer looper to shut down (if we have one)
        if (choreographerHandlerThread != null) {
            try {
                choreographerHandlerThread.join(1500);
            } catch (InterruptedException e) {
                e.printStackTrace();

                // InterruptedException clears the thread's interrupt status. Since we can't
                // handle that here, we will re-interrupt the thread to set the interrupt
                // status back to true.
                Thread.currentThread().interrupt();
            }
        }

        // Wait for the renderer thread to shut down (bounded to prevent ANR)
        try {
            if (rendererThread != null) {
                rendererThread.join(1500);
                if (rendererThread.isAlive()) {
                    LimeLog.warning("Renderer thread did not exit within 1500ms; interrupting");
                    rendererThread.interrupt();
                }
            }
        } catch (InterruptedException e) {
            e.printStackTrace();

            // InterruptedException clears the thread's interrupt status. Since we can't
            // handle that here, we will re-interrupt the thread to set the interrupt
            // status back to true.
            Thread.currentThread().interrupt();
        }
    }

    @Override
    public void cleanup() {
        stop();
        MediaCodec toRelease;
        synchronized (codecRecoveryMonitor) {
            stopping = true;
            decoderReleased = true;
            toRelease = videoDecoder;
            videoDecoder = null;
            nextInputBuffer = null;
            nextInputBufferIndex = -1;
            codecRecoveryType.set(CR_RECOVERY_TYPE_NONE);
            codecRecoveryMonitor.notifyAll();
        }
        if (toRelease != null) {
            try {
                toRelease.release();
            } catch (RuntimeException ignored) {
            }
        }
    }

    @Override
    public void setHdrMode(boolean enabled, byte[] hdrMetadata) {
        // HDR metadata is only supported in Android 7.0 and later, so don't bother
        // restarting the codec on anything earlier than that.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            if (currentHdrMetadata != null && (!enabled || hdrMetadata == null)) {
                currentHdrMetadata = null;
            }
            else if (enabled && hdrMetadata != null && !Arrays.equals(currentHdrMetadata, hdrMetadata)) {
                currentHdrMetadata = hdrMetadata;
            }
            else {
                // Nothing to do
                return;
            }

            // If we reach this point, we need to restart the MediaCodec instance to
            // pick up the HDR metadata change. This will happen on the next input
            // or output buffer.

            // HACK: Reset codec recovery attempt counter, since this is an expected "recovery"
            codecRecoveryAttempts = 0;
            pendingHdrRestart = true;

            // Promote None/Flush to Restart and leave Reset alone
            if (!codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_NONE, CR_RECOVERY_TYPE_RESTART)) {
                codecRecoveryType.compareAndSet(CR_RECOVERY_TYPE_FLUSH, CR_RECOVERY_TYPE_RESTART);
            }
        }
    }

    private boolean queueNextInputBuffer(long timestampUs, int codecFlags) {
        boolean codecRecovered;

        try {
            if (MoonBridge.rustCodec(3, 0, false, (op, ignored) -> {
                switch (op) {
                    case 0:
                        MediaCodec codec = videoDecoder;
                        if (stopping || decoderReleased || codec == null) return 2;
                        try {
                            codec.queueInputBuffer(nextInputBufferIndex, 0, nextInputBuffer.position(), timestampUs, codecFlags);
                            return 0;
                        } catch (IllegalStateException e) { return handleDecoderException(e) ? 1 : 2; }
                    case 1: nextInputBufferIndex = -1; nextInputBuffer = null; return 0;
                    case 2: nextInputBuffer.clear(); return 0;
                    default: throw new AssertionError(op);
                }
            }) != 1) return false;
        } finally {
            codecRecovered = doCodecRecoveryIfRequired(CR_FLAG_INPUT_THREAD);
        }

        // If codec recovery is required, always return false to ensure the caller will request
        // an IDR frame to complete the codec recovery.
        if (codecRecovered) {
            return false;
        }

        // Fetch a new input buffer now while we have some time between frames
        // to have it ready immediately when the next frame arrives.
        //
        // We must propagate the return value here in order to properly handle
        // codec recovery happening in fetchNextInputBuffer(). If we don't, we'll
        // never get an IDR frame to complete the recovery process.
        return fetchNextInputBuffer();
    }

    @SuppressWarnings("deprecation")
    @Override
    public int submitDecodeUnit(byte[] decodeUnitData, int decodeUnitLength, int decodeUnitType,
                                int frameNumber, int frameType, char frameHostProcessingLatency,
                                long receiveTimeMs, long enqueueTimeMs) {
        if (stopping) {
            // Don't bother if we're stopping
            return MoonBridge.DR_OK;
        }

        lastDecodeUnitAtMs = SystemClock.elapsedRealtime();

        if (lastFrameNumber == 0) {
            activeWindowVideoStats.measurementStartTimestamp = SystemClock.uptimeMillis();
            LimeLog.info("PiuLink first decode unit receivedMs=" + receiveTimeMs +
                    " enqueuedMs=" + enqueueTimeMs + " submitMs=" + System.nanoTime() / 1000000L);
        } else if (frameNumber != lastFrameNumber && frameNumber != lastFrameNumber + 1) {
            // We can receive the same "frame" multiple times if it's an IDR frame.
            // In that case, each frame start NALU is submitted independently.
            activeWindowVideoStats.framesLost += frameNumber - lastFrameNumber - 1;
            activeWindowVideoStats.totalFrames += frameNumber - lastFrameNumber - 1;
            activeWindowVideoStats.frameLossEvents++;
        }

        // Reset CSD data for each IDR frame
        if (lastFrameNumber != frameNumber && frameType == MoonBridge.FRAME_TYPE_IDR) {
            vpsBuffers.clear();
            spsBuffers.clear();
            ppsBuffers.clear();
        }

        lastFrameNumber = frameNumber;

        // Flip stats windows roughly every second
        if (SystemClock.uptimeMillis() >= activeWindowVideoStats.measurementStartTimestamp + 1000) {
            VideoStats lastTwo = new VideoStats();
            lastTwo.add(lastWindowVideoStats);
            lastTwo.add(activeWindowVideoStats);
            recentReceivedVideoKbps = Math.max(0, Math.round(lastTwo.getReceivedVideoMbps() * 1000));
            recentVideoSampleAtMs = SystemClock.elapsedRealtime();
            long rttInfo = MoonBridge.getEstimatedRttInfo();
            if (prefs.autoBitrate)
                perfListener.onVideoThroughputSample(Math.round(activeWindowVideoStats.getReceivedVideoMbps() * 1000),
                        activeWindowVideoStats.framesLost, activeWindowVideoStats.totalFrames,
                        (int)(rttInfo >> 32), recentVideoSampleAtMs);
            if (prefs.enablePerfOverlay) {
                VideoStatsFps fps = lastTwo.getFps();
                float receivedVideoMbps = lastTwo.getReceivedVideoMbps();
                String decoder;

                if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) {
                    decoder = avcDecoder.getName();
                } else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) {
                    decoder = hevcDecoder.getName();
                } else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) {
                    decoder = av1Decoder.getName();
                } else {
                    decoder = "(unknown)";
                }

                float decodeTimeMs = (float)lastTwo.decoderTimeMs / Math.max(1, lastTwo.totalFramesReceived);
                float lossPercent = lastTwo.totalFrames > 0
                        ? (float) lastTwo.framesLost / lastTwo.totalFrames * 100 : 0;
                List<PerformanceOverlayData.Row> perfRows = new ArrayList<>();
                perfRows.add(new PerformanceOverlayData.Row(
                        context.getString(R.string.perf_row_video),
                        (decodedSize == null ? initialWidth : decodedSize.getWidth())
                                + "×" + (decodedSize == null ? initialHeight : decodedSize.getHeight()),
                        context.getString(R.string.perf_video_detail,
                                refreshRate, fps.receivedFps, fps.renderedFps)));
                perfRows.add(new PerformanceOverlayData.Row(
                        context.getString(R.string.perf_row_transport),
                        context.getString(R.string.perf_transport_value, receivedVideoMbps),
                        context.getString(R.string.perf_transport_detail,
                                lossPercent, (int)(rttInfo >> 32), (int)rttInfo)));

                List<String> decodeParts = new ArrayList<>();
                if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0) {
                    decodeParts.add("10-bit");
                }
                int transfer = outputTransfer;
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                    if (transfer == MediaFormat.COLOR_TRANSFER_ST2084) {
                        decodeParts.add("HDR PQ");
                    } else if (transfer == MediaFormat.COLOR_TRANSFER_HLG) {
                        decodeParts.add("HDR HLG");
                    } else if (transfer == MediaFormat.COLOR_TRANSFER_SDR_VIDEO) {
                        decodeParts.add("SDR");
                    }
                }
                decodeParts.add(context.getString(R.string.perf_compact_decode, decodeTimeMs));
                if (lastTwo.framesWithHostProcessingLatency > 0) {
                    decodeParts.add(context.getString(R.string.perf_compact_host_latency,
                            (float)lastTwo.totalHostProcessingLatency / 10 /
                                    lastTwo.framesWithHostProcessingLatency));
                }
                perfRows.add(new PerformanceOverlayData.Row(
                        context.getString(R.string.perf_row_decode), decoder,
                        String.join(" · ", decodeParts)));
                String metrics = String.format(java.util.Locale.ROOT,
                        "java rx_fps=%.1f render_fps=%.1f rx_mbps=%.2f decode_ms=%.1f loss_pct=%.2f rtt_ms=%d",
                        (double) fps.receivedFps, (double) fps.renderedFps, receivedVideoMbps,
                        decodeTimeMs, lossPercent, (int) (rttInfo >> 32));
                perfListener.onPerfUpdate(new PerformanceOverlayData(perfRows, metrics));
            }

            globalVideoStats.add(activeWindowVideoStats);
            lastWindowVideoStats.copy(activeWindowVideoStats);
            activeWindowVideoStats.clear();
            activeWindowVideoStats.measurementStartTimestamp = SystemClock.uptimeMillis();
        }

        boolean csdSubmittedForThisFrame = false;

        // IDR frames require special handling for CSD buffer submission
        if (frameType == MoonBridge.FRAME_TYPE_IDR) {
            if (decodeUnitType == MoonBridge.BUFFER_TYPE_VPS) {
                numVpsIn++;

                // Batch this to submit together with other CSD per AOSP docs
                byte[] naluBuffer = new byte[decodeUnitLength];
                System.arraycopy(decodeUnitData, 0, naluBuffer, 0, decodeUnitLength);
                vpsBuffers.add(naluBuffer);
                return MoonBridge.DR_OK;
            }
            // Only the HEVC SPS hits this path (H.264 is handled above)
            else if (decodeUnitType == MoonBridge.BUFFER_TYPE_SPS) {
                numSpsIn++;

                // Batch this to submit together with other CSD per AOSP docs
                byte[] naluBuffer = new byte[decodeUnitLength];
                System.arraycopy(decodeUnitData, 0, naluBuffer, 0, decodeUnitLength);
                spsBuffers.add(naluBuffer);
                return MoonBridge.DR_OK;
            }
            else if (decodeUnitType == MoonBridge.BUFFER_TYPE_PPS) {
                numPpsIn++;

                // Batch this to submit together with other CSD per AOSP docs
                byte[] naluBuffer = new byte[decodeUnitLength];
                System.arraycopy(decodeUnitData, 0, naluBuffer, 0, decodeUnitLength);
                ppsBuffers.add(naluBuffer);
                return MoonBridge.DR_OK;
            }
            else if ((videoFormat & (MoonBridge.VIDEO_FORMAT_MASK_H264 | MoonBridge.VIDEO_FORMAT_MASK_H265)) != 0) {
                // If this is the first CSD blob or we aren't supporting fused IDR frames, we will
                // submit the CSD blob in a separate input buffer for each IDR frame.
                if (!submittedCsd || !fusedIdrFrame) {
                    if (!fetchNextInputBuffer()) {
                        return MoonBridge.DR_NEED_IDR;
                    }

                    // Submit all CSD when we receive the first non-CSD blob in an IDR frame
                    for (byte[] vpsBuffer : vpsBuffers) {
                        nextInputBuffer.put(vpsBuffer);
                    }
                    for (byte[] spsBuffer : spsBuffers) {
                        nextInputBuffer.put(spsBuffer);
                    }
                    for (byte[] ppsBuffer : ppsBuffers) {
                        nextInputBuffer.put(ppsBuffer);
                    }

                    if (!queueNextInputBuffer(0, MediaCodec.BUFFER_FLAG_CODEC_CONFIG)) {
                        return MoonBridge.DR_NEED_IDR;
                    }

                    // Remember that we already submitted CSD for this frame, so we don't do it
                    // again in the fused IDR case below.
                    csdSubmittedForThisFrame = true;

                    // Remember that we submitted CSD globally for this MediaCodec instance
                    submittedCsd = true;
                }
            }
        }

        if (frameHostProcessingLatency != 0) {
            if (activeWindowVideoStats.minHostProcessingLatency != 0) {
                activeWindowVideoStats.minHostProcessingLatency = (char) Math.min(activeWindowVideoStats.minHostProcessingLatency, frameHostProcessingLatency);
            } else {
                activeWindowVideoStats.minHostProcessingLatency = frameHostProcessingLatency;
            }
            activeWindowVideoStats.framesWithHostProcessingLatency += 1;
        }
        activeWindowVideoStats.maxHostProcessingLatency = (char) Math.max(activeWindowVideoStats.maxHostProcessingLatency, frameHostProcessingLatency);
        activeWindowVideoStats.totalHostProcessingLatency += frameHostProcessingLatency;

        activeWindowVideoStats.totalFramesReceived++;
        activeWindowVideoStats.videoBytesReceived += decodeUnitLength;
        activeWindowVideoStats.totalFrames++;

        // Count time from first packet received to enqueue time as receive time
        // We will count DU queue time as part of decoding, because it is directly
        // caused by a slow decoder.
        activeWindowVideoStats.totalTimeMs += enqueueTimeMs - receiveTimeMs;

        if (!fetchNextInputBuffer()) {
            return MoonBridge.DR_NEED_IDR;
        }

        int codecFlags = 0;

        if (frameType == MoonBridge.FRAME_TYPE_IDR) {
            codecFlags |= MediaCodec.BUFFER_FLAG_SYNC_FRAME;

            // If we are using fused IDR frames, submit the CSD with each IDR frame
            if (fusedIdrFrame && !csdSubmittedForThisFrame) {
                for (byte[] vpsBuffer : vpsBuffers) {
                    nextInputBuffer.put(vpsBuffer);
                }
                for (byte[] spsBuffer : spsBuffers) {
                    nextInputBuffer.put(spsBuffer);
                }
                for (byte[] ppsBuffer : ppsBuffers) {
                    nextInputBuffer.put(ppsBuffer);
                }
            }
        }

        long timestampUs = enqueueTimeMs * 1000;
        if (timestampUs <= lastTimestampUs) {
            // We can't submit multiple buffers with the same timestamp
            // so bump it up by one before queuing
            timestampUs = lastTimestampUs + 1;
        }
        lastTimestampUs = timestampUs;

        numFramesIn++;

        if (decodeUnitLength > nextInputBuffer.limit() - nextInputBuffer.position()) {
            IllegalArgumentException exception = new IllegalArgumentException(
                    "Decode unit length "+decodeUnitLength+" too large for input buffer "+nextInputBuffer.limit());
            if (!reportedCrash) {
                reportedCrash = true;
                crashListener.notifyCrash(exception);
            }
            throw new RendererException(this, exception);
        }

        // Copy data from our buffer list into the input buffer
        nextInputBuffer.put(decodeUnitData, 0, decodeUnitLength);

        if (!queueNextInputBuffer(timestampUs, codecFlags)) {
            return MoonBridge.DR_NEED_IDR;
        }

        return MoonBridge.DR_OK;
    }

    @Override
    public int getCapabilities() {
        int capabilities = 0;

        // Request the optimal number of slices per frame for this decoder
        capabilities |= MoonBridge.CAPABILITY_SLICES_PER_FRAME(optimalSlicesPerFrame);

        // Enable reference frame invalidation on supported hardware
        if (refFrameInvalidationAvc) {
            capabilities |= MoonBridge.CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC;
        }
        if (refFrameInvalidationHevc) {
            capabilities |= MoonBridge.CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC;
        }
        if (refFrameInvalidationAv1) {
            capabilities |= MoonBridge.CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1;
        }

        // Enable direct submit on supported hardware
        if (directSubmit) {
            capabilities |= MoonBridge.CAPABILITY_DIRECT_SUBMIT;
        }

        return capabilities;
    }

    public int getAverageEndToEndLatency() {
        if (globalVideoStats.totalFramesReceived == 0) {
            return 0;
        }
        return (int)(globalVideoStats.totalTimeMs / globalVideoStats.totalFramesReceived);
    }

    public int getAverageDecoderLatency() {
        if (globalVideoStats.totalFramesReceived == 0) {
            return 0;
        }
        return (int)(globalVideoStats.decoderTimeMs / globalVideoStats.totalFramesReceived);
    }

    public long getLastDecodeUnitAgeMs() {
        long last = lastDecodeUnitAtMs;
        return last == 0 ? -1 : Math.max(0, SystemClock.elapsedRealtime() - last);
    }

    public long getLastRenderedFrameAgeMs() {
        return renderWatchdog.getEffectiveRenderAgeMs(SystemClock.elapsedRealtime());
    }

    public long getLastSubmittedFrameAgeMs() {
        return renderWatchdog.getLastSubmittedFrameAgeMs(SystemClock.elapsedRealtime());
    }

    public boolean isRenderCallbackObserved() {
        return renderWatchdog.isRenderCallbackObserved();
    }

    static class DecoderHungException extends RuntimeException {
        private int hangTimeMs;

        DecoderHungException(int hangTimeMs) {
            this.hangTimeMs = hangTimeMs;
        }

        public String toString() {
            String str = "";

            str += "Hang time: "+hangTimeMs+" ms"+ RendererException.DELIMITER;
            str += super.toString();

            return str;
        }
    }

    static class RendererException extends RuntimeException {
        private static final long serialVersionUID = 8985937536997012406L;
        protected static final String DELIMITER = BuildConfig.DEBUG ? "\n" : " | ";

        private String text;

        RendererException(MediaCodecDecoderRenderer renderer, Exception e) {
            this.text = generateText(renderer, e);
        }

        public String toString() {
            return text;
        }

        private String generateText(MediaCodecDecoderRenderer renderer, Exception originalException) {
            String str;

            if (renderer.numVpsIn == 0 && renderer.numSpsIn == 0 && renderer.numPpsIn == 0) {
                str = "PreSPSError";
            }
            else if (renderer.numSpsIn > 0 && renderer.numPpsIn == 0) {
                str = "PrePPSError";
            }
            else if (renderer.numPpsIn > 0 && renderer.numFramesIn == 0) {
                str = "PreIFrameError";
            }
            else if (renderer.numFramesIn > 0 && renderer.outputFormat == null) {
                str = "PreOutputConfigError";
            }
            else if (renderer.outputFormat != null && renderer.numFramesOut == 0) {
                str = "PreOutputError";
            }
            else if (renderer.numFramesOut <= renderer.refreshRate * 30) {
                str = "EarlyOutputError";
            }
            else {
                str = "ErrorWhileStreaming";
            }

            str += "Format: "+String.format("%x", renderer.videoFormat)+DELIMITER;
            str += "AVC Decoder: "+((renderer.avcDecoder != null) ? renderer.avcDecoder.getName():"(none)")+DELIMITER;
            str += "HEVC Decoder: "+((renderer.hevcDecoder != null) ? renderer.hevcDecoder.getName():"(none)")+DELIMITER;
            str += "AV1 Decoder: "+((renderer.av1Decoder != null) ? renderer.av1Decoder.getName():"(none)")+DELIMITER;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && renderer.avcDecoder != null) {
                Range<Integer> avcWidthRange = renderer.avcDecoder.getCapabilitiesForType("video/avc").getVideoCapabilities().getSupportedWidths();
                str += "AVC supported width range: "+avcWidthRange+DELIMITER;
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                    try {
                        Range<Double> avcFpsRange = renderer.avcDecoder.getCapabilitiesForType("video/avc").getVideoCapabilities().getAchievableFrameRatesFor(renderer.initialWidth, renderer.initialHeight);
                        str += "AVC achievable FPS range: "+avcFpsRange+DELIMITER;
                    } catch (IllegalArgumentException e) {
                        str += "AVC achievable FPS range: UNSUPPORTED!"+DELIMITER;
                    }
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && renderer.hevcDecoder != null) {
                Range<Integer> hevcWidthRange = renderer.hevcDecoder.getCapabilitiesForType("video/hevc").getVideoCapabilities().getSupportedWidths();
                str += "HEVC supported width range: "+hevcWidthRange+DELIMITER;
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                    try {
                        Range<Double> hevcFpsRange = renderer.hevcDecoder.getCapabilitiesForType("video/hevc").getVideoCapabilities().getAchievableFrameRatesFor(renderer.initialWidth, renderer.initialHeight);
                        str += "HEVC achievable FPS range: " + hevcFpsRange + DELIMITER;
                    } catch (IllegalArgumentException e) {
                        str += "HEVC achievable FPS range: UNSUPPORTED!"+DELIMITER;
                    }
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && renderer.av1Decoder != null) {
                Range<Integer> av1WidthRange = renderer.av1Decoder.getCapabilitiesForType("video/av01").getVideoCapabilities().getSupportedWidths();
                str += "AV1 supported width range: "+av1WidthRange+DELIMITER;
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                    try {
                        Range<Double> av1FpsRange = renderer.av1Decoder.getCapabilitiesForType("video/av01").getVideoCapabilities().getAchievableFrameRatesFor(renderer.initialWidth, renderer.initialHeight);
                        str += "AV1 achievable FPS range: " + av1FpsRange + DELIMITER;
                    } catch (IllegalArgumentException e) {
                        str += "AV1 achievable FPS range: UNSUPPORTED!"+DELIMITER;
                    }
                }
            }
            str += "Configured format: "+renderer.configuredFormat+DELIMITER;
            str += "Input format: "+renderer.inputFormat+DELIMITER;
            str += "Output format: "+renderer.outputFormat+DELIMITER;
            str += "Adaptive playback: "+renderer.adaptivePlayback+DELIMITER;
            str += "GL Renderer: "+renderer.glRenderer+DELIMITER;
            //str += "Build fingerprint: "+Build.FINGERPRINT+DELIMITER;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                str += "SOC: "+Build.SOC_MANUFACTURER+" - "+Build.SOC_MODEL+DELIMITER;
                str += "Performance class: "+Build.VERSION.MEDIA_PERFORMANCE_CLASS+DELIMITER;
                /*str += "Vendor params: ";
                List<String> params = renderer.videoDecoder.getSupportedVendorParameters();
                if (params.isEmpty()) {
                    str += "NONE";
                }
                else {
                    for (String param : params) {
                        str += param + " ";
                    }
                }
                str += DELIMITER;*/
            }
            str += "Consecutive crashes: "+renderer.consecutiveCrashCount+DELIMITER;
            str += "RFI active: "+renderer.refFrameInvalidationActive+DELIMITER;
            str += "Using modern SPS patching: "+(Build.VERSION.SDK_INT >= Build.VERSION_CODES.O)+DELIMITER;
            str += "Fused IDR frames: "+renderer.fusedIdrFrame+DELIMITER;
            str += "Video dimensions: "+renderer.initialWidth+"x"+renderer.initialHeight+DELIMITER;
            str += "FPS target: "+renderer.refreshRate+DELIMITER;
            str += "Bitrate: "+renderer.prefs.bitrate+" Kbps"+DELIMITER;
            str += "CSD stats: "+renderer.numVpsIn+", "+renderer.numSpsIn+", "+renderer.numPpsIn+DELIMITER;
            str += "Frames in-out: "+renderer.numFramesIn+", "+renderer.numFramesOut+DELIMITER;
            str += "Total frames received: "+renderer.globalVideoStats.totalFramesReceived+DELIMITER;
            str += "Total frames rendered: "+renderer.globalVideoStats.totalFramesRendered+DELIMITER;
            str += "Frame losses: "+renderer.globalVideoStats.framesLost+" in "+renderer.globalVideoStats.frameLossEvents+" loss events"+DELIMITER;
            str += "Average end-to-end client latency: "+renderer.getAverageEndToEndLatency()+"ms"+DELIMITER;
            str += "Average hardware decoder latency: "+renderer.getAverageDecoderLatency()+"ms"+DELIMITER;
            str += "Frame pacing mode: "+renderer.prefs.framePacing+DELIMITER;

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                if (originalException instanceof CodecException) {
                    CodecException ce = (CodecException) originalException;

                    str += "Diagnostic Info: "+ce.getDiagnosticInfo()+DELIMITER;
                    str += "Recoverable: "+ce.isRecoverable()+DELIMITER;
                    str += "Transient: "+ce.isTransient()+DELIMITER;

                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                        str += "Codec Error Code: "+ce.getErrorCode()+DELIMITER;
                    }
                }
            }

            str += originalException.toString();

            return str;
        }
    }
}
