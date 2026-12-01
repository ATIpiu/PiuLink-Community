#include <errno.h>
#include <stddef.h>
#include <stdio.h>
#include <libavcodec/avcodec.h>
#include <libavcodec/version.h>
#include <libavutil/error.h>
#include <libavutil/hwcontext.h>
#include <libavutil/version.h>

#define OFF(name, type, field) printf("pub const " #name ": usize = %zu;\n", offsetof(type, field))
#define INT(name, value) printf("pub const " #name ": i32 = %d;\n", (int)(value))
int main(void) {
    INT(CODEC_VERSION, LIBAVCODEC_VERSION_INT);
    INT(UTIL_VERSION, LIBAVUTIL_VERSION_INT);
    INT(AGAIN, AVERROR(EAGAIN));
    INT(NO_MEMORY, AVERROR(ENOMEM));
    INT(EOF, AVERROR_EOF);
    INT(KEY, AV_PKT_FLAG_KEY);
    INT(PICTURE_NONE, AV_PICTURE_TYPE_NONE);
    INT(PICTURE_I, AV_PICTURE_TYPE_I);
    INT(HW_FRAMES_CTX, AV_CODEC_HW_CONFIG_METHOD_HW_FRAMES_CTX);
    INT(MAP_WRITE, AV_HWFRAME_MAP_WRITE | AV_HWFRAME_MAP_OVERWRITE);
    INT(RANGE_LIMITED, AVCOL_RANGE_MPEG);
    INT(BT709_PRIMARIES, AVCOL_PRI_BT709);
    INT(BT709_TRANSFER, AVCOL_TRC_BT709);
    INT(BT709_MATRIX, AVCOL_SPC_BT709);
    OFF(CODEC_WIDTH, AVCodecContext, width);
    OFF(CODEC_HEIGHT, AVCodecContext, height);
    OFF(CODEC_TIME_BASE, AVCodecContext, time_base);
    OFF(CODEC_FRAMERATE, AVCodecContext, framerate);
    OFF(CODEC_FORMAT, AVCodecContext, pix_fmt);
    OFF(CODEC_B_RATE, AVCodecContext, bit_rate);
    OFF(CODEC_B_FRAMES, AVCodecContext, max_b_frames);
    OFF(CODEC_GOP, AVCodecContext, gop_size);
    OFF(CODEC_COLOR_RANGE, AVCodecContext, color_range);
    OFF(CODEC_PRIMARIES, AVCodecContext, color_primaries);
    OFF(CODEC_TRANSFER, AVCodecContext, color_trc);
    OFF(CODEC_MATRIX, AVCodecContext, colorspace);
    OFF(CODEC_HW_FRAMES, AVCodecContext, hw_frames_ctx);
    OFF(FRAME_WIDTH, AVFrame, width);
    OFF(FRAME_HEIGHT, AVFrame, height);
    OFF(FRAME_FORMAT, AVFrame, format);
    OFF(FRAME_PTS, AVFrame, pts);
    OFF(FRAME_PICTURE, AVFrame, pict_type);
    OFF(PACKET_PTS, AVPacket, pts);
    OFF(PACKET_DTS, AVPacket, dts);
    OFF(PACKET_DATA, AVPacket, data);
    OFF(PACKET_SIZE, AVPacket, size);
    OFF(PACKET_FLAGS, AVPacket, flags);
    return 0;
}
