// Query each demuxed AVPacket using the original Sunshine accessors.
extern "C" {
#include <libavcodec/packet.h>
#include <libavutil/error.h>
struct AVFormatContext;
int avformat_open_input(AVFormatContext **, const char *, const void *, void *);
int av_read_frame(AVFormatContext *, AVPacket *);
void avformat_close_input(AVFormatContext **);
}
#include <cstdint>
#include <iostream>
#include <string>

struct PacketView {
#include "accessors.inc"
    AVPacket *av_packet;
};

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    AVFormatContext *format = nullptr;
    std::string name = std::string("fixtures/") + argv[1] + ".nut";
    if (avformat_open_input(&format, name.c_str(), nullptr, nullptr) < 0) return 3;
    PacketView view{av_packet_alloc()};
    int result;
    while ((result = av_read_frame(format, view.av_packet)) >= 0) {
        uint64_t hash = 14695981039346656037ULL;
        for (size_t i = 0; i < view.data_size(); ++i) hash = (hash ^ view.data()[i]) * 1099511628211ULL;
        std::cout << view.is_idr() << ' ' << view.data_size() << ' ' << hash << '\n';
        av_packet_unref(view.av_packet);
    }
    av_packet_free(&view.av_packet);
    avformat_close_input(&format);
    return result == AVERROR_EOF ? 0 : 4;
}
