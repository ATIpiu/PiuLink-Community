from pathlib import Path
import shutil


def async_callbacks(code):
    code = code.replace(
        "static void asyncCallbackThreadFunc(void* context) {",
        "static bool canCollapseAsyncCallback(PQUEUED_ASYNC_CALLBACK, PQUEUED_ASYNC_CALLBACK);\n\n"
        "static void asyncCallbackThreadFunc(void* context) {")

    start = code.index("static bool needsAsyncCallback(")
    end = code.index("static void controlReceiveThreadFunc(", start)
    replacement = r'''static int asyncCallbackKind(unsigned short packetType) {
    const uint16_t types[] = {
        packetTypes[IDX_RUMBLE_DATA], packetTypes[IDX_RUMBLE_TRIGGER_DATA],
        packetTypes[IDX_SET_MOTION_EVENT], packetTypes[IDX_SET_RGB_LED],
        packetTypes[IDX_HDR_INFO]
    };
    return pl_feedback_kind(packetType, types);
}

static uint16_t asyncCallbackController(PQUEUED_ASYNC_CALLBACK cb) {
    switch (cb->typeIndex) {
    case IDX_RUMBLE_DATA: return cb->data.rumble.controllerNumber;
    case IDX_RUMBLE_TRIGGER_DATA: return cb->data.rumbleTriggers.controllerNumber;
    case IDX_SET_RGB_LED: return cb->data.setControllerLed.controllerNumber;
    default: return 0;
    }
}

static bool canCollapseAsyncCallback(PQUEUED_ASYNC_CALLBACK current, PQUEUED_ASYNC_CALLBACK next) {
    return pl_feedback_can_collapse(current->typeIndex, asyncCallbackController(current),
                                    next->typeIndex, asyncCallbackController(next));
}

static bool needsAsyncCallback(unsigned short packetType) {
    return asyncCallbackKind(packetType) >= 0;
}

static void queueAsyncCallback(PNVCTL_ENET_PACKET_HEADER_V1 ctlHdr, int packetLength) {
    PQUEUED_ASYNC_CALLBACK queuedCb;
    PlFeedback feedback = {0};
    int kind = asyncCallbackKind(ctlHdr->type);
    LC_ASSERT(kind >= 0);
    if (kind < 0 || packetLength < (int)sizeof(*ctlHdr)) return;
    const uint8_t *body = (const uint8_t *)(ctlHdr + 1);
    size_t bodyLength = (size_t)packetLength - sizeof(*ctlHdr);
    if (!pl_feedback_parse(kind, body, bodyLength, &feedback)) {
        Limelog("Malformed async control feedback kind=%d length=%d\n", kind, packetLength);
        return;
    }
    queuedCb = malloc(sizeof(*queuedCb));
    if (!queuedCb) return;
    memset(queuedCb, 0, sizeof(*queuedCb));
    queuedCb->typeIndex = kind;
    switch (kind) {
    case IDX_RUMBLE_DATA:
        queuedCb->data.rumble.controllerNumber = feedback.controller;
        queuedCb->data.rumble.lowFreqRumble = feedback.first;
        queuedCb->data.rumble.highFreqRumble = feedback.second;
        break;
    case IDX_RUMBLE_TRIGGER_DATA:
        queuedCb->data.rumbleTriggers.controllerNumber = feedback.controller;
        queuedCb->data.rumbleTriggers.leftTriggerMotor = feedback.first;
        queuedCb->data.rumbleTriggers.rightTriggerMotor = feedback.second;
        break;
    case IDX_SET_MOTION_EVENT:
        queuedCb->data.setMotionEventState.controllerNumber = feedback.controller;
        queuedCb->data.setMotionEventState.reportRateHz = feedback.first;
        queuedCb->data.setMotionEventState.motionType = feedback.motion_type;
        break;
    case IDX_SET_RGB_LED:
        queuedCb->data.setControllerLed.controllerNumber = feedback.controller;
        queuedCb->data.setControllerLed.r = feedback.rgb[0];
        queuedCb->data.setControllerLed.g = feedback.rgb[1];
        queuedCb->data.setControllerLed.b = feedback.rgb[2];
        break;
    case IDX_HDR_INFO:
        break;
    default:
        LC_ASSERT(false);
        free(queuedCb);
        return;
    }
    int err = LbqOfferQueueItem(&asyncCallbackQueue, queuedCb, &queuedCb->entry);
    if (err != LBQ_SUCCESS) {
        Limelog("Failed to queue async callback: %d\n", err);
        free(queuedCb);
    }
}

'''
    code = code[:start] + replacement + code[end:]
    code = code.replace(
        "nextCb->typeIndex != queuedCb->typeIndex ||\n                        nextCb->data.rumble.controllerNumber != queuedCb->data.rumble.controllerNumber",
        "!canCollapseAsyncCallback(queuedCb, nextCb)")
    code = code.replace(
        "nextCb->typeIndex != queuedCb->typeIndex ||\n                        nextCb->data.rumbleTriggers.controllerNumber != queuedCb->data.rumbleTriggers.controllerNumber",
        "!canCollapseAsyncCallback(queuedCb, nextCb)")
    code = code.replace(
        "nextCb->typeIndex != queuedCb->typeIndex ||\n                        nextCb->data.setControllerLed.controllerNumber != queuedCb->data.setControllerLed.controllerNumber",
        "!canCollapseAsyncCallback(queuedCb, nextCb)")
    code = code.replace(
        "nextCb->typeIndex == queuedCb->typeIndex)",
        "canCollapseAsyncCallback(queuedCb, nextCb))")
    return code


def hdr_feedback(code):
    receive = code.index("static void controlReceiveThreadFunc(void* context) {")
    start = code.index("            if (ctlHdr->type == packetTypes[IDX_HDR_INFO]) {", receive)
    end = code.index("\n\n            // Process client callbacks", start)
    replacement = """            if (ctlHdr->type == packetTypes[IDX_HDR_INFO]) {
                typedef char PlHdrLayoutCheck[sizeof(SS_HDR_METADATA) ==
                                              sizeof(uint16_t) * PL_HDR_FIELD_COUNT ? 1 : -1];
                uint16_t metadata[PL_HDR_FIELD_COUNT];
                bool enabled;
                bool sunshine = IS_SUNSHINE();
                if (packetLength <= (int)sizeof(*ctlHdr) ||
                        !pl_feedback_hdr((const uint8_t *)(ctlHdr + 1),
                                         (size_t)packetLength - sizeof(*ctlHdr),
                                         &enabled, sunshine ? metadata : NULL)) {
                    free(ctlHdr);
                    continue;
                }
                if (sunshine) {
                    memcpy(&hdrMetadata, metadata, sizeof(hdrMetadata));
                }
                hdrEnabled = enabled;
            }"""
    return code[:start] + replacement + code[end:]


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_feedback.h", native / "piulink_android_feedback.h")
    path = native / "ControlStream.c"
    code = path.read_text()
    anchor = '#include "piulink_fec.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected ControlStream include layout")
    code = code.replace(anchor, anchor + '\n#include "piulink_android_feedback.h"')
    path.write_text(hdr_feedback(async_callbacks(code)))
