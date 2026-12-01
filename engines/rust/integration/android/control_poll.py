from pathlib import Path
import shutil


def control_poll(code):
    start_marker = "        // Poll for new packets and process retransmissions"
    start = code.index("        // Compute the next time", code.index(start_marker))
    end = code.index("\n\n        if (err < 0)", start)
    replacement = """        // Compute the next time we need to wake up to handle the RTO timer or a ping.
        int plan = PL_CONTROL_WAIT_FOR_READABLE;
        if (err == 0) {
            waitTimeMs = pl_enet_wait(peer->nextTimeout, client->serviceTime, peer->pingInterval);
            plan = pl_control_poll_plan(disconnectPending, client->intercept != NULL);
        }
        PltUnlockMutex(&enetMutex);

        if (err == 0) {
            if (plan == PL_CONTROL_WAIT_FOR_READABLE) {
                // ENet's calculated timeout includes retransmissions and ping scheduling.
                enet_uint32 condition = ENET_SOCKET_WAIT_RECEIVE;
                enet_socket_wait(client->socket, &condition, waitTimeMs);
                continue;
            }

            PltLockMutex(&enetMutex);
            err = serviceEnetHost(client, &event, pl_control_poll_timeout(plan));
            int timeoutAction = pl_control_timeout_result(plan, err);
            if (timeoutAction == PL_CONTROL_REMOVE_DISCONNECT_INTERCEPT) {
                // No pending receives remain. Let ENet deliver the disconnect next.
                client->intercept = NULL;
                PltUnlockMutex(&enetMutex);
                continue;
            }
            if (timeoutAction == PL_CONTROL_TERMINATE_ON_TIMEOUT) {
                PltUnlockMutex(&enetMutex);
                Limelog("Disconnect event timeout expired\\n");
                ListenerCallbacks.connectionTerminated(-1);
                return;
            }
            PltUnlockMutex(&enetMutex);
        }"""
    return code[:start] + replacement + code[end:]


def integrate(native):
    wire = Path(__file__).resolve().parents[1] / "wire"
    shutil.copy2(wire / "android_control_poll.h", native / "piulink_android_control_poll.h")
    path = native / "ControlStream.c"
    code = path.read_text()
    anchor = '#include "piulink_fec.h"'
    if code.count(anchor) != 1:
        raise RuntimeError("Unexpected ControlStream include layout")
    if '#include "piulink_android_control_poll.h"' not in code:
        code = code.replace(anchor, anchor + '\n#include "piulink_android_control_poll.h"')
    path.write_text(control_poll(code))
