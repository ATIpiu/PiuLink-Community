package com.limelight.nvstream.wol;

import com.limelight.LimeLog;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.piulink.PiuLinkRustBridge;

import org.json.JSONObject;

import java.io.IOException;
import java.util.LinkedHashSet;
import java.util.Set;

/**
 * Thin Android shim delegating Wake-on-LAN packet construction & transmission to pure Rust
 * ({@code piulink_client_app::send_wol} via {@link PiuLinkRustBridge}).
 */
public class WakeOnLanSender {
    private static final int[] STATIC_PORTS = new int[] { 9, 7, 47009 };

    public static void sendWolPacket(ComputerDetails computer) throws IOException {
        if (computer == null || computer.macAddress == null || computer.macAddress.trim().isEmpty()) {
            throw new IOException("Computer has no MAC address");
        }
        Set<String> targets = new LinkedHashSet<>();
        targets.add("255.255.255.255");
        for (ComputerDetails.AddressTuple addr : new ComputerDetails.AddressTuple[] {
                computer.localAddress, computer.remoteAddress,
                computer.manualAddress, computer.ipv6Address
        }) {
            if (addr != null && addr.address != null && !addr.address.trim().isEmpty()) {
                targets.add(addr.address.trim());
            }
        }
        int baseHttpPort = (computer.localAddress != null && computer.localAddress.port > 0)
                ? computer.localAddress.port
                : NvHTTP.DEFAULT_HTTP_PORT;
        boolean anySent = false;
        String lastError = null;
        for (String target : targets) {
            for (int port : STATIC_PORTS) {
                try {
                    String raw = PiuLinkRustBridge.nativeSendWol(computer.macAddress, target, port);
                    JSONObject obj = raw != null ? new JSONObject(raw) : null;
                    if (obj != null && obj.optBoolean("ok", false)) {
                        anySent = true;
                    } else if (obj != null) {
                        lastError = obj.optString("error", "WOL failed");
                    }
                } catch (Exception e) {
                    lastError = e.getMessage();
                }
            }
            int dynPort = (47998 - 47989) + baseHttpPort;
            if (dynPort >= 1 && dynPort <= 65535) {
                try {
                    String raw = PiuLinkRustBridge.nativeSendWol(computer.macAddress, target, dynPort);
                    JSONObject obj = raw != null ? new JSONObject(raw) : null;
                    if (obj != null && obj.optBoolean("ok", false)) {
                        anySent = true;
                    }
                } catch (Exception ignored) {
                }
            }
        }
        if (!anySent) {
            LimeLog.warning("Rust WOL failed for " + computer.name + ": " + lastError);
            throw new IOException(lastError != null ? lastError : "Unable to send WOL packet");
        }
        LimeLog.info("Rust WOL sent to " + computer.name + " (" + computer.macAddress + ")");
    }
}
