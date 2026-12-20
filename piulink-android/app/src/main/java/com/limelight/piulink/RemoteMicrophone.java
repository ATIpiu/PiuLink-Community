package com.limelight.piulink;

import android.Manifest;
import android.annotation.SuppressLint;
import android.content.Context;
import android.content.pm.PackageManager;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.media.audiofx.AcousticEchoCanceler;
import android.net.Network;
import android.os.Build;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.PlatformBinding;
import com.limelight.nvstream.http.LimelightCryptoProvider;
import com.limelight.utils.NetHelper;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.security.cert.X509Certificate;
import java.util.Arrays;
import java.util.Collections;
import java.util.concurrent.atomic.AtomicLong;
import javax.net.ssl.SSLException;
import javax.net.ssl.SSLSocket;

/** One explicitly enabled foreground microphone. A stopped instance is never reused. */
public final class RemoteMicrophone {
    public interface Listener {
        void onReady(RemoteMicrophone source, String recordingDevice, String backend);
        void onStopped(RemoteMicrophone source, int message);
    }

    private final Context context;
    private final String host, session, requestedBackend;
    private final int port;
    private final X509Certificate pinnedHost;
    private final Listener listener;
    private volatile Socket transport = new Socket();
    private final Thread worker = new Thread(this::run, "PiuLink microphone");
    private volatile boolean stopped;
    private final Object recorderLock = new Object();
    private volatile AudioRecord activeRecorder;
    private final AtomicLong acknowledged = new AtomicLong();

    public RemoteMicrophone(Context context, String host, int port, String session, X509Certificate pinnedHost, String requestedBackend, Listener listener) {
        this.context = context.getApplicationContext();
        this.host = host;
        this.port = port;
        this.session = session;
        this.pinnedHost = pinnedHost;
        this.requestedBackend = requestedBackend;
        this.listener = listener;
    }

    public void start() { worker.start(); }

    public void stop() {
        stopped = true;
        closeTransport();
        synchronized (recorderLock) {
            AudioRecord recorder = activeRecorder;
            if (recorder != null) {
                try {
                    if (recorder.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING) {
                        recorder.stop();
                    }
                } catch (IllegalStateException ignored) {}
            }
        }
        worker.interrupt();
    }

    private void closeTransport() {
        try { transport.close(); } catch (IOException ignored) { }
    }

    private void run() {
        int message = R.string.mic_connection_lost;
        boolean tlsVerified = false;
        try {
            Network lan = NetHelper.getBindableLocalNetworkForAddress(context, NetHelper.stripIpv6Zone(host));
            try {
                connectTransport(lan);
            } catch (IOException | SecurityException denied) {
                if (lan == null || stopped || (!(denied instanceof SecurityException) &&
                        !NetHelper.isNetworkBindingDenied(denied))) throw denied;
                NetHelper.noteDirectNetworkBindingDenied(lan);
                closeTransport();
                transport = new Socket();
                connectTransport(null);
            }
            LimelightCryptoProvider keys = PlatformBinding.getCryptoProvider(context);
            try (SSLSocket tls = PairedSocketTls.handshake(transport, Collections.singletonList(pinnedHost), true,
                    keys.getClientCertificate(), keys.getClientPrivateKey())) {
                tlsVerified = true;
                String address = transport.getInetAddress().getHostAddress();
                String authority = (address.contains(":") ? "[" + address + "]" : address) + ":" + port;
                InputStream input = tls.getInputStream();
                OutputStream output = tls.getOutputStream();
                // A fresh host USB audio endpoint may need driver enumeration before the upgrade.
                tls.setSoTimeout(25000);
                MicrophoneWire.Destination device = MicrophoneWire.open(input, output, session, authority, requestedBackend);
                if (!stopped) capture(tls, input, output, device);
            }
        } catch (MicrophoneWire.Rejected rejected) {
            LimeLog.warning("RemoteMicrophone rejected by host: HTTP " + rejected.status);
            switch (rejected.status) {
                case 404: message = R.string.mic_host_update; break;
                case 409: message = R.string.mic_busy; break;
                case 503: message = R.string.mic_host_unavailable; break;
                case 400: case 403: message = R.string.mic_session_required; break;
            }
        } catch (CaptureFailure | SecurityException e) {
            LimeLog.warning("RemoteMicrophone capture failed: " + e.getMessage());
            message = R.string.mic_capture_failed;
        } catch (SSLException e) {
            if (!stopped) LimeLog.warning("RemoteMicrophone TLS error (verified=" + tlsVerified + "): " + e.getMessage());
            message = !tlsVerified ? R.string.mic_secure_connection : R.string.mic_connection_lost;
        } catch (Exception e) {
            // The socket may also have been closed by mute, backgrounding or the ack reader.
            if (!stopped) LimeLog.warning("RemoteMicrophone stopped with error: " + e.getClass().getSimpleName() + ": " + e.getMessage());
        } finally {
            closeTransport();
            if (!stopped) listener.onStopped(this, message);
        }
    }

    private void connectTransport(Network network) throws IOException {
        Socket socket = transport;
        if (stopped) throw new java.io.InterruptedIOException();
        if (network != null) network.bindSocket(socket);
        socket.setTcpNoDelay(true);
        socket.setSendBufferSize(8192);
        socket.connect(new InetSocketAddress(NetHelper.stripIpv6Zone(host), port), 5000);
        socket.setSoTimeout(10000);
    }

    private static final class CaptureFailure extends Exception {
        CaptureFailure(String detail) { super(detail); }
        CaptureFailure(String detail, Throwable cause) { super(detail, cause); }
    }

    @SuppressLint("MissingPermission")
    private AudioRecord createAndStartRecorder(int audioSource, int minBufferBytes, AcousticEchoCanceler[] echoOut) throws CaptureFailure {
        AudioRecord recorder;
        try {
            recorder = new AudioRecord(audioSource, MicrophoneWire.SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, Math.max(minBufferBytes, MicrophoneWire.FRAME_SAMPLES * 6));
        } catch (SecurityException | IllegalArgumentException | UnsupportedOperationException error) {
            throw new CaptureFailure("AudioRecord constructor failed for source=" + audioSource, error);
        }
        AcousticEchoCanceler echo = null;
        synchronized (recorderLock) {
            activeRecorder = recorder;
        }
        if (recorder.getState() != AudioRecord.STATE_INITIALIZED) {
            releaseRecorder(recorder, null);
            throw new CaptureFailure("AudioRecord failed to initialize for source=" + audioSource);
        }
        if (AcousticEchoCanceler.isAvailable()) {
            try {
                echo = AcousticEchoCanceler.create(recorder.getAudioSessionId());
                if (echo != null) echo.setEnabled(true);
            } catch (RuntimeException ignored) { /* Voice communication can use device processing. */ }
        }
        echoOut[0] = echo;
        if (stopped) return recorder;
        try { recorder.startRecording(); }
        catch (IllegalStateException e) {
            releaseRecorder(recorder, echo);
            echoOut[0] = null;
            throw new CaptureFailure("AudioRecord.startRecording failed for source=" + audioSource, e);
        }
        if (recorder.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) {
            releaseRecorder(recorder, echo);
            echoOut[0] = null;
            throw new CaptureFailure("AudioRecord did not enter RECORDSTATE_RECORDING for source=" + audioSource);
        }
        return recorder;
    }

    private AudioRecord createAndStartRecorderWithFallback(int minBufferBytes, AcousticEchoCanceler[] echoOut, int[] sourceOut) throws CaptureFailure {
        try {
            AudioRecord recorder = createAndStartRecorder(MediaRecorder.AudioSource.VOICE_COMMUNICATION, minBufferBytes, echoOut);
            sourceOut[0] = MediaRecorder.AudioSource.VOICE_COMMUNICATION;
            return recorder;
        } catch (CaptureFailure primaryError) {
            LimeLog.warning("RemoteMicrophone: VOICE_COMMUNICATION init failed (" + primaryError.getMessage() + "), falling back to MIC");
            AudioRecord fallback = createAndStartRecorder(MediaRecorder.AudioSource.MIC, minBufferBytes, echoOut);
            sourceOut[0] = MediaRecorder.AudioSource.MIC;
            return fallback;
        }
    }

    private void releaseRecorder(AudioRecord recorder, AcousticEchoCanceler echo) {
        synchronized (recorderLock) {
            if (activeRecorder == recorder) activeRecorder = null;
            try {
                if (recorder != null && recorder.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING) recorder.stop();
            } catch (IllegalStateException ignored) {
            } finally {
                if (echo != null) echo.release();
                if (recorder != null) recorder.release();
            }
        }
    }

    @SuppressLint("MissingPermission")
    private void capture(SSLSocket tls, InputStream input, OutputStream output, MicrophoneWire.Destination device) throws Exception {
        AudioManager audio = (AudioManager)context.getSystemService(Context.AUDIO_SERVICE);
        if (context.checkCallingOrSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED ||
                audio == null) throw new CaptureFailure("Missing RECORD_AUDIO permission or AudioManager");
        int min = AudioRecord.getMinBufferSize(MicrophoneWire.SAMPLE_RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
        if (min <= 0) throw new CaptureFailure("Invalid AudioRecord minBufferSize=" + min);
        AcousticEchoCanceler[] echoHolder = new AcousticEchoCanceler[1];
        int[] activeSource = new int[1];
        AudioRecord recorder = createAndStartRecorderWithFallback(min, echoHolder, activeSource);
        boolean fellBackToMic = activeSource[0] == MediaRecorder.AudioSource.MIC;
        try {
            if (stopped) return;
            // Set ACK timeout after AudioRecord is initialized and recording so init latency never triggers a timeout.
            tls.setSoTimeout(12000);
            new Thread(() -> readAcknowledgements(input, device), "PiuLink microphone acknowledgements").start();
            short[] samples = new short[MicrophoneWire.FRAME_SAMPLES];
            byte[] frame = new byte[samples.length * 2];
            long sent = 0, lastSample = SystemClock.elapsedRealtime(), nextPrivacyCheck = 0;
            int used = 0, recreateAttempts = 0;
            boolean mutedOrSilenced = audio.isMicrophoneMute();
            while (!stopped && !transport.isClosed()) {
                long now = SystemClock.elapsedRealtime();
                if (now >= nextPrivacyCheck) {
                    nextPrivacyCheck = now + 500;
                    mutedOrSilenced = audio.isMicrophoneMute();
                    if (!mutedOrSilenced && Build.VERSION.SDK_INT >= 29) {
                        android.media.AudioRecordingConfiguration config = recorder.getActiveRecordingConfiguration();
                        if (config != null && config.isClientSilenced()) mutedOrSilenced = true;
                    }
                }
                int read = Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                        ? recorder.read(samples, used, samples.length - used, AudioRecord.READ_NON_BLOCKING)
                        : recorder.read(samples, used, samples.length - used);
                if (read == AudioRecord.ERROR_DEAD_OBJECT || read == AudioRecord.ERROR_INVALID_OPERATION) {
                    if (recreateAttempts >= 4) throw new CaptureFailure("AudioRecord failed repeatedly (" + read + ")");
                    recreateAttempts++;
                    LimeLog.warning("RemoteMicrophone: AudioRecord read error " + read + ", recreating (attempt " + recreateAttempts + ")");
                    releaseRecorder(recorder, echoHolder[0]);
                    echoHolder[0] = null;
                    recorder = null;
                    Thread.sleep(150L * recreateAttempts);
                    if (stopped || transport.isClosed()) return;
                    if (fellBackToMic) {
                        recorder = createAndStartRecorder(MediaRecorder.AudioSource.MIC, min, echoHolder);
                    } else {
                        recorder = createAndStartRecorderWithFallback(min, echoHolder, activeSource);
                        fellBackToMic = activeSource[0] == MediaRecorder.AudioSource.MIC;
                    }
                    used = 0;
                    lastSample = SystemClock.elapsedRealtime();
                    continue;
                }
                if (read < 0) throw new CaptureFailure("AudioRecord.read returned error " + read);
                if (read == 0) {
                    if (mutedOrSilenced) {
                        Thread.sleep(20);
                        lastSample = SystemClock.elapsedRealtime();
                        used = 0;
                        if (sent - acknowledged.get() < 20) {
                            Arrays.fill(frame, (byte) 0);
                            output.write(frame);
                            sent++;
                        }
                        continue;
                    }
                    if (now - lastSample > 2000) {
                        if (!fellBackToMic) {
                            LimeLog.warning("RemoteMicrophone: VOICE_COMMUNICATION yielded 0 bytes for >2000ms, falling back to MIC");
                            releaseRecorder(recorder, echoHolder[0]);
                            echoHolder[0] = null;
                            recorder = null;
                            fellBackToMic = true;
                            recorder = createAndStartRecorder(MediaRecorder.AudioSource.MIC, min, echoHolder);
                            used = 0;
                            lastSample = SystemClock.elapsedRealtime();
                            continue;
                        }
                        throw new CaptureFailure("AudioRecord yielded 0 bytes for >2000ms");
                    }
                    Thread.sleep(5);
                    continue;
                }
                recreateAttempts = 0;
                lastSample = now;
                used += read;
                if (used == samples.length) {
                    used = 0;
                    // Keep sampling current speech during congestion. Never queue a long backlog.
                    if (sent - acknowledged.get() >= 20) continue;
                    if (mutedOrSilenced) Arrays.fill(frame, (byte) 0);
                    else MicrophoneWire.encode(samples, frame);
                    output.write(frame);
                    sent++;
                }
            }
        } finally {
            releaseRecorder(recorder, echoHolder[0]);
            echoHolder[0] = null;
        }
    }

    private void readAcknowledgements(InputStream input, MicrophoneWire.Destination device) {
        try {
            MicrophoneWire.readAck(input);
            acknowledged.set(1);
            if (!stopped) listener.onReady(this, device.name, device.backend);
            while (!stopped) {
                MicrophoneWire.readAck(input);
                acknowledged.addAndGet(MicrophoneWire.ACK_INTERVAL);
            }
        } catch (IOException e) {
            if (!stopped) LimeLog.warning("RemoteMicrophone ack reader stopped: " + e.getClass().getSimpleName() + ": " + e.getMessage());
            closeTransport();
            worker.interrupt();
        }
    }
}
