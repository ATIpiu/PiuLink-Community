#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <iostream>
#include <sstream>
#include <vector>

#include "channels.inc"

enum { SoundIoBackendWasapi, SoundIoBackendCoreAudio, SoundIoBackendJack };
enum { SoundIoErrorNone, SoundIoErrorUnderflow, SoundIoErrorStreaming };
using std::max;
using std::min;
#define qMax max
#define qMin min
#define SDL_LogError(...) ((void)0)

struct SoundIoChannelLayout {
    int channel_count = 0;
    std::array<int, 24> channels{};
};

struct SoundIoChannelArea { char* ptr; int step; };

struct SoundIoOutStream {
    void* userdata;
    SoundIoChannelLayout layout;
    int bytes_per_sample = 4;
    int sample_rate = 1000;
    unsigned writes = 0, begin_calls = 0, end_calls = 0;
    int chunk, fail_begin, fail_end, capacity = 0;
    std::vector<char> output;
    std::array<SoundIoChannelArea, 24> scratch{};
};

struct Ring {
    std::vector<char> bytes;
    int consumed = 0;
};

static char* soundio_ring_buffer_read_ptr(Ring* ring) { return ring->bytes.data(); }
static int soundio_ring_buffer_fill_count(Ring* ring) { return static_cast<int>(ring->bytes.size()); }
static void soundio_ring_buffer_advance_read_ptr(Ring* ring, int bytes) { ring->consumed = bytes; }
static void soundio_outstream_get_latency(SoundIoOutStream*, double*) {}

static int soundio_outstream_begin_write(SoundIoOutStream* stream, SoundIoChannelArea** areas, int* frames) {
    if (static_cast<int>(++stream->begin_calls) == stream->fail_begin) return SoundIoErrorStreaming;
    *frames = min(*frames, stream->chunk);
    stream->capacity = *frames * stream->layout.channel_count * stream->bytes_per_sample;
    stream->output.resize(stream->writes + stream->capacity);
    for (int i = 0; i < stream->layout.channel_count; ++i) {
        stream->scratch[i] = {stream->output.data() + stream->writes + i * stream->bytes_per_sample,
                              stream->layout.channel_count * stream->bytes_per_sample};
    }
    *areas = stream->scratch.data();
    return SoundIoErrorNone;
}

static int soundio_outstream_end_write(SoundIoOutStream* stream) {
    stream->writes += stream->capacity;
    if (static_cast<int>(++stream->end_calls) == stream->fail_end) return SoundIoErrorStreaming;
    return SoundIoErrorNone;
}

struct OPUS_MULTISTREAM_CONFIGURATION { int channelCount; };
struct Backend { int current_backend = SoundIoBackendWasapi; };
struct SoundIoAudioRenderer {
    int m_OpusChannelCount;
    double m_AudioPacketDuration, m_Latency = 0;
    Backend* m_SoundIo;
    SoundIoOutStream* m_OutputStream;
    Ring* m_RingBuffer;
    SoundIoChannelLayout m_EffectiveLayout;
    static int scoreChannelLayout(const SoundIoChannelLayout* layout, const OPUS_MULTISTREAM_CONFIGURATION* opusConfig);
    void effective(const OPUS_MULTISTREAM_CONFIGURATION* opusConfig) {
#include "map.inc"
    }
    static void sioWriteCallback(SoundIoOutStream* stream, int frameCountMin, int frameCountMax);
};

#include "score.inc"
#include "write.inc"

int main(int argc, char** argv) {
    if (argc != 2) return 1;
    std::istringstream trace(argv[1]);
    char operation;
    trace >> operation;
    if (operation == 'p') {
        struct { int sampleRate, samplesPerFrame; } config{};
        Backend backend;
        Backend* m_SoundIo = &backend;
        auto* opusConfig = &config;
        int wanted, freeBytes, frameBytes;
        trace >> config.sampleRate >> config.samplesPerFrame >> backend.current_backend >> wanted >> freeBytes >> frameBytes;
        double m_AudioPacketDuration;
#include "duration.inc"
#include "packets.inc"
        int bytesFree = freeBytes, bytesPerFrame = frameBytes, *size = &wanted;
#include "space.inc"
        std::cout << std::llround(m_AudioPacketDuration * 1e6) << ' ' << packetsToBuffer << ' ' << wanted << '\n';
        return 0;
    }
    OPUS_MULTISTREAM_CONFIGURATION config{};
    SoundIoOutStream stream{};
    Backend backend;
    Ring ring;
    SoundIoAudioRenderer runner{};
    runner.m_OutputStream = &stream;
    runner.m_RingBuffer = &ring;
    runner.m_SoundIo = &backend;
    stream.userdata = &runner;
    int duration, minimum, maximum, filled;
    trace >> config.channelCount >> duration >> minimum >> maximum >> filled >> stream.chunk
          >> stream.fail_begin >> stream.fail_end >> stream.layout.channel_count;
    runner.m_OpusChannelCount = config.channelCount;
    runner.m_AudioPacketDuration = duration / 1000.0;
    for (int i = 0; i < stream.layout.channel_count; ++i) trace >> stream.layout.channels[i];
    ring.bytes.resize(filled * config.channelCount * stream.bytes_per_sample);
    for (unsigned i = 0; i < ring.bytes.size(); ++i) ring.bytes[i] = static_cast<char>((i * 31 + 17) % 251);
    runner.effective(&config);
    SoundIoAudioRenderer::sioWriteCallback(&stream, minimum, maximum);
    uint64_t hash = 14695981039346656037ull;
    for (unsigned char byte : stream.output) hash = (hash ^ byte) * 1099511628211ull;
    std::cout << SoundIoAudioRenderer::scoreChannelLayout(&stream.layout, &config) << ' ' << ring.consumed << ' '
              << stream.begin_calls << ' ' << stream.end_calls << ' ' << stream.writes << ' ' << hash << '\n';
}
