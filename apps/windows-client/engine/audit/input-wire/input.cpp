#include "Input.h"
#include "piulink_fec.h"
#include "constants.inc"

#include <windows.h>
#include <cstdio>
#include <cstdlib>
#include <string>

#define BE16(v) __builtin_bswap16(static_cast<uint16_t>(v))
#define BE32(v) __builtin_bswap32(static_cast<uint32_t>(v))
#define LE16(v) static_cast<uint16_t>(v)
#define LE32(v) static_cast<uint32_t>(v)
#define IS_SUNSHINE() sunshine
#define ENET_PACKET_FLAG_RELIABLE 1

#ifdef RUST_INPUT
#include "bindings.inc"
#endif

struct PacketHolder {
    union {
        NV_INPUT_HEADER header;
        NV_KEYBOARD_PACKET keyboard;
        NV_REL_MOUSE_MOVE_PACKET mouseMoveRel;
        NV_ABS_MOUSE_MOVE_PACKET mouseMoveAbs;
        NV_MOUSE_BUTTON_PACKET mouseButton;
        NV_SCROLL_PACKET scroll;
        SS_HSCROLL_PACKET hscroll;
        NV_CONTROLLER_PACKET controller;
        NV_MULTI_CONTROLLER_PACKET multiController;
    } packet{};
    unsigned channelId{};
    unsigned enetPacketFlags{};
};

using PPACKET_HOLDER = PacketHolder*;
static int AppVersionQuad[4];
static bool sunshine;
static bool initialized = true;
static PacketHolder controllerHolder;
static PPACKET_HOLDER allocatePacketHolder(int) {
    controllerHolder = {};
    return &controllerHolder;
}
[[maybe_unused]] static void freePacketHolder(PPACKET_HOLDER) {}

static void print(const void* packet, size_t length) {
    const auto* bytes = static_cast<const uint8_t*>(packet);
    for (size_t i = 0; i < length; i++) std::printf("%02x", bytes[i]);
    std::puts("");
}

#include "controller.inc"

int main(int argc, char** argv) {
    if (argc < 5) return 2;
    const auto number = [argv](int i) { return static_cast<int32_t>(std::strtoll(argv[i], nullptr, 0)); };
    const std::string operation = argv[1];
    AppVersionQuad[0] = number(2);
    sunshine = number(3) != 0;
    PacketHolder storage{};
    auto* holder = &storage;
    if (operation == "key") {
        short keyCode = number(4);
        char keyAction = number(5), modifiers = number(6), flags = number(7);
#include "keyboard.inc"
        print(&holder->packet.keyboard, sizeof(NV_KEYBOARD_PACKET));
    } else if (operation == "relative") {
        struct { int32_t deltaX, deltaY; } currentRelativeMouseState{number(4), number(5)};
        holder->packet.mouseMoveRel.header.size = BE32(sizeof(NV_REL_MOUSE_MOVE_PACKET) - sizeof(uint32_t));
        holder->packet.mouseMoveRel.header.magic = LE32(AppVersionQuad[0] >= 5 ? MOUSE_MOVE_REL_MAGIC_GEN5 : MOUSE_MOVE_REL_MAGIC);
        while (currentRelativeMouseState.deltaX || currentRelativeMouseState.deltaY) {
#include "relative.inc"
            std::printf("%d ", more);
            print(&holder->packet.mouseMoveRel, sizeof(NV_REL_MOUSE_MOVE_PACKET));
        }
    } else if (operation == "absolute") {
        struct { int32_t x, y, width, height; } currentAbsoluteMouseState{number(4), number(5), number(6), number(7)};
        holder->packet.mouseMoveAbs.header.size = BE32(sizeof(NV_ABS_MOUSE_MOVE_PACKET) - sizeof(uint32_t));
        holder->packet.mouseMoveAbs.header.magic = LE32(MOUSE_MOVE_ABS_MAGIC);
        holder->packet.mouseMoveAbs.unused = 0;
#include "absolute.inc"
        print(&holder->packet.mouseMoveAbs, sizeof(NV_ABS_MOUSE_MOVE_PACKET));
    } else if (operation == "button") {
        char action = number(4), button = number(5);
#include "button.inc"
        print(&holder->packet.mouseButton, sizeof(NV_MOUSE_BUTTON_PACKET));
    } else if (operation == "vertical") {
        short scrollAmount = number(4);
#include "vertical.inc"
        print(&holder->packet.scroll, sizeof(NV_SCROLL_PACKET));
    } else if (operation == "horizontal") {
        short scrollAmount = number(4);
#include "horizontal.inc"
        print(&holder->packet.hscroll, sizeof(SS_HSCROLL_PACKET));
    } else if (operation == "pad" || operation == "merge") {
        if (sendControllerEventInternal(number(4), number(5), number(6), 17, 255, -32768, 32767, 12, -14) != 0) return 1;
        if (operation == "pad") {
            std::printf("%u %u ", controllerHolder.channelId, controllerHolder.enetPacketFlags);
            print(&controllerHolder.packet, BE32(controllerHolder.packet.header.size) + 4);
        } else {
            auto first = controllerHolder.packet.multiController;
            if (sendControllerEventInternal(number(7), number(8), number(9), 33, 0, 19, -31, 0, 1) != 0) return 1;
            auto* origPkt = &first;
            auto* newPkt = &controllerHolder.packet.multiController;
            bool mergedPacket = false;
            do {
#include "merge.inc"
                mergedPacket = true;
            } while (false);
            std::printf("%d ", mergedPacket);
            print(origPkt, sizeof(*origPkt));
        }
    } else {
        return 2;
    }
}
