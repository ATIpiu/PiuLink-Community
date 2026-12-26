package com.limelight.nvstream.mdns;

import android.content.Context;
import android.net.wifi.WifiManager;

import com.limelight.LimeLog;
import com.limelight.piulink.PiuLinkRustBridge;

import org.json.JSONArray;
import org.json.JSONObject;

import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Pure-Rust mDNS discovery agent backed by {@code android_app::discovery::scan_lan_hosts}.
 * Replaces both {@code JmDNSDiscoveryAgent} and {@code NsdManagerDiscoveryAgent}.
 */
public final class RustMdnsDiscoveryAgent extends MdnsDiscoveryAgent {
    private final Context appContext;
    private final AtomicBoolean running = new AtomicBoolean(false);
    private Thread workerThread;
    private WifiManager.MulticastLock multicastLock;

    public RustMdnsDiscoveryAgent(Context context, MdnsDiscoveryListener listener) {
        super(listener);
        this.appContext = context.getApplicationContext();
    }

    @Override
    public synchronized void startDiscovery(final int discoveryIntervalMs) {
        if (!running.compareAndSet(false, true)) {
            return;
        }
        acquireMulticastLock();
        final int interval = Math.max(1500, discoveryIntervalMs);
        workerThread = new Thread(() -> {
            LimeLog.info("RustMdnsDiscoveryAgent started (interval=" + interval + "ms)");
            while (running.get()) {
                try {
                    String raw = PiuLinkRustBridge.invoke("scanLanHosts", "{\"durationMs\":1200}");
                    JSONObject resp = new JSONObject(raw);
                    if (resp.optBoolean("ok", false)) {
                        JSONObject data = resp.optJSONObject("data");
                        JSONArray hosts = data != null ? data.optJSONArray("hosts") : null;
                        if (hosts != null) {
                            for (int i = 0; i < hosts.length(); i++) {
                                JSONObject h = hosts.optJSONObject(i);
                                if (h == null) continue;
                                String ip = h.optString("ip", "").trim();
                                int port = h.optInt("port", com.limelight.nvstream.http.NvHTTP.DEFAULT_HTTP_PORT);
                                if (port <= 0) {
                                    port = com.limelight.nvstream.http.NvHTTP.DEFAULT_HTTP_PORT;
                                }
                                String name = h.optString("hostname", ip).trim();
                                if (ip.isEmpty()) continue;
                                try {
                                    InetAddress addr = InetAddress.getByName(ip);
                                    if (addr instanceof Inet4Address) {
                                        reportNewComputer(
                                                name.isEmpty() ? ip : name,
                                                port,
                                                new Inet4Address[] { (Inet4Address) addr },
                                                new Inet6Address[0]);
                                    } else if (addr instanceof Inet6Address) {
                                        reportNewComputer(
                                                name.isEmpty() ? ip : name,
                                                port,
                                                new Inet4Address[0],
                                                new Inet6Address[] { (Inet6Address) addr });
                                    }
                                } catch (Exception ignored) {
                                }
                            }
                        }
                    }
                } catch (Exception e) {
                    LimeLog.warning("RustMdnsDiscoveryAgent scan error: " + e.getMessage());
                }
                if (!running.get()) break;
                try {
                    Thread.sleep(interval);
                } catch (InterruptedException e) {
                    break;
                }
            }
            releaseMulticastLock();
        }, "PiuLink-RustMdns");
        workerThread.setDaemon(true);
        workerThread.start();
    }

    @Override
    public synchronized void stopDiscovery() {
        running.set(false);
        if (workerThread != null) {
            workerThread.interrupt();
            workerThread = null;
        }
        releaseMulticastLock();
    }

    private void acquireMulticastLock() {
        try {
            WifiManager wifi = (WifiManager) appContext.getSystemService(Context.WIFI_SERVICE);
            if (wifi != null && multicastLock == null) {
                multicastLock = wifi.createMulticastLock("piulink-rust-mdns");
                multicastLock.setReferenceCounted(false);
                multicastLock.acquire();
            }
        } catch (Throwable ignored) {
        }
    }

    private void releaseMulticastLock() {
        try {
            if (multicastLock != null && multicastLock.isHeld()) {
                multicastLock.release();
            }
        } catch (Throwable ignored) {
        }
        multicastLock = null;
    }
}
