#pragma once

#import <Foundation/Foundation.h>
#import <TargetConditionals.h>
#include "Limelight.h"

#if !TARGET_OS_TV
#include <stdint.h>

extern NSString *const PLSharedRustClientPreference;
bool PLRustSessionActive(void);
int PLStartRustSession(PSERVER_INFORMATION server, PSTREAM_CONFIGURATION config,
    PCONNECTION_LISTENER_CALLBACKS listener, PDECODER_RENDERER_CALLBACKS video,
    int (*initPcm)(int, int), void (*playPcm)(const int16_t *, size_t), void (*cleanupPcm)(void));
void PLStopRustSession(void);
void PLInterruptRustSession(void);
bool PLPollRustVideoFrame(VIDEO_FRAME_HANDLE *handle, PDECODE_UNIT *unit);
void PLCompleteRustVideoFrame(VIDEO_FRAME_HANDLE handle, int status);
int PLPendingRustVideoFrames(void);
void PLRequestIdrFrame(void);
bool PLGetEstimatedRttInfo(uint32_t *rtt, uint32_t *variance);

int PLSendMouseMoveEvent(short dx, short dy);
int PLSendMousePositionEvent(short x, short y, short width, short height);
int PLSendMouseButtonEvent(char action, int button);
int PLSendKeyboardEvent(short code, char action, char modifiers);
int PLSendKeyboardEvent2(short code, char action, char modifiers, char flags);
int PLSendUtf8TextEvent(const char *text, unsigned int length);
int PLSendScrollEvent(signed char clicks);
int PLSendHScrollEvent(signed char clicks);
int PLSendHighResScrollEvent(short clicks);
int PLSendHighResHScrollEvent(short clicks);
int PLSendMultiControllerEvent(short slot, short mask, int buttons, unsigned char lt, unsigned char rt,
    short lx, short ly, short rx, short ry);

// These event variants are not available through the current shared session ABI.
#define PLGetHostFeatureFlags() (PLRustSessionActive() ? 0 : LiGetHostFeatureFlags())
#define PLSendPenEvent(...) (PLRustSessionActive() ? LI_ERR_UNSUPPORTED : LiSendPenEvent(__VA_ARGS__))
#define PLSendControllerArrivalEvent(...) (PLRustSessionActive() ? LI_ERR_UNSUPPORTED : LiSendControllerArrivalEvent(__VA_ARGS__))
#define PLSendControllerBatteryEvent(...) (PLRustSessionActive() ? LI_ERR_UNSUPPORTED : LiSendControllerBatteryEvent(__VA_ARGS__))
#define PLSendControllerMotionEvent(...) (PLRustSessionActive() ? LI_ERR_UNSUPPORTED : LiSendControllerMotionEvent(__VA_ARGS__))
#define PLSendControllerTouchEvent(...) (PLRustSessionActive() ? LI_ERR_UNSUPPORTED : LiSendControllerTouchEvent(__VA_ARGS__))
#else
#define PLRequestIdrFrame LiRequestIdrFrame
#define PLGetEstimatedRttInfo LiGetEstimatedRttInfo
#define PLSendMouseMoveEvent LiSendMouseMoveEvent
#define PLSendMousePositionEvent LiSendMousePositionEvent
#define PLSendMouseButtonEvent LiSendMouseButtonEvent
#define PLSendKeyboardEvent LiSendKeyboardEvent
#define PLSendKeyboardEvent2 LiSendKeyboardEvent2
#define PLSendUtf8TextEvent LiSendUtf8TextEvent
#define PLSendScrollEvent LiSendScrollEvent
#define PLSendHScrollEvent LiSendHScrollEvent
#define PLSendHighResScrollEvent LiSendHighResScrollEvent
#define PLSendHighResHScrollEvent LiSendHighResHScrollEvent
#define PLSendMultiControllerEvent LiSendMultiControllerEvent
#define PLGetHostFeatureFlags LiGetHostFeatureFlags
#define PLSendPenEvent LiSendPenEvent
#define PLSendControllerArrivalEvent LiSendControllerArrivalEvent
#define PLSendControllerBatteryEvent LiSendControllerBatteryEvent
#define PLSendControllerMotionEvent LiSendControllerMotionEvent
#define PLSendControllerTouchEvent LiSendControllerTouchEvent
#endif
