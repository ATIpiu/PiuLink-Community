package com.limelight.nvstream.mdns;

import org.junit.Test;

import java.lang.reflect.Method;
import java.net.InetAddress;
import java.net.NetworkInterface;

import javax.jmdns.NetworkTopologyDiscovery;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

public class JmDNSDiscoveryAgentTest {

    @Test
    public void registersCustomNetworkTopologyDiscoveryDelegate() throws Exception {
        // Trigger static initializer of JmDNSDiscoveryAgent
        Class.forName(JmDNSDiscoveryAgent.class.getName());

        NetworkTopologyDiscovery discovery = NetworkTopologyDiscovery.Factory.getInstance();
        assertTrue(
                "Expected JmDNS NetworkTopologyDiscovery.Factory to use MyNetworkTopologyDiscovery, got " +
                        discovery.getClass().getName(),
                discovery instanceof JmDNSDiscoveryAgent.MyNetworkTopologyDiscovery
        );

        Method override = JmDNSDiscoveryAgent.MyNetworkTopologyDiscovery.class.getDeclaredMethod(
                "useInetAddress", NetworkInterface.class, InetAddress.class);
        assertNotNull("MyNetworkTopologyDiscovery must override useInetAddress", override);
        assertEquals(JmDNSDiscoveryAgent.MyNetworkTopologyDiscovery.class, override.getDeclaringClass());
    }

    @Test
    public void allowsUpNonLoopbackInterfaceEvenWhenMulticastFlagIsFalse() {
        assertTrue(
                "Interfaces that are up and non-loopback must be used even if supportsMulticast() is false",
                JmDNSDiscoveryAgent.shouldUseInterface(true, false, false)
        );
        assertTrue(JmDNSDiscoveryAgent.shouldUseInterface(true, false, true));
        assertFalse(JmDNSDiscoveryAgent.shouldUseInterface(false, false, true));
        assertFalse(JmDNSDiscoveryAgent.shouldUseInterface(true, true, true));
    }
}
