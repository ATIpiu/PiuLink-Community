#pragma once

#include <Limelight.h>
#include <stddef.h>

using PiulinkPcmInit = int (*)(int, int);
using PiulinkPcmPlay = void (*)(const int16_t*, size_t);

int piulinkStartConnection(PSERVER_INFORMATION, PSTREAM_CONFIGURATION, PCONNECTION_LISTENER_CALLBACKS,
                           PDECODER_RENDERER_CALLBACKS, PAUDIO_RENDERER_CALLBACKS,
                           PiulinkPcmInit, PiulinkPcmPlay);
void piulinkStopConnection();
bool piulinkWaitForNextVideoFrame(VIDEO_FRAME_HANDLE*, PDECODE_UNIT*);
bool piulinkPollNextVideoFrame(VIDEO_FRAME_HANDLE*, PDECODE_UNIT*);
void piulinkCompleteVideoFrame(VIDEO_FRAME_HANDLE, int);
void piulinkWakeWaitForVideoFrame();
void piulinkRequestIdrFrame();
bool piulinkGetEstimatedRttInfo(uint32_t*, uint32_t*);
int piulinkSendMouseMoveEvent(short, short);
int piulinkSendMousePositionEvent(short, short, short, short);
int piulinkSendMouseButtonEvent(char, int);
int piulinkSendKeyboardEvent(short, char, char);
int piulinkSendUtf8TextEvent(const char*, unsigned int);
int piulinkSendScrollEvent(signed char);
int piulinkSendHScrollEvent(signed char);
int piulinkSendHighResScrollEvent(short);
int piulinkSendHighResHScrollEvent(short);
int piulinkSendMultiControllerEvent(short, short, int, unsigned char, unsigned char, short, short, short, short);
