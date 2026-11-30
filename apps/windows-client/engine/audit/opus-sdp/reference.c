#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "Limelight.h"

#define Limelog(...) ((void)0)
#define CHAR_IS_DIGIT(c) ((c) >= '0' && (c) <= '9')
#define CHAR_TO_INT(c) ((c) - '0')

typedef struct { char* payload; } RTSP_MESSAGE, *PRTSP_MESSAGE;
static STREAM_CONFIGURATION StreamConfig;
static bool HighQualitySurroundSupported;
static OPUS_MULTISTREAM_CONFIGURATION NormalQualityOpusConfig, HighQualityOpusConfig;

#include "opus.inc"

static void printConfig(const OPUS_MULTISTREAM_CONFIGURATION* config) {
    printf("%d %d %d %d %d", config->sampleRate, config->channelCount, config->streams,
           config->coupledStreams, config->samplesPerFrame);
    for (size_t i = 0; i < sizeof(config->mapping); i++)
        printf(" %u", (unsigned)config->mapping[i]);
    puts("");
}

int main(int argc, char** argv) {
    if (argc != 3) return 1;
    for (char* p = argv[2]; *p; ++p)
        if (*p == '|') *p = '\n';
    StreamConfig.audioConfiguration = MAKE_AUDIO_CONFIGURATION(atoi(argv[1]), 0);
    RTSP_MESSAGE response = { argv[2] };
    int result = parseOpusConfigurations(&response);
    printf("%d %u\n", result, (unsigned)HighQualitySurroundSupported);
    printConfig(&NormalQualityOpusConfig);
    printConfig(&HighQualityOpusConfig);
    return 0;
}
