/* Diagnostic translation unit for the paired Windows Qt interoperability test. */
#define getSdpPayloadForStreamConfig buildNormalOffer
#include "piulink_sdp_offer.inc"
#undef getSdpPayloadForStreamConfig

char *getSdpPayloadForStreamConfig(int clientVersion, int *length) {
    static const char original[] = "a=x-nv-aqos.packetDuration:10 \r\n";
    const char *duration = getenv("PIULINK_QA_OPUS_MS");
    if (!duration || (strcmp(duration, "20") && strcmp(duration, "40") && strcmp(duration, "60")))
        return NULL;
    char *payload = buildNormalOffer(clientVersion, length);
    if (!payload)
        return NULL;
    /* Start from a real 10-ms low-bitrate offer. Preserve the length, profile,
       crypto, and every other attribute. The decoder consumes AudioPacketDuration. */
    for (int i = 0; AudioPacketDuration == 10 && i + (int)sizeof(original) - 1 <= *length; i++) {
        if (!memcmp(payload + i, original, sizeof(original) - 1)) {
            payload[i + sizeof(original) - 6] = duration[0];
            AudioPacketDuration = (duration[0] - '0') * 10;
            Limelog("Diagnostic audio duration request: %d ms\n", AudioPacketDuration);
            return payload;
        }
    }
    free(payload);
    return NULL;
}
