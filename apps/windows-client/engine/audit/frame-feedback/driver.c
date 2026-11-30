#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "ByteBuffer.h"

#define LC_ASSERT(value) assert(value)
#define Limelog(...) printf(__VA_ARGS__)
#define IS_SUNSHINE() sunshine
#define IDX_REQUEST_IDR_FRAME 0
#define IDX_LOSS_STATS 1
#define IDX_INVALIDATE_REF_FRAMES 2
#define ENET_PACKET_FLAG_RELIABLE 1
#define ENET_PACKET_FLAG_UNSEQUENCED 2
#define CTRL_CHANNEL_GENERIC 0
#define CTRL_CHANNEL_URGENT 1
#define SS_FRAME_FEC_PTYPE 0x5502
#define LBQ_SUCCESS 0
#define LOSS_REPORT_INTERVAL_MS 50
#define PERIODIC_PING_INTERVAL_MS 100

typedef struct { uint32_t fecStatus; } QueuedFrame, *PQUEUED_FRAME_FEC_STATUS;
static bool usePeriodicPing, sunshine, supportsIdrFrameRequest;
static int lossStatsThread, frameFecStatusQueue, cycles, loops, fec_count, fail_at, sends;
static uint32_t lastSeenFrame, lastGoodFrame;
static void *peer = &frameFecStatusQueue;
static short packetTypes[] = {0x1313, 0x0201, 0x0401};
static short payloadLengths[] = {2, 32, 24};
static const char *preconstructedPayloads[] = {"\x12\x34", NULL, NULL};

static bool PltIsThreadInterrupted(int *thread) {
    assert(thread == &lossStatsThread);
    return cycles >= loops;
}

static void PltSleepMsInterruptible(int *thread, unsigned ms) {
    assert(thread == &lossStatsThread);
    printf("sleep %u\n", ms);
    cycles++;
    lastGoodFrame += 3;
    printf("complete %u\n", lastGoodFrame);
}

static int LbqPollQueueElement(int *queue, void **out) {
    assert(queue == &frameFecStatusQueue);
    if (fec_count == 0) return 1;
    QueuedFrame *frame = malloc(sizeof(*frame));
    assert(frame);
    frame->fecStatus = 0xaabbcc00 | (uint32_t)fec_count--;
    *out = frame;
    return LBQ_SUCCESS;
}

static int LbqGetItemCount(int *queue) {
    assert(queue == &frameFecStatusQueue);
    return fec_count;
}

static int LastSocketError(void) { return 10054; }
static int LastSocketFail(void) { return -10054; }
static bool isReferenceFrameInvalidationEnabled(void) { return true; }
static void terminated(int error) { printf("terminate %d\n", error); }
static struct { void (*connectionTerminated)(int); } ListenerCallbacks = {terminated};

static bool send_test(const char *name, uint16_t type, uint16_t size, const void *payload,
                      uint8_t channel, uint32_t flags, bool moreData) {
    uint16_t compared_size = size;
    const uint8_t *bytes = payload;
    if (type == 0x0200) {
        assert(size == 8);
#ifdef PORTED
        assert(bytes[6] == 0 && bytes[7] == 0);
#endif
        // The original writes only 6 bytes of its 8-byte buffer.
        compared_size = 6;
    }
    printf("%s %04x bytes=%d channel=%u flags=%u more=%d ", name, type, size, channel, flags, moreData);
    for (uint16_t index = 0; index < compared_size; ++index) printf("%02x", bytes[index]);
    putchar('\n');
    return ++sends != fail_at;
}

static bool sendMessageEnet(short type, short size, const void *payload,
                            uint8_t channel, uint32_t flags, bool moreData) {
    return send_test("fec", type, size, payload, channel, flags, moreData);
}
static bool sendMessageAndForget(short type, short size, const void *payload,
                                 uint8_t channel, uint32_t flags, bool moreData) {
    return send_test("feedback", type, size, payload, channel, flags, moreData);
}
static bool sendMessageAndDiscardReply(short type, short size, const void *payload,
                                       uint8_t channel, uint32_t flags, bool moreData) {
    return send_test("urgent", type, size, payload, channel, flags, moreData);
}
#ifdef PORTED
#include "client_frame_feedback.inc"
#else
#include "original.inc"
#endif

int main(int argc, char **argv) {
    if (argc != 10) return 2;
    int operation = atoi(argv[1]);
    usePeriodicPing = atoi(argv[2]) != 0;
    sunshine = atoi(argv[3]) != 0;
    loops = atoi(argv[4]);
    fec_count = atoi(argv[5]);
    fail_at = atoi(argv[6]);
    supportsIdrFrameRequest = atoi(argv[7]) != 0;
    lastSeenFrame = lastGoodFrame = (uint32_t)strtoul(argv[8], NULL, 10);
    uint32_t end = (uint32_t)strtoul(argv[9], NULL, 10);
    switch (operation) {
    case 0: lossStatsThreadFunc(NULL); break;
    case 1: requestIdrFrame(); break;
    case 2: requestInvalidateReferenceFrames(lastSeenFrame, end); break;
    default: return 2;
    }
    printf("sends %d cycles %d fec remaining %d\n", sends, cycles, fec_count);
    return 0;
}
