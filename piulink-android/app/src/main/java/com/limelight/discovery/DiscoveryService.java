package com.limelight.discovery;

import java.util.List;

import com.limelight.nvstream.mdns.CompositeMdnsDiscoveryAgent;
import com.limelight.nvstream.mdns.MdnsComputer;
import com.limelight.nvstream.mdns.MdnsDiscoveryAgent;
import com.limelight.nvstream.mdns.MdnsDiscoveryListener;
import com.limelight.nvstream.mdns.NsdManagerDiscoveryAgent;
import com.limelight.nvstream.mdns.RustMdnsDiscoveryAgent;

import android.app.Service;
import android.content.Intent;
import android.os.Binder;
import android.os.IBinder;

public class DiscoveryService extends Service {

    private MdnsDiscoveryAgent discoveryAgent;
    private volatile MdnsDiscoveryListener boundListener;

    public class DiscoveryBinder extends Binder {
        public void setListener(MdnsDiscoveryListener listener) {
            boundListener = listener;
        }

        public void startDiscovery(int queryIntervalMs) {
            discoveryAgent.startDiscovery(queryIntervalMs);
        }

        public void stopDiscovery() {
            discoveryAgent.stopDiscovery();
        }

        public List<MdnsComputer> getComputerSet() {
            return discoveryAgent.getComputerSet();
        }
    }

    @Override
    public void onCreate() {
        MdnsDiscoveryListener listener = new MdnsDiscoveryListener() {
            @Override
            public void notifyComputerAdded(MdnsComputer computer) {
                MdnsDiscoveryListener current = boundListener;
                if (current != null) current.notifyComputerAdded(computer);
            }

            @Override
            public void notifyDiscoveryFailure(Exception e) {
                MdnsDiscoveryListener current = boundListener;
                if (current != null) current.notifyDiscoveryFailure(e);
            }
        };

        discoveryAgent = new CompositeMdnsDiscoveryAgent(
                listener,
                l -> new RustMdnsDiscoveryAgent(getApplicationContext(), l),
                l -> new NsdManagerDiscoveryAgent(getApplicationContext(), l));
    }

    private final DiscoveryBinder binder = new DiscoveryBinder();

    @Override
    public IBinder onBind(Intent intent) {
        return binder;
    }

    @Override
    public boolean onUnbind(Intent intent) {
        discoveryAgent.stopDiscovery();
        boundListener = null;
        return false;
    }
}
