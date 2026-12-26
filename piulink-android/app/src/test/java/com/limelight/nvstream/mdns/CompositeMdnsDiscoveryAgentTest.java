package com.limelight.nvstream.mdns;

import org.junit.Test;

import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

public class CompositeMdnsDiscoveryAgentTest {

    private static final class FakeAgent extends MdnsDiscoveryAgent {
        final AtomicInteger startCount = new AtomicInteger();
        final AtomicInteger stopCount = new AtomicInteger();

        FakeAgent(MdnsDiscoveryListener listener) {
            super(listener);
        }

        @Override
        public void startDiscovery(int discoveryIntervalMs) {
            startCount.incrementAndGet();
        }

        @Override
        public void stopDiscovery() {
            stopCount.incrementAndGet();
        }

        void emitIpv4(String name, String ip, int port) throws Exception {
            Inet4Address v4 = (Inet4Address) InetAddress.getByName(ip);
            reportNewComputer(name, port, new Inet4Address[] { v4 }, new Inet6Address[0]);
        }
    }

    @Test
    public void mergesAndDeduplicatesHostsAcrossRustAndNsdDelegates() throws Exception {
        List<MdnsComputer> received = new ArrayList<>();
        final FakeAgent[] agents = new FakeAgent[2];

        CompositeMdnsDiscoveryAgent composite = new CompositeMdnsDiscoveryAgent(
                new MdnsDiscoveryListener() {
                    @Override
                    public void notifyComputerAdded(MdnsComputer computer) {
                        received.add(computer);
                    }

                    @Override
                    public void notifyDiscoveryFailure(Exception e) {
                    }
                },
                l -> {
                    agents[0] = new FakeAgent(l);
                    return agents[0];
                },
                l -> {
                    agents[1] = new FakeAgent(l);
                    return agents[1];
                });

        composite.startDiscovery(1000);
        assertEquals(1, agents[0].startCount.get());
        assertEquals(1, agents[1].startCount.get());

        // Both Rust mDNS and NsdManager discover the same PC on port 48989
        agents[0].emitIpv4("StudioPC", "192.168.1.42", 48989);
        agents[1].emitIpv4("StudioPC", "192.168.1.42", 48989);

        // NsdManager discovers a second PC that raw multicast missed
        agents[1].emitIpv4("Workstation", "192.168.1.88", 48989);

        assertEquals(2, received.size());
        assertEquals(2, composite.getComputerSet().size());
        assertEquals(48989, received.get(0).getPort());
        assertEquals("192.168.1.42", received.get(0).getLocalAddress().getHostAddress());
        assertEquals("192.168.1.88", received.get(1).getLocalAddress().getHostAddress());

        composite.stopDiscovery();
        assertEquals(1, agents[0].stopCount.get());
        assertEquals(1, agents[1].stopCount.get());
        assertTrue(composite.getComputerSet().size() == 2);
    }
}
