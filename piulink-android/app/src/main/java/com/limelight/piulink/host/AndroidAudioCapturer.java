package com.limelight.piulink.host;

import android.annotation.SuppressLint;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioPlaybackCaptureConfiguration;
import android.media.AudioRecord;
import android.media.MediaCodec;
import android.media.MediaFormat;
import android.media.projection.MediaProjection;
import android.os.Build;
import android.os.Process;
import android.util.Log;

import java.nio.ByteBuffer;

/**
 * Captures internal device playback audio on Android 10+ (API 29+) via
 * {@link AudioPlaybackCaptureConfiguration} and optionally encodes 20ms stereo 48kHz PCM frames
 * into standard Opus packets using Android's built-in {@code audio/opus} {@link MediaCodec}.
 */
public final class AndroidAudioCapturer {
    private static final String TAG = "AndroidAudioCapturer";

    public static final int SAMPLE_RATE = 48_000;
    public static final int CHANNEL_COUNT = 2;
    public static final int FRAME_DURATION_MS = 20;
    public static final int SAMPLES_PER_FRAME = (SAMPLE_RATE * FRAME_DURATION_MS) / 1000; // 960
    public static final int BYTES_PER_SAMPLE = 2; // PCM 16-bit
    public static final int PCM_FRAME_BYTES = SAMPLES_PER_FRAME * CHANNEL_COUNT * BYTES_PER_SAMPLE; // 3840
    public static final int DEFAULT_OPUS_BITRATE = 96_000;

    private static final long CODEC_TIMEOUT_US = 5_000L;
    private static final long THREAD_JOIN_TIMEOUT_MS = 1_500L;

    public interface AudioPcmCallback {
        void onPcmFrame(byte[] pcm, int length);
    }

    public interface AudioOpusCallback {
        void onOpusPacket(byte[] opus, int offset, int length);
    }

    public interface OpusCallback extends AudioOpusCallback {
    }

    private final Object lock = new Object();
    private final MediaProjection mediaProjection;
    private final AudioPcmCallback pcmCallback;
    private final AudioOpusCallback opusCallback;

    private AudioRecord audioRecord;
    private MediaCodec opusEncoder;
    private Thread captureThread;
    private volatile boolean running = false;

    public AndroidAudioCapturer(MediaProjection mediaProjection, OpusCallback opusCallback) {
        this(mediaProjection, null, opusCallback);
    }

    public AndroidAudioCapturer(
            MediaProjection mediaProjection,
            AudioPcmCallback pcmCallback,
            AudioOpusCallback opusCallback) {
        this.mediaProjection = mediaProjection;
        this.pcmCallback = pcmCallback;
        this.opusCallback = opusCallback;
    }

    public AndroidAudioCapturer(MediaProjection mediaProjection, AudioPcmCallback pcmCallback) {
        this(mediaProjection, pcmCallback, null);
    }

    @SuppressLint("MissingPermission")
    public boolean start() {
        synchronized (lock) {
            if (running) {
                return true;
            }
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
                Log.i(TAG, "AudioPlaybackCapture requires Android 10 (API 29+); audio capture skipped");
                return false;
            }
            if (mediaProjection == null) {
                Log.w(TAG, "Cannot start audio capturer: MediaProjection is null");
                return false;
            }

            AudioRecord tempRecord = null;
            try {
                AudioPlaybackCaptureConfiguration config =
                        new AudioPlaybackCaptureConfiguration.Builder(mediaProjection)
                                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                                .build();

                AudioFormat audioFormat = new AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(SAMPLE_RATE)
                        .setChannelMask(AudioFormat.CHANNEL_IN_STEREO)
                        .build();

                int minBufSize = AudioRecord.getMinBufferSize(
                        SAMPLE_RATE,
                        AudioFormat.CHANNEL_IN_STEREO,
                        AudioFormat.ENCODING_PCM_16BIT);
                int bufferSize = Math.max(minBufSize, PCM_FRAME_BYTES * 4);

                tempRecord = new AudioRecord.Builder()
                        .setAudioFormat(audioFormat)
                        .setBufferSizeInBytes(bufferSize)
                        .setAudioPlaybackCaptureConfig(config)
                        .build();

                if (tempRecord.getState() != AudioRecord.STATE_INITIALIZED) {
                    Log.w(TAG, "AudioRecord failed to initialize; degrading gracefully without audio");
                    tempRecord.release();
                    tempRecord = null;
                    return false;
                }
                tempRecord.startRecording();
            } catch (Throwable t) {
                if (tempRecord != null) {
                    try { tempRecord.release(); } catch (Throwable ignored) {}
                }
                Log.w(TAG, "AudioPlaybackCapture unavailable (permission or OS restriction); continuing without audio", t);
                return false;
            }
            final AudioRecord record = tempRecord;

            final MediaCodec encoder = opusCallback != null ? tryCreateOpusEncoder() : null;

            this.audioRecord = record;
            this.opusEncoder = encoder;
            this.running = true;

            Thread worker = new Thread(() -> captureLoop(record, encoder), "PiuLink-AudioCapture");
            this.captureThread = worker;
            worker.start();

            Log.i(TAG, "Started internal audio capture (48kHz stereo, opusEncoder=" + (encoder != null) + ")");
            return true;
        }
    }

    public void stop() {
        Thread threadToJoin;
        AudioRecord recordToStop;
        synchronized (lock) {
            running = false;
            threadToJoin = captureThread;
            captureThread = null;
            recordToStop = audioRecord;
        }

        if (recordToStop != null) {
            try {
                recordToStop.stop();
            } catch (Throwable ignored) {
            }
        }

        if (threadToJoin != null) {
            try {
                threadToJoin.join(THREAD_JOIN_TIMEOUT_MS);
                if (threadToJoin.isAlive()) {
                    threadToJoin.interrupt();
                    threadToJoin.join(300L);
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }

        synchronized (lock) {
            if (audioRecord != null) {
                try {
                    audioRecord.release();
                } catch (Throwable ignored) {
                }
                audioRecord = null;
            }
            if (opusEncoder != null) {
                try {
                    opusEncoder.stop();
                } catch (Throwable ignored) {
                }
                try {
                    opusEncoder.release();
                } catch (Throwable ignored) {
                }
                opusEncoder = null;
            }
        }
    }

    public boolean isRunning() {
        return running;
    }

    private MediaCodec tryCreateOpusEncoder() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return null;
        }
        MediaCodec codec = null;
        try {
            codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS);
            MediaFormat format = MediaFormat.createAudioFormat(
                    MediaFormat.MIMETYPE_AUDIO_OPUS,
                    SAMPLE_RATE,
                    CHANNEL_COUNT);
            format.setInteger(MediaFormat.KEY_BIT_RATE, DEFAULT_OPUS_BITRATE);
            format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, PCM_FRAME_BYTES * 2);
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            codec.start();
            return codec;
        } catch (Throwable t) {
            Log.i(TAG, "Built-in MediaCodec audio/opus encoder unavailable; degrading silently", t);
            if (codec != null) {
                try {
                    codec.release();
                } catch (Throwable ignored) {
                }
            }
            return null;
        }
    }

    private void captureLoop(AudioRecord record, MediaCodec encoder) {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO);
        } catch (Throwable ignored) {
        }

        byte[] pcmBuffer = new byte[PCM_FRAME_BYTES];
        byte[] opusBuffer = new byte[4096];
        MediaCodec.BufferInfo bufferInfo = new MediaCodec.BufferInfo();
        long ptsUs = 0L;

        while (running) {
            int offset = 0;
            while (running && offset < PCM_FRAME_BYTES) {
                int read;
                try {
                    read = record.read(pcmBuffer, offset, PCM_FRAME_BYTES - offset, AudioRecord.READ_BLOCKING);
                } catch (Throwable t) {
                    if (running) {
                        Log.w(TAG, "AudioRecord.read failed", t);
                    }
                    read = -1;
                }
                if (read < 0) {
                    if (running) {
                        Log.w(TAG, "AudioRecord read error code: " + read);
                    }
                    return;
                }
                if (read == 0) {
                    continue;
                }
                offset += read;
            }

            if (!running || offset < PCM_FRAME_BYTES) {
                break;
            }

            if (pcmCallback != null) {
                try {
                    pcmCallback.onPcmFrame(pcmBuffer, PCM_FRAME_BYTES);
                } catch (Throwable t) {
                    Log.w(TAG, "AudioPcmCallback threw exception", t);
                }
            }

            if (encoder != null && opusCallback != null) {
                opusBuffer = encodeAndDrainOpus(encoder, pcmBuffer, PCM_FRAME_BYTES, ptsUs, bufferInfo, opusBuffer);
                ptsUs += FRAME_DURATION_MS * 1000L;
            }
        }
    }

    private byte[] encodeAndDrainOpus(
            MediaCodec encoder,
            byte[] pcm,
            int length,
            long ptsUs,
            MediaCodec.BufferInfo bufferInfo,
            byte[] opusBuffer) {
        try {
            int inputIndex = encoder.dequeueInputBuffer(CODEC_TIMEOUT_US);
            if (inputIndex >= 0) {
                ByteBuffer inputBuf = encoder.getInputBuffer(inputIndex);
                if (inputBuf != null) {
                    inputBuf.clear();
                    int toCopy = Math.min(length, inputBuf.remaining());
                    inputBuf.put(pcm, 0, toCopy);
                    encoder.queueInputBuffer(inputIndex, 0, toCopy, ptsUs, 0);
                }
            }

            while (running) {
                int outputIndex = encoder.dequeueOutputBuffer(bufferInfo, 0L);
                if (outputIndex == MediaCodec.INFO_TRY_AGAIN_LATER) {
                    break;
                }
                if (outputIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                    continue;
                }
                if (outputIndex < 0) {
                    break;
                }
                try {
                    ByteBuffer outputBuf = encoder.getOutputBuffer(outputIndex);
                    boolean isCodecConfig = (bufferInfo.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0;
                    if (!isCodecConfig && outputBuf != null && bufferInfo.size > 0) {
                        if (opusBuffer.length < bufferInfo.size) {
                            opusBuffer = new byte[bufferInfo.size];
                        }
                        outputBuf.position(bufferInfo.offset);
                        outputBuf.limit(bufferInfo.offset + bufferInfo.size);
                        outputBuf.get(opusBuffer, 0, bufferInfo.size);
                        opusCallback.onOpusPacket(opusBuffer, 0, bufferInfo.size);
                    }
                } finally {
                    encoder.releaseOutputBuffer(outputIndex, false);
                }
            }
        } catch (Throwable t) {
            if (running) {
                Log.w(TAG, "Opus encoding step failed", t);
            }
        }
        return opusBuffer;
    }
}
