package com.limelight.computers;

import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;

import com.limelight.LimeLog;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;

import java.io.ByteArrayInputStream;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.LinkedList;
import java.util.List;

public class LegacyDatabaseReader3 {
    static final String COMPUTER_DB_NAME = "computers3.db";
    private static final String COMPUTER_TABLE_NAME = "Computers";

    private static final char ADDRESS_DELIMITER = ';';
    private static final char PORT_DELIMITER = '_';

    private static String readNonEmptyString(String input) {
        if (input == null || input.isEmpty()) {
            return null;
        }

        return input;
    }

    private static ComputerDetails.AddressTuple splitAddressToTuple(String input) {
        if (input == null) {
            return null;
        }

        String[] parts = input.split(""+PORT_DELIMITER, -1);
        if (parts.length == 0 || parts[0].isEmpty()) {
            return null;
        }
        if (parts.length == 1) {
            return new ComputerDetails.AddressTuple(parts[0], NvHTTP.DEFAULT_HTTP_PORT);
        }
        else {
            int port = NvHTTP.DEFAULT_HTTP_PORT;
            try {
                port = Integer.parseInt(parts[1]);
            } catch (NumberFormatException e) {
                LimeLog.warning("DB: Invalid legacy port '" + parts[1] + "', using default");
            }
            return new ComputerDetails.AddressTuple(parts[0], port);
        }
    }

    private static ComputerDetails getComputerFromCursor(Cursor c) {
        ComputerDetails details = new ComputerDetails();

        details.uuid = c.getString(0);
        details.name = c.getString(1);

        String rawAddresses = c.getString(2);
        if (rawAddresses != null) {
            String[] addresses = rawAddresses.split(""+ADDRESS_DELIMITER, -1);
            if (addresses.length > 0) {
                details.localAddress = splitAddressToTuple(readNonEmptyString(addresses[0]));
            }
            if (addresses.length > 1) {
                details.remoteAddress = splitAddressToTuple(readNonEmptyString(addresses[1]));
            }
            if (addresses.length > 2) {
                details.manualAddress = splitAddressToTuple(readNonEmptyString(addresses[2]));
            }
            if (addresses.length > 3) {
                details.ipv6Address = splitAddressToTuple(readNonEmptyString(addresses[3]));
            }
        }

        // External port is persisted in the remote address field
        if (details.remoteAddress != null) {
            details.externalPort = details.remoteAddress.port;
        }
        else {
            details.externalPort = NvHTTP.DEFAULT_HTTP_PORT;
        }

        details.macAddress = c.getString(3);

        try {
            byte[] derCertData = c.getBlob(4);

            if (derCertData != null) {
                details.serverCert = (X509Certificate) CertificateFactory.getInstance("X.509")
                        .generateCertificate(new ByteArrayInputStream(derCertData));
            }
        } catch (CertificateException e) {
            e.printStackTrace();
        }

        // This signifies we don't have dynamic state (like pair state)
        details.state = ComputerDetails.State.UNKNOWN;

        return details;
    }

    public static List<ComputerDetails> getAllComputers(SQLiteDatabase computerDb) {
        try (final Cursor c = computerDb.rawQuery("SELECT * FROM "+COMPUTER_TABLE_NAME, null)) {
            LinkedList<ComputerDetails> computerList = new LinkedList<>();
            while (c.moveToNext()) {
                ComputerDetails details;
                try {
                    details = getComputerFromCursor(c);
                } catch (RuntimeException e) {
                    LimeLog.warning("DB: Skipping malformed legacy v3 host row: " + e.getClass().getSimpleName());
                    continue;
                }

                // If a critical field is corrupt or missing, skip the database entry
                if (details == null || details.uuid == null || details.uuid.trim().isEmpty()) {
                    continue;
                }

                computerList.add(details);
            }

            return computerList;
        }
    }

    static List<ComputerDetails> readLegacy(Context c) {
        try (final SQLiteDatabase computerDb = SQLiteDatabase.openDatabase(
                c.getDatabasePath(COMPUTER_DB_NAME).getPath(),
                null, SQLiteDatabase.OPEN_READONLY,
                db -> com.limelight.LimeLog.warning("Unreadable legacy host database: " + COMPUTER_DB_NAME))
        ) {
            // Open the existing database
            return getAllComputers(computerDb);
        }
    }
}
