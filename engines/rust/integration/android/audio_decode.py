from pathlib import Path
import shutil


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_audio_decode.h", native / "piulink_android_audio_decode.h")
    path = native / "AudioStream.c"
    code = path.read_text()
    anchor = '#include "Limelight-internal.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected AudioStream include layout")
    if '#include "piulink_android_audio_decode.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_audio_decode.h"')
    start = code.index("static void decodeInputData(PQUEUED_AUDIO_PACKET packet) {")
    end = code.index("\nstatic bool rxInterrupted(", start)
    replacement = r'''static void deliverRustAudioSample(void *context, const uint8_t *data, size_t length,
                                  bool plc, bool encrypted) {
    (void)context;
    if (plc) {
        AudioCallbacks.decodeAndPlaySample(NULL, 0);
        return;
    }
#ifdef LC_DEBUG
    if (opusHeaderByte == INVALID_OPUS_HEADER) {
        opusHeaderByte = data[0];
        LC_ASSERT_VT(opusHeaderByte != INVALID_OPUS_HEADER);
    }
    else if (encrypted) {
        // Sunshine may vary this for surround audio; preserve its existing exception.
        LC_ASSERT_VT(data[0] == opusHeaderByte || IS_SUNSHINE());
    }
    else {
        LC_ASSERT_VT(data[0] == opusHeaderByte);
    }
#else
    (void)encrypted;
#endif
    AudioCallbacks.decodeAndPlaySample((char *)data, (int)length);
}

static void reportRustAudioGap(void *context, uint16_t expected, uint16_t received) {
    (void)context;
    Limelog("Network dropped audio data (expected %d, but received %d)\n", expected, received);
}

static void reportRustAudioDecryptFailure(void *context, uint16_t sequence) {
    (void)context;
    Limelog("Failed to decrypt audio packet (sequence number: %u)\n", sequence);
    LC_ASSERT_VT(false);
}

static const PlAudioDecodeOps audioDecodeOps = {
    deliverRustAudioSample, reportRustAudioGap, reportRustAudioDecryptFailure
};

static void decodeInputData(PQUEUED_AUDIO_PACKET packet) {
    if (packet->header.size < 0) {
        Limelog("Discarding audio packet with invalid length: %d\n", packet->header.size);
        return;
    }
    int status = pl_audio_decode_input(&lastSeq, (const uint8_t *)packet->data,
            (size_t)packet->header.size, AudioEncryptionEnabled,
            (const uint8_t *)StreamConfig.remoteInputAesKey,
            sizeof(StreamConfig.remoteInputAesKey), avRiKeyId, NULL, &audioDecodeOps);
    if (status != 0 && status != -2) {
        Limelog("Discarding malformed audio packet: %d\n", status);
    }
}
'''
    path.write_text(code[:start] + replacement + code[end:])
