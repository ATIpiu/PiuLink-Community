package com.limelight.nvstream.mdns;

import android.content.Context;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.Build;

import com.limelight.LimeLog;
import com.limelight.nvstream.http.NvHTTP;

import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/**
 * Android framework {@link NsdManager}-backed mDNS discovery agent (zero third-party dependencies).
 * Discovers both {@code _nvstream._tcp} and {@code _piulink._tcp} services using Android's system
 * {@code mdnsd}, which succeeds even on OEM devices that filter raw app-process UDP 5353 multicast.
 */
public final class NsdManagerDiscoveryAgent extends MdnsDiscoveryAgent {
    private static final String[] SERVICE_TYPES = new String[] {
            "_nvstream._tcp.",
            "_piulink._tcp."
    };

    private final NsdManager nsdManager;
    private final Object listenerLock = new Object();
    private final HashMap<String, NsdManager.DiscoveryListener> pendingListeners = new HashMap<>();
    private final HashMap<String, NsdManager.DiscoveryListener> activeListeners = new HashMap<>();
    private final HashMap<String, Object> serviceInfoCallbacks = new HashMap<>();
    private final ArrayDeque<NsdServiceInfo> legacyResolveQueue = new ArrayDeque<>();
    private boolean legacyResolveInFlight = false;
    private boolean running = false;

    private final ThreadPoolExecutor executor = new ThreadPoolExecutor(
            1, 1, 10, TimeUnit.SECONDS, new LinkedBlockingQueue<>());

    public NsdManagerDiscoveryAgent(Context context, MdnsDiscoveryListener listener) {
        super(listener);
        this.nsdManager = context != null ? context.getSystemService(NsdManager.class) : null;
    }

    @Override
    public void startDiscovery(int discoveryIntervalMs) {
        synchronized (listenerLock) {
            if (nsdManager == null || running) {
                return;
            }
            running = true;
            for (String serviceType : SERVICE_TYPES) {
                if (pendingListeners.containsKey(serviceType) || activeListeners.containsKey(serviceType)) {
                    continue;
                }
                NsdManager.DiscoveryListener dl = createDiscoveryListener(serviceType);
                pendingListeners.put(serviceType, dl);
                try {
                    nsdManager.discoverServices(serviceType, NsdManager.PROTOCOL_DNS_SD, dl);
                } catch (Throwable t) {
                    pendingListeners.remove(serviceType);
                    LimeLog.warning("NSD: discoverServices failed for " + serviceType + ": " + t.getMessage());
                }
            }
        }
    }

    @Override
    public void stopDiscovery() {
        synchronized (listenerLock) {
            running = false;
            pendingListeners.clear();
            for (NsdManager.DiscoveryListener dl : activeListeners.values()) {
                if (nsdManager != null) {
                    try {
                        nsdManager.stopServiceDiscovery(dl);
                    } catch (Throwable ignored) {
                    }
                }
            }
            activeListeners.clear();
            legacyResolveQueue.clear();
            legacyResolveInFlight = false;

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE && nsdManager != null) {
                for (Object cb : serviceInfoCallbacks.values()) {
                    try {
                        nsdManager.unregisterServiceInfoCallback((NsdManager.ServiceInfoCallback) cb);
                    } catch (Throwable ignored) {
                    }
                }
            }
            serviceInfoCallbacks.clear();
        }
    }

    private NsdManager.DiscoveryListener createDiscoveryListener(final String serviceType) {
        return new NsdManager.DiscoveryListener() {
            @Override
            public void onStartDiscoveryFailed(String st, int errorCode) {
                LimeLog.warning("NSD: Start discovery failed (" + serviceType + "): " + errorCode);
                synchronized (listenerLock) {
                    if (pendingListeners.get(serviceType) == this) {
                        pendingListeners.remove(serviceType);
                    }
                }
            }

            @Override
            public void onStopDiscoveryFailed(String st, int errorCode) {
                LimeLog.warning("NSD: Stop discovery failed (" + serviceType + "): " + errorCode);
                synchronized (listenerLock) {
                    if (activeListeners.get(serviceType) == this) {
                        activeListeners.remove(serviceType);
                    }
                }
            }

            @Override
            public void onDiscoveryStarted(String st) {
                LimeLog.info("NSD: Service discovery started (" + serviceType + ")");
                synchronized (listenerLock) {
                    if (!running || pendingListeners.get(serviceType) != this) {
                        if (nsdManager != null) {
                            try {
                                nsdManager.stopServiceDiscovery(this);
                            } catch (Throwable ignored) {
                            }
                        }
                        return;
                    }
                    pendingListeners.remove(serviceType);
                    activeListeners.put(serviceType, this);
                }
            }

            @Override
            public void onDiscoveryStopped(String st) {
                LimeLog.info("NSD: Service discovery stopped (" + serviceType + ")");
                synchronized (listenerLock) {
                    if (activeListeners.get(serviceType) == this) {
                        activeListeners.remove(serviceType);
                    }
                }
            }

            @Override
            public void onServiceFound(NsdServiceInfo serviceInfo) {
                synchronized (listenerLock) {
                    if (!running || activeListeners.get(serviceType) != this) {
                        return;
                    }
                    LimeLog.info("NSD: Machine appeared: " + serviceInfo.getServiceName() + " (" + serviceType + ")");
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                        registerApi34ServiceCallback(serviceType, this, serviceInfo);
                    } else {
                        legacyResolveQueue.addLast(serviceInfo);
                        pumpLegacyResolveQueueLocked();
                    }
                }
            }

            @Override
            public void onServiceLost(NsdServiceInfo serviceInfo) {
                synchronized (listenerLock) {
                    if (activeListeners.get(serviceType) != this) {
                        return;
                    }
                    String serviceName = serviceInfo.getServiceName();
                    LimeLog.info("NSD: Machine lost: " + serviceName);
                    removeComputersByName(serviceName);
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                        Object prev = serviceInfoCallbacks.remove(serviceType + "|" + serviceName);
                        if (prev != null && nsdManager != null) {
                            try {
                                nsdManager.unregisterServiceInfoCallback((NsdManager.ServiceInfoCallback) prev);
                            } catch (Throwable ignored) {
                            }
                        }
                    }
                }
            }
        };
    }

    @android.annotation.TargetApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private void registerApi34ServiceCallback(
            String serviceType,
            NsdManager.DiscoveryListener owner,
            NsdServiceInfo serviceInfo) {
        final String key = serviceType + "|" + serviceInfo.getServiceName();
        NsdManager.ServiceInfoCallback callback = new NsdManager.ServiceInfoCallback() {
            @Override
            public void onServiceInfoCallbackRegistrationFailed(int errorCode) {
                LimeLog.warning("NSD: ServiceInfoCallback registration failed: " + errorCode);
            }

            @Override
            public void onServiceUpdated(NsdServiceInfo updated) {
                synchronized (listenerLock) {
                    if (!running || activeListeners.get(serviceType) != owner) {
                        return;
                    }
                }
                List<InetAddress> addrs = updated.getHostAddresses();
                if (addrs == null || addrs.isEmpty()) {
                    return;
                }
                reportResolved(updated.getServiceName(), updated.getPort(), addrs);
            }

            @Override
            public void onServiceLost() {
                removeComputersByName(serviceInfo.getServiceName());
            }

            @Override
            public void onServiceInfoCallbackUnregistered() {
            }
        };

        Object previous = serviceInfoCallbacks.put(key, callback);
        if (previous != null) {
            try {
                nsdManager.unregisterServiceInfoCallback((NsdManager.ServiceInfoCallback) previous);
            } catch (Throwable ignored) {
            }
        }
        try {
            nsdManager.registerServiceInfoCallback(serviceInfo, executor, callback);
        } catch (Throwable t) {
            serviceInfoCallbacks.remove(key);
            LimeLog.warning("NSD: registerServiceInfoCallback failed: " + t.getMessage());
        }
    }

    @SuppressWarnings("deprecation")
    private void pumpLegacyResolveQueueLocked() {
        if (!running || legacyResolveInFlight || nsdManager == null) {
            return;
        }
        NsdServiceInfo next = legacyResolveQueue.pollFirst();
        if (next == null) {
            return;
        }
        legacyResolveInFlight = true;
        try {
            nsdManager.resolveService(next, new NsdManager.ResolveListener() {
                @Override
                public void onResolveFailed(NsdServiceInfo serviceInfo, int errorCode) {
                    LimeLog.warning("NSD: resolveService failed for " +
                            (serviceInfo != null ? serviceInfo.getServiceName() : "?") + ": " + errorCode);
                    synchronized (listenerLock) {
                        legacyResolveInFlight = false;
                        pumpLegacyResolveQueueLocked();
                    }
                }

                @Override
                public void onServiceResolved(NsdServiceInfo resolved) {
                    try {
                        InetAddress host = resolved != null ? resolved.getHost() : null;
                        if (host != null) {
                            List<InetAddress> addrs = new ArrayList<>(1);
                            addrs.add(host);
                            reportResolved(resolved.getServiceName(), resolved.getPort(), addrs);
                        }
                    } finally {
                        synchronized (listenerLock) {
                            legacyResolveInFlight = false;
                            pumpLegacyResolveQueueLocked();
                        }
                    }
                }
            });
        } catch (Throwable t) {
            LimeLog.warning("NSD: resolveService threw: " + t.getMessage());
            legacyResolveInFlight = false;
            pumpLegacyResolveQueueLocked();
        }
    }

    private void reportResolved(String name, int port, List<InetAddress> addrs) {
        int resolvedPort = port > 0 ? port : NvHTTP.DEFAULT_HTTP_PORT;
        List<Inet4Address> v4 = new ArrayList<>();
        List<Inet6Address> v6 = new ArrayList<>();
        for (InetAddress addr : addrs) {
            if (addr instanceof Inet4Address) {
                v4.add((Inet4Address) addr);
            } else if (addr instanceof Inet6Address) {
                v6.add((Inet6Address) addr);
            }
        }
        if (v4.isEmpty() && v6.isEmpty()) {
            return;
        }
        String displayName = (name != null && !name.trim().isEmpty())
                ? name.trim()
                : (!v4.isEmpty() ? v4.get(0).getHostAddress() : v6.get(0).getHostAddress());
        reportNewComputer(
                displayName,
                resolvedPort,
                v4.toArray(new Inet4Address[0]),
                v6.toArray(new Inet6Address[0]));
    }
}
