package com.limelight.nvstream.wol;

import static org.junit.Assert.*;
import android.content.Context;
import android.net.*;
import androidx.test.platform.app.InstrumentationRegistry;
import com.limelight.piulink.PiuLinkRustBridge;
import java.net.*;
import org.junit.Test;

public class WolNetworkDeviceTest {
    @Test public void boundUdpOnLoopbackKeepsProcessDefault() throws Exception {
        Context app = InstrumentationRegistry.getInstrumentation().getTargetContext();
        ConnectivityManager cm = (ConnectivityManager) app.getSystemService(Context.CONNECTIVITY_SERVICE);
        Network initial = cm.getBoundNetworkForProcess();
        Network network = cm.getActiveNetwork();
        assertNotNull(network);
        assertNull(PiuLinkRustBridge.nativeBuildWolPacket("invalid"));
        try (DatagramSocket receive = new DatagramSocket(0, InetAddress.getByName("127.0.0.1"))) {
            receive.setSoTimeout(1800);
            WakeOnLanSender.sendBound(network, "02:03:04:05:06:07", "127.0.0.1", receive.getLocalPort());
            DatagramPacket packet = new DatagramPacket(new byte[120], 120);
            receive.receive(packet);
            assertEquals(102, packet.getLength());
            for (int i = 0; i < 102; i++) assertEquals(i < 6 ? 255 : 2 + i % 6, packet.getData()[i] & 255);
        }
        assertEquals(initial, cm.getBoundNetworkForProcess());
    }
}
