package com.limelight.binding.audio;

import android.content.Context;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.media.audiofx.AudioEffect;
import android.os.Build;

import com.limelight.LimeLog;
import com.limelight.nvstream.av.audio.AudioRenderer;
import com.limelight.nvstream.jni.MoonBridge;

public class AndroidAudioRenderer implements AudioRenderer {

    private final Context context;
    private final boolean enableAudioFx;
    private final Object trackLock = new Object();

    private AudioTrack track;
    private volatile boolean released;
    private static volatile boolean noisyMuted;
    private static volatile AndroidAudioRenderer activeInstance;
    private java.nio.ByteBuffer legacyWriteBuffer;

    public static void setNoisyMuted(boolean muted) {
        com.limelight.piulink.PiuLinkRustBridge.muteDisconnectedAudio(muted);
        noisyMuted = muted;
        AndroidAudioRenderer current = activeInstance;
        if (current != null) {
            current.applyVolume();
        }
    }

    public static boolean isNoisyMuted() {
        return noisyMuted;
    }

    private void applyVolume() {
        synchronized (trackLock) {
            if (!released && track != null) {
                try {
                    track.setVolume(noisyMuted ? 0.0f : 1.0f);
                } catch (IllegalStateException ignored) {
                }
            }
        }
    }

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
                case 1:
                case 2:
                case 3:
                    // Never request a sub-minimum 10 ms buffer; use at least max(minBuffer, 4 frames)
                    // rounded to a whole frame to prevent constant underrun crackling over Wi-Fi/P2P.
                    bufferSize = Math.max(AudioTrack.getMinBufferSize(sampleRate,
                            channelConfig,
                            AudioFormat.ENCODING_PCM_16BIT),
                            bytesPerFrame * 4);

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
                break;
            } catch (Exception e) {
                // Try to release the AudioTrack if we got far enough
                e.printStackTrace();
                try {
                    if (track != null) {
                        track.release();
                        track = null;
                    }
                } catch (Exception ignored) {}
            }
        }

        synchronized (trackLock) {
            released = false;
            if (track == null) {
                // Couldn't create any audio track for playback
                return -2;
            }
            activeInstance = this;
            applyVolume();
        }

        return 0;
    }

    @Override
    public void playDecodedAudio(short[] audioData) {
        if (released || noisyMuted || audioData == null || audioData.length == 0) {
            return;
        }
        // This callback runs on the native UDP receive worker. Leave excess audio behind
        // when the device buffer is full so subsequent network packets remain current.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            // Single non-blocking write: drop overflow samples rather than sleeping on the
            // UDP audio receive thread and accumulating latency.
            synchronized (trackLock) {
                if (released || track == null) {
                    return;
                }
                try {
                    track.write(audioData, 0, audioData.length, AudioTrack.WRITE_NON_BLOCKING);
                } catch (IllegalStateException e) {
                    return;
                }
            }
        } else {
            int bytes = audioData.length * 2;
            synchronized (trackLock) {
                if (released || track == null) {
                    return;
                }
                if (legacyWriteBuffer == null || legacyWriteBuffer.capacity() < bytes) {
                    legacyWriteBuffer = java.nio.ByteBuffer.allocateDirect(bytes).order(java.nio.ByteOrder.nativeOrder());
                }
                legacyWriteBuffer.clear();
                legacyWriteBuffer.asShortBuffer().put(audioData);
                try {
                    track.write(legacyWriteBuffer, bytes, AudioTrack.WRITE_NON_BLOCKING);
                } catch (IllegalStateException ignored) {
                }
            }
        }
    }

    @Override
    public void start() {
        if (enableAudioFx) {
            int sessionId;
            synchronized (trackLock) {
                if (released || track == null) {
                    return;
                }
                sessionId = track.getAudioSessionId();
            }
            // Open an audio effect control session to allow equalizers to apply audio effects
            Intent i = new Intent(AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION);
            i.putExtra(AudioEffect.EXTRA_AUDIO_SESSION, sessionId);
            i.putExtra(AudioEffect.EXTRA_PACKAGE_NAME, context.getPackageName());
            i.putExtra(AudioEffect.EXTRA_CONTENT_TYPE, AudioEffect.CONTENT_TYPE_GAME);
            context.sendBroadcast(i);
        }
    }

    @Override
    public void stop() {
        if (enableAudioFx) {
            int sessionId;
            synchronized (trackLock) {
                if (released || track == null) {
                    return;
                }
                sessionId = track.getAudioSessionId();
            }
            // Close our audio effect control session when we're stopping
            Intent i = new Intent(AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION);
            i.putExtra(AudioEffect.EXTRA_AUDIO_SESSION, sessionId);
            i.putExtra(AudioEffect.EXTRA_PACKAGE_NAME, context.getPackageName());
            context.sendBroadcast(i);
        }
    }

    @Override
    public void cleanup() {
        released = true;
        if (activeInstance == this) {
            activeInstance = null;
        }
        synchronized (trackLock) {
            if (track != null) {
                // Immediately drop all pending data
                try {
                    track.pause();
                    track.flush();
                } catch (IllegalStateException ignored) {
                }
                try {
                    track.release();
                } catch (Exception ignored) {
                }
                track = null;
            }
        }
    }
}
