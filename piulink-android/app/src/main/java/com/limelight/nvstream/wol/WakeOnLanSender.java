package com.limelight.nvstream.wol;

import android.content.Context;
import android.net.Network;
import com.limelight.utils.NetHelper;
import com.limelight.LimeLog;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.piulink.PiuLinkRustBridge;

import org.json.JSONObject;

import java.io.IOException;
import java.util.LinkedHashSet;
import java.util.Set;

/** Rust builds every packet. A confirmed directly attached LAN gets a per-socket Android route. */
public class WakeOnLanSender {
    private static final int[] STATIC_PORTS = new int[] { 9, 7, 47009 };

    static void sendBound(Network network, String mac, String target, int port) throws IOException {
        if (android.os.Build.VERSION.SDK_INT < 22) throw new IOException("UDP network binding unavailable");
        byte[] data = PiuLinkRustBridge.nativeBuildWolPacket(mac);
        if (data == null) throw new IOException("Invalid wake address");
        try (java.net.DatagramSocket socket = new java.net.DatagramSocket(null)) {
            network.bindSocket(socket);
            socket.setBroadcast(true);
            java.net.InetAddress destination = network.getByName(NetHelper.stripIpv6Zone(target));
            socket.send(new java.net.DatagramPacket(data, data.length, destination, port));
        }
    }

    public static void sendWolPacket(Context context, ComputerDetails computer) throws IOException {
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
        Set<Integer> ports = new LinkedHashSet<>();
        for (int port : STATIC_PORTS) ports.add(port);
        int dynamicPort = baseHttpPort + 9;
        if (dynamicPort >= 1 && dynamicPort <= 65535) ports.add(dynamicPort);
        boolean vpn = NetHelper.isActiveNetworkVpn(context);
        for (String target : targets) {
            boolean broadcast = "255.255.255.255".equals(target);
            String route = broadcast && computer.localAddress != null ? computer.localAddress.address : target;
            // Never bypass the default VPN for a name that could resolve differently on the underlay.
            Network direct = vpn && route != null && android.util.Patterns.IP_ADDRESS.matcher(
                    NetHelper.stripIpv6Zone(route)).matches()
                    ? NetHelper.getBindableLocalNetworkForAddress(context, route) : null;
            if (vpn && broadcast && direct == null) continue;
            for (int port : ports) {
                try {
                    if (direct != null) {
                        sendBound(direct, computer.macAddress, target, port);
                        anySent = true;
                    } else {
                        String raw = PiuLinkRustBridge.nativeSendWol(computer.macAddress, target, port);
                        JSONObject obj = raw != null ? new JSONObject(raw) : null;
                        if (obj != null && obj.optBoolean("ok", false)) anySent = true;
                        else if (obj != null) lastError = obj.optString("error", "WOL failed");
                    }
                } catch (Exception e) {
                    lastError = e.getMessage();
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
