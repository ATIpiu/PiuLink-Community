#include "piulink_block.h"
#pragma once

#include "Video.h"

typedef struct _RTPV_QUEUE_ENTRY {
    struct _RTPV_QUEUE_ENTRY* next;
    struct _RTPV_QUEUE_ENTRY* prev;
    PRTP_PACKET packet;
    uint64_t receiveTimeMs;
    uint32_t presentationTimeMs;
    int length;
    bool isParity;
} RTPV_QUEUE_ENTRY, *PRTPV_QUEUE_ENTRY;

typedef struct _RTPV_QUEUE_LIST {
    PRTPV_QUEUE_ENTRY head;
    PRTPV_QUEUE_ENTRY tail;
    uint32_t count;
} RTPV_QUEUE_LIST, *PRTPV_QUEUE_LIST;

typedef struct {
    RTPV_QUEUE_LIST blocks[4];
    uint32_t number;
    uint8_t count, last;
} PlFrame;
typedef void (*PlConsume)(PRTPV_QUEUE_LIST, bool);
void pl_frame_discard(PlFrame *, PlConsume);
int32_t pl_frame_stage(PlFrame *, uint32_t, uint8_t, uint8_t, PRTPV_QUEUE_LIST, uint32_t, PlConsume);

void pl_android_video_list_push(PRTPV_QUEUE_LIST, PRTPV_QUEUE_ENTRY);
void pl_android_video_list_purge(PRTPV_QUEUE_LIST, void (*)(void *));
void pl_android_video_list_deliver(PRTPV_QUEUE_LIST, void (*)(PRTPV_QUEUE_ENTRY));
void pl_android_video_stage_block(const PlVideoBlock *, PRTPV_QUEUE_LIST, PRTPV_QUEUE_LIST,
                                  uint32_t, uint64_t, void (*)(void *));

typedef struct _RTP_VIDEO_QUEUE {
    PlFrame rustFrame;
    RTPV_QUEUE_LIST pendingFecBlockList;
    RTPV_QUEUE_LIST completedFecBlockList;

    uint64_t bufferFirstRecvTimeMs;
    uint32_t bufferLowestSequenceNumber;
    uint32_t bufferHighestSequenceNumber;
    uint32_t bufferFirstParitySequenceNumber;
    uint32_t bufferDataPackets;
    uint32_t bufferParityPackets;
    uint32_t receivedDataPackets;
    uint32_t receivedParityPackets;
    uint32_t receivedHighestSequenceNumber;
    uint32_t fecPercentage;
    uint32_t nextContiguousSequenceNumber;
    uint32_t missingPackets; // # of holes behind receivedHighestSequenceNumber
    PlVideoBlock rustBlock;
    bool reportedLostFrame;

    uint32_t currentFrameNumber;

    bool multiFecCapable;
    uint8_t multiFecCurrentBlockNumber;
    uint8_t multiFecLastBlockNumber;

    uint32_t lastOosFramePresentationTimestamp;
    bool receivedOosData;
} RTP_VIDEO_QUEUE, *PRTP_VIDEO_QUEUE;

#define RTPF_RET_QUEUED    0
#define RTPF_RET_REJECTED  1

void RtpvInitializeQueue(PRTP_VIDEO_QUEUE queue);
void RtpvCleanupQueue(PRTP_VIDEO_QUEUE queue);
int RtpvAddPacket(PRTP_VIDEO_QUEUE queue, PRTP_PACKET packet, int length, PRTPV_QUEUE_ENTRY packetEntry);
uint32_t RtpvGetCurrentFrameNumber(PRTP_VIDEO_QUEUE queue);
void RtpvSubmitQueuedPackets(PRTP_VIDEO_QUEUE queue);
