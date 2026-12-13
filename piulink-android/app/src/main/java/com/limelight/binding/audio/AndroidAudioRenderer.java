package com.limelight.binding.audio;

import android.content.Context;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.media.audiofx.AudioEffect;
import android.os.Build;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.jni.MoonBridge;

public class AndroidAudioRenderer implements AudioRenderer {

    private static final long RECOVER_BACKOFF_MIN_MS = 250L;
    private static final long RECOVER_BACKOFF_MAX_MS = 2_000L;

    private final Context context;
    private final boolean enableAudioFx;

    private AudioTrack track;
    private java.nio.ByteBuffer legacyWriteBuffer;
    private int configuredChannelConfig;
    private int configuredSampleRate;
    private int configuredBytesPerFrame;
    private boolean started;
    private boolean cleanedUp;
    private long nextRecoverAtMs;
    private long recoverBackoffMs = RECOVER_BACKOFF_MIN_MS;

    public AndroidAudioRenderer(Context context, boolean enableAudioFx) {
        this.context = context;
        this.enableAudioFx = enableAudioFx;
    }

    private AudioTrack createAudioTrack(int channelConfig, int sampleRate, int bufferSize, boolean lowLatency) {
        AudioAttributes.Builder attributesBuilder = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_GAME);
        AudioFormat format = new AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(sampleRate)
                .setChannelMask(channelConfig)
                .build();

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            // Use FLAG_LOW_LATENCY on L through N
            if (lowLatency) {
                attributesBuilder.setFlags(AudioAttributes.FLAG_LOW_LATENCY);
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            AudioTrack.Builder trackBuilder = new AudioTrack.Builder()
                    .setAudioFormat(format)
                    .setAudioAttributes(attributesBuilder.build())
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .setBufferSizeInBytes(bufferSize);

            // Use PERFORMANCE_MODE_LOW_LATENCY on O and later
            if (lowLatency) {
                trackBuilder.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY);
            }

            return trackBuilder.build();
        }
        else {
            return new AudioTrack(attributesBuilder.build(),
                    format,
                    bufferSize,
                    AudioTrack.MODE_STREAM,
                    AudioManager.AUDIO_SESSION_ID_GENERATE);
        }
    }

    @Override
    public int setup(MoonBridge.AudioConfiguration audioConfiguration, int sampleRate, int samplesPerFrame) {
        int channelConfig;
        int bytesPerFrame;

        switch (audioConfiguration.channelCount)
        {
            case 2:
                channelConfig = AudioFormat.CHANNEL_OUT_STEREO;
                break;
            case 4:
                channelConfig = AudioFormat.CHANNEL_OUT_QUAD;
                break;
            case 6:
                channelConfig = AudioFormat.CHANNEL_OUT_5POINT1;
                break;
            case 8:
                // AudioFormat.CHANNEL_OUT_7POINT1_SURROUND isn't available until Android 6.0,
                // yet the CHANNEL_OUT_SIDE_LEFT and CHANNEL_OUT_SIDE_RIGHT constants were added
                // in 5.0, so just hardcode the constant so we can work on Lollipop.
                channelConfig = 0x000018fc; // AudioFormat.CHANNEL_OUT_7POINT1_SURROUND
                break;
            default:
                LimeLog.severe("Decoder returned unhandled channel count");
                return -1;
        }

        LimeLog.info("Audio channel config: "+String.format("0x%X", channelConfig));

        bytesPerFrame = audioConfiguration.channelCount * samplesPerFrame * 2;
        configuredChannelConfig = channelConfig;
        configuredSampleRate = sampleRate;
        configuredBytesPerFrame = bytesPerFrame;
        cleanedUp = false;
        nextRecoverAtMs = 0L;
        recoverBackoffMs = RECOVER_BACKOFF_MIN_MS;

        if (!openAudioTrack()) {
            // Couldn't create any audio track for playback
            return -2;
        }

        return 0;
    }

    private boolean openAudioTrack() {
        int channelConfig = configuredChannelConfig;
        int sampleRate = configuredSampleRate;
        int bytesPerFrame = configuredBytesPerFrame;
        if (channelConfig == 0 || sampleRate <= 0 || bytesPerFrame <= 0) {
            return false;
        }

        // We're not supposed to request less than the minimum
        // buffer size for our buffer, but it appears that we can
        // do this on many devices and it lowers audio latency.
        // We'll try the small buffer size first and if it fails,
        // use the recommended larger buffer size.

        for (int i = 0; i < 4; i++) {
            boolean lowLatency;
            int bufferSize;

            // We will try:
            // 1) Small buffer, low latency mode
            // 2) Large buffer, low latency mode
            // 3) Small buffer, standard mode
            // 4) Large buffer, standard mode

            switch (i) {
                case 0:
                case 1:
                    lowLatency = true;
                    break;
                case 2:
                case 3:
                    lowLatency = false;
                    break;
                default:
                    // Unreachable
                    throw new IllegalStateException();
            }

            switch (i) {
                case 0:
                case 2:
                    bufferSize = bytesPerFrame * 2;
                    break;

                case 1:
                case 3:
                    // Try the larger buffer size
                    bufferSize = Math.max(AudioTrack.getMinBufferSize(sampleRate,
                            channelConfig,
                            AudioFormat.ENCODING_PCM_16BIT),
                            bytesPerFrame * 2);

                    // Round to next frame
                    bufferSize = (((bufferSize + (bytesPerFrame - 1)) / bytesPerFrame) * bytesPerFrame);
                    break;
                default:
                    // Unreachable
                    throw new IllegalStateException();
            }

            // Skip low latency options if hardware sample rate doesn't match the content
            if (AudioTrack.getNativeOutputSampleRate(AudioManager.STREAM_MUSIC) != sampleRate && lowLatency) {
                continue;
            }

            // Skip low latency options when using audio effects, since low latency mode
            // precludes the use of the audio effect pipeline (as of Android 13).
            if (enableAudioFx && lowLatency) {
                continue;
            }

            try {
                track = createAudioTrack(channelConfig, sampleRate, bufferSize, lowLatency);
                track.play();

                // Successfully created working AudioTrack. We're done here.
                LimeLog.info("Audio track configuration: "+bufferSize+" "+lowLatency);
                return true;
            } catch (Exception e) {
                // Try to release the AudioTrack if we got far enough
                e.printStackTrace();
                releaseTrackQuietly();
            }
        }

        return false;
    }

    static boolean isRecoverableWriteError(int writeResult) {
        return writeResult == AudioTrack.ERROR_DEAD_OBJECT
                || writeResult == AudioTrack.ERROR_INVALID_OPERATION;
    }

    static long nextBackoffMs(long currentBackoffMs) {
        return Math.min(RECOVER_BACKOFF_MAX_MS, Math.max(RECOVER_BACKOFF_MIN_MS, currentBackoffMs * 2));
    }

    private int writeAudio(AudioTrack activeTrack, short[] audioData) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            return activeTrack.write(audioData, 0, audioData.length, AudioTrack.WRITE_NON_BLOCKING);
        }
        int bytes = audioData.length * 2;
        if (legacyWriteBuffer == null || legacyWriteBuffer.capacity() < bytes) {
            legacyWriteBuffer = java.nio.ByteBuffer.allocateDirect(bytes).order(java.nio.ByteOrder.nativeOrder());
        }
        legacyWriteBuffer.clear();
        legacyWriteBuffer.asShortBuffer().put(audioData);
        return activeTrack.write(legacyWriteBuffer, bytes, AudioTrack.WRITE_NON_BLOCKING);
    }

    private void releaseTrackQuietly() {
        AudioTrack existing = track;
        track = null;
        if (existing == null) {
            return;
        }
        try {
            existing.pause();
            existing.flush();
        } catch (Exception ignored) {
        }
        try {
            existing.release();
        } catch (Exception ignored) {
        }
    }

    private void tryRecoverTrack() {
        if (cleanedUp) {
            return;
        }
        long now = SystemClock.elapsedRealtime();
        if (now < nextRecoverAtMs) {
            return;
        }
        if (openAudioTrack()) {
            nextRecoverAtMs = 0L;
            recoverBackoffMs = RECOVER_BACKOFF_MIN_MS;
            if (started && enableAudioFx && track != null) {
                sendAudioEffectSessionBroadcast(AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION, track.getAudioSessionId());
            }
            LimeLog.info("Recovered AudioTrack after output route change");
        } else {
            nextRecoverAtMs = now + recoverBackoffMs;
            recoverBackoffMs = nextBackoffMs(recoverBackoffMs);
        }
    }

    private void sendAudioEffectSessionBroadcast(String action, int audioSessionId) {
        Intent i = new Intent(action);
        i.putExtra(AudioEffect.EXTRA_AUDIO_SESSION, audioSessionId);
        i.putExtra(AudioEffect.EXTRA_PACKAGE_NAME, context.getPackageName());
        i.putExtra(AudioEffect.EXTRA_CONTENT_TYPE, AudioEffect.CONTENT_TYPE_GAME);
        context.sendBroadcast(i);
    }

    @Override
    public void playDecodedAudio(short[] audioData) {
        if (cleanedUp) {
            return;
        }
        if (track == null) {
            tryRecoverTrack();
            if (track == null) {
                return;
            }
        }
        // This callback runs on the native UDP receive worker. Leave excess audio behind
        // when the device buffer is full so subsequent network packets remain current.
        int result = writeAudio(track, audioData);
        if (result >= 0) {
            recoverBackoffMs = RECOVER_BACKOFF_MIN_MS;
            return;
        }
        if (isRecoverableWriteError(result)) {
            LimeLog.warning("AudioTrack write failed (" + result + "); recreating AudioTrack");
            int oldSessionId = -1;
            if (started && enableAudioFx) {
                try { oldSessionId = track.getAudioSessionId(); } catch (Exception ignored) {}
            }
            releaseTrackQuietly();
            if (oldSessionId != -1) {
                sendAudioEffectSessionBroadcast(AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION, oldSessionId);
            }
            tryRecoverTrack();
            if (track != null) {
                writeAudio(track, audioData);
            }
        }
    }

    @Override
    public void start() {
        started = true;
        if (enableAudioFx && track != null) {
            // Open an audio effect control session to allow equalizers to apply audio effects
            sendAudioEffectSessionBroadcast(AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION, track.getAudioSessionId());
        }
    }

    @Override
    public void stop() {
        started = false;
        if (enableAudioFx && track != null) {
            // Close our audio effect control session when we're stopping
            sendAudioEffectSessionBroadcast(AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION, track.getAudioSessionId());
        }
    }

    @Override
    public void cleanup() {
        // Immediately drop all pending data
        cleanedUp = true;
        releaseTrackQuietly();
    }
}
