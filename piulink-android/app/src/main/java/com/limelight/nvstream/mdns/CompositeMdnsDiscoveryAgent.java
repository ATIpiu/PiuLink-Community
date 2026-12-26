package com.limelight.nvstream.mdns;

import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * Runs multiple {@link MdnsDiscoveryAgent} backends in parallel (e.g., pure-Rust multi-interface
 * mDNS + Android framework {@code NsdManager}) and deduplicates discovered hosts through a single
 * shared {@link MdnsDiscoveryAgent} computer set.
 */
public final class CompositeMdnsDiscoveryAgent extends MdnsDiscoveryAgent {
    public interface AgentFactory {
        MdnsDiscoveryAgent create(MdnsDiscoveryListener listener);
    }

    private final List<MdnsDiscoveryAgent> delegates = new ArrayList<>();

    public CompositeMdnsDiscoveryAgent(MdnsDiscoveryListener listener, AgentFactory... factories) {
        super(listener);
        MdnsDiscoveryListener mergingListener = new MdnsDiscoveryListener() {
            @Override
            public void notifyComputerAdded(MdnsComputer computer) {
                if (computer == null) return;
                InetAddress local = computer.getLocalAddress();
                Inet6Address v6Global = computer.getIpv6Address();
                Inet4Address[] v4Addrs = (local instanceof Inet4Address)
                        ? new Inet4Address[] { (Inet4Address) local }
                        : new Inet4Address[0];
                List<Inet6Address> v6List = new ArrayList<>(2);
                if (local instanceof Inet6Address) {
                    v6List.add((Inet6Address) local);
                }
                if (v6Global != null && !v6List.contains(v6Global)) {
                    v6List.add(v6Global);
                }
                reportNewComputer(
                        computer.getName(),
                        computer.getPort(),
                        v4Addrs,
                        v6List.toArray(new Inet6Address[0]));
            }

            @Override
            public void notifyDiscoveryFailure(Exception e) {
                if (CompositeMdnsDiscoveryAgent.this.listener != null) {
                    CompositeMdnsDiscoveryAgent.this.listener.notifyDiscoveryFailure(e);
                }
            }
        };

        if (factories != null) {
            for (AgentFactory factory : Arrays.asList(factories)) {
                if (factory != null) {
                    MdnsDiscoveryAgent agent = factory.create(mergingListener);
                    if (agent != null) {
                        delegates.add(agent);
                    }
                }
            }
        }
    }

    @Override
    public void startDiscovery(int discoveryIntervalMs) {
        for (MdnsDiscoveryAgent agent : delegates) {
            try {
                agent.startDiscovery(discoveryIntervalMs);
            } catch (Throwable ignored) {
            }
        }
    }

    @Override
    public void stopDiscovery() {
        for (MdnsDiscoveryAgent agent : delegates) {
            try {
                agent.stopDiscovery();
            } catch (Throwable ignored) {
            }
        }
    }
}
