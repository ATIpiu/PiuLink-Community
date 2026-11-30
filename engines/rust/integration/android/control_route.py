from pathlib import Path
import shutil


def _replace_once(code, old, new, label):
    if code.count(old) != 1:
        raise RuntimeError("Unexpected Moonlight control route seam: " + label)
    return code.replace(old, new)


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_control_route.h", native / "piulink_android_control_route.h")
    path = native / "ControlStream.c"
    code = path.read_text()
    route_header = '#include "piulink_android_control_route.h"'
    if route_header not in code:
        code = _replace_once(
            code,
            '#include "piulink_fec.h"',
            '#include "piulink_fec.h"\n' + route_header,
            "header",
        )

    # The shared Rust feedback classifier now supplies the feedback kind with
    # the rest of the event route, so do not classify the same packet twice.
    start = code.index("static int asyncCallbackKind(")
    end = code.index("static uint16_t asyncCallbackController(", start)
    code = code[:start] + code[end:]
    start = code.index("static bool needsAsyncCallback(")
    end = code.index("static void queueAsyncCallback(", start)
    code = code[:start] + code[end:]
    code = _replace_once(
        code,
        "static void queueAsyncCallback(PNVCTL_ENET_PACKET_HEADER_V1 ctlHdr, int packetLength) {",
        "static void queueAsyncCallback(PNVCTL_ENET_PACKET_HEADER_V1 ctlHdr, int packetLength, int kind) {",
        "queue signature",
    )
    code = _replace_once(code, "    int kind = asyncCallbackKind(ctlHdr->type);\n", "", "queue classifier")

    code = _replace_once(
        code,
        "            // All below codepaths must free ctlHdr!!!\n",
        """            // All below codepaths must free ctlHdr!!!
            const uint16_t feedbackTypes[] = {
                (uint16_t)packetTypes[IDX_RUMBLE_DATA],
                (uint16_t)packetTypes[IDX_RUMBLE_TRIGGER_DATA],
                (uint16_t)packetTypes[IDX_SET_MOTION_EVENT],
                (uint16_t)packetTypes[IDX_SET_RGB_LED],
                (uint16_t)packetTypes[IDX_HDR_INFO]
            };
            PlAndroidControlRoute controlRoute = {0};
            if (!pl_android_control_route(ctlHdr->type, feedbackTypes,
                    (uint16_t)packetTypes[IDX_TERMINATION], 0x55A1, &controlRoute)) {
                free(ctlHdr);
                continue;
            }
""",
        "route call",
    )
    code = _replace_once(
        code,
        "            if (ctlHdr->type == 0x55A1 && packetLength == sizeof(*ctlHdr) + 8) {",
        "            if ((controlRoute.flags & PL_CONTROL_ROUTE_ACK) && packetLength == sizeof(*ctlHdr) + 8) {",
        "ack branch",
    )
    code = _replace_once(
        code,
        "            if (ctlHdr->type == packetTypes[IDX_HDR_INFO]) {",
        "            if (controlRoute.flags & PL_CONTROL_ROUTE_HDR) {",
        "HDR branch",
    )
    code = _replace_once(
        code,
        "            if (needsAsyncCallback(ctlHdr->type)) {\n                queueAsyncCallback(ctlHdr, packetLength);\n            }\n            else if (ctlHdr->type == packetTypes[IDX_TERMINATION]) {",
        "            if (controlRoute.flags & PL_CONTROL_ROUTE_ASYNC) {\n                queueAsyncCallback(ctlHdr, packetLength, controlRoute.feedback_kind);\n            }\n            else if (controlRoute.flags & PL_CONTROL_ROUTE_TERMINATION) {",
        "async / termination branch",
    )
    path.write_text(code)
