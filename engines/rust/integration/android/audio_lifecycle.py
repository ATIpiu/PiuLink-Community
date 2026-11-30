from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_audio_lifecycle.h", native / "piulink_android_audio_lifecycle.h")
    path = native / "AudioStream.c"
    code = path.read_text()
    anchor = '#include "Limelight-internal.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected AudioStream include layout")
    if '#include "piulink_android_audio_lifecycle.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_audio_lifecycle.h"')

    start = code.index("void stopAudioStream(void) {")
    end = code.index("int LiGetPendingAudioFrames(void)", start)
    replacement = r'''typedef struct {
    void *audioContext;
    int arFlags;
    OPUS_MULTISTREAM_CONFIGURATION chosenConfig;
} PlAudioLifecycleContext;

static int32_t runAudioLifecycleStep(void *opaque, int32_t stage) {
    PlAudioLifecycleContext *ctx = (PlAudioLifecycleContext *)opaque;
    switch (stage) {
    case PL_AUDIO_INIT:
        return AudioCallbacks.init(StreamConfig.audioConfiguration, &ctx->chosenConfig,
                                   ctx->audioContext, ctx->arFlags);
    case PL_AUDIO_START_CALLBACK:
        AudioCallbacks.start();
        return 0;
    case PL_AUDIO_START_RECEIVE:
        return PltCreateThread("AudioRecv", AudioReceiveThreadProc, NULL, &receiveThread);
    case PL_AUDIO_START_DECODER:
        return PltCreateThread("AudioDec", AudioDecoderThreadProc, NULL, &decoderThread);
    case PL_AUDIO_IS_DIRECT_SUBMIT:
        return (AudioCallbacks.capabilities & CAPABILITY_DIRECT_SUBMIT) != 0;
    case PL_AUDIO_STOP_CALLBACK:
        AudioCallbacks.stop();
        return 0;
    case PL_AUDIO_INTERRUPT_RECEIVE:
        PltInterruptThread(&receiveThread);
        return 0;
    case PL_AUDIO_SIGNAL_QUEUE_SHUTDOWN:
        LbqSignalQueueShutdown(&packetQueue);
        return 0;
    case PL_AUDIO_INTERRUPT_DECODER:
        PltInterruptThread(&decoderThread);
        return 0;
    case PL_AUDIO_JOIN_RECEIVE:
        PltJoinThread(&receiveThread);
        return 0;
    case PL_AUDIO_JOIN_DECODER:
        PltJoinThread(&decoderThread);
        return 0;
    case PL_AUDIO_CLEANUP:
        AudioCallbacks.cleanup();
        return 0;
    default:
        LC_ASSERT(false);
        return -1;
    }
}

void stopAudioStream(void) {
    if (!pl_media_seen(false)) {
        Limelog("No audio traffic was ever received from the host!\n");
    }
    pl_audio_stream_stop(NULL, runAudioLifecycleStep);
}

int startAudioStream(void* audioContext, int arFlags) {
    PlAudioLifecycleContext ctx = {0};
    if (HighQualitySurroundEnabled) {
        LC_ASSERT(HighQualitySurroundSupported);
        LC_ASSERT(HighQualityOpusConfig.channelCount != 0);
        LC_ASSERT(HighQualityOpusConfig.streams != 0);
        ctx.chosenConfig = HighQualityOpusConfig;
    }
    else {
        LC_ASSERT(NormalQualityOpusConfig.channelCount != 0);
        LC_ASSERT(NormalQualityOpusConfig.streams != 0);
        ctx.chosenConfig = NormalQualityOpusConfig;
    }
    ctx.chosenConfig.samplesPerFrame = 48 * AudioPacketDuration;
    ctx.audioContext = audioContext;
    ctx.arFlags = arFlags;
    return pl_audio_stream_start(&ctx, runAudioLifecycleStep);
}

'''
    path.write_text(code[:start] + replacement + code[end:])
