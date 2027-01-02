package com.limelight.piulink.transfer;

import android.os.CancellationSignal;
import android.os.OperationCanceledException;
import com.limelight.nvstream.http.ComputerDetails;
import java.io.*;
import org.junit.Test;
import static org.junit.Assert.*;

public class TransferIsolationDeviceTest {
    @Test public void cancellationDuringReadDiscardsLateBytes() throws Exception {
        CancellationSignal cancel = new CancellationSignal();
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        InputStream input = new ByteArrayInputStream(new byte[70000]) {
            @Override public int read(byte[] data, int off, int size) {
                int n = super.read(data, off, size);
                if (pos > 65536) cancel.cancel();
                return n;
            }
        };
        try {
            RemoteFileBrowserClient.copyDownload(input, output, 70000, null, cancel);
            fail("expected cancellation");
        } catch (OperationCanceledException expected) {}
        assertEquals(65536, output.size());
    }

    @Test public void truncatedAndOverlongDownloadsCannotCommit() throws Exception {
        for (int total : new int[]{0, 50, 300}) {
            try {
                RemoteFileBrowserClient.copyDownload(new ByteArrayInputStream(new byte[100]),
                        new ByteArrayOutputStream(), total, null, new CancellationSignal());
                fail("incorrect length");
            } catch (IOException expected) {}
        }
        assertEquals(100, RemoteFileBrowserClient.copyDownload(new ByteArrayInputStream(new byte[100]),
                new ByteArrayOutputStream(), -1, null, new CancellationSignal()));
    }

    @Test public void reverseRecoveryOnlyUsesThePairedSender() throws Exception {
        assertEquals("127.8.7.6", FileTransferClient.recoveryHost("127.0.0.1", "approved", id -> {
            assertEquals("approved", id);
            return new ComputerDetails.AddressTuple("127.8.7.6", 48989);
        }));
        assertEquals("192.0.2.4", FileTransferClient.recoveryHost("192.0.2.4", "approved", id -> {
            throw new AssertionError("unexpected tunnel lookup");
        }));
        try {
            FileTransferClient.recoveryHost("127.0.0.1", "other", id -> null);
            fail("missing tunnel");
        } catch (IOException expected) {}
    }
}
