package com.limelight.piulink.host;

import android.content.Context;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.util.Log;

/**
 * Advertises the embedded Android PiuLink Host over LAN via mDNS ({@code _nvstream._tcp.}).
 */
public final class HostMdnsAdvertiser {
    private static final String TAG = "HostMdnsAdvertiser";
    public static final String SERVICE_TYPE = "_nvstream._tcp.";

    private final NsdManager nsdManager;
    private NsdManager.RegistrationListener registrationListener;
    private volatile boolean registered = false;
    private volatile String registeredServiceName = null;

    public HostMdnsAdvertiser(Context context) {
        Context appContext = context != null ? context.getApplicationContext() : null;
        this.nsdManager = appContext != null
                ? (NsdManager) appContext.getSystemService(Context.NSD_SERVICE)
                : null;
    }

    public synchronized boolean start(String serviceName, int port) {
        if (nsdManager == null) {
            Log.w(TAG, "NsdManager unavailable; skipping mDNS advertisement");
            return false;
        }
        if (port <= 0 || port > 65535) {
            Log.w(TAG, "Invalid mDNS port: " + port);
            return false;
        }

        stop();

        String safeName = (serviceName != null && !serviceName.trim().isEmpty())
                ? serviceName.trim()
                : "PiuLink-Android";

        NsdServiceInfo serviceInfo = new NsdServiceInfo();
        serviceInfo.setServiceName(safeName);
        serviceInfo.setServiceType(SERVICE_TYPE);
        serviceInfo.setPort(port);

        NsdManager.RegistrationListener listener = new NsdManager.RegistrationListener() {
            @Override
            public void onServiceRegistered(NsdServiceInfo info) {
                // NsdManager resolves name conflicts automatically and reports the final name here.
                registeredServiceName = info != null ? info.getServiceName() : safeName;
                registered = true;
                Log.i(TAG, "mDNS service registered: " + registeredServiceName + " (" + SERVICE_TYPE + ":" + port + ")");
            }

            @Override
            public void onRegistrationFailed(NsdServiceInfo info, int errorCode) {
                registered = false;
                Log.w(TAG, "mDNS registration failed for " + safeName + ", errorCode=" + errorCode);
            }

            @Override
            public void onServiceUnregistered(NsdServiceInfo info) {
                registered = false;
                registeredServiceName = null;
                Log.i(TAG, "mDNS service unregistered");
            }

            @Override
            public void onUnregistrationFailed(NsdServiceInfo info, int errorCode) {
                registered = false;
                Log.w(TAG, "mDNS unregistration failed, errorCode=" + errorCode);
            }
        };

        try {
            registrationListener = listener;
            nsdManager.registerService(serviceInfo, NsdManager.PROTOCOL_DNS_SD, listener);
            return true;
        } catch (Throwable t) {
            registrationListener = null;
            registered = false;
            Log.e(TAG, "Failed to register mDNS service", t);
            return false;
        }
    }

    public synchronized void stop() {
        if (nsdManager == null || registrationListener == null) {
            registered = false;
            registeredServiceName = null;
            return;
        }
        NsdManager.RegistrationListener listener = registrationListener;
        registrationListener = null;
        registered = false;
        registeredServiceName = null;
        try {
            nsdManager.unregisterService(listener);
        } catch (Throwable t) {
            Log.w(TAG, "Failed to unregister mDNS service", t);
        }
    }

    public boolean isRegistered() {
        return registered;
    }

    public String getRegisteredServiceName() {
        return registeredServiceName;
    }
}
