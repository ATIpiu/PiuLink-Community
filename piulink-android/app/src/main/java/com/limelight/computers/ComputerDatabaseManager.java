package com.limelight.computers;

import java.io.ByteArrayInputStream;
import java.security.cert.CertificateEncodingException;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.Arrays;
import java.util.LinkedList;
import java.util.List;
import java.util.Locale;

import com.limelight.LimeLog;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;

import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.database.sqlite.SQLiteException;

import org.json.JSONException;
import org.json.JSONObject;

public class ComputerDatabaseManager {
    private static final String COMPUTER_DB_NAME = "computers4.db";
    private static final String COMPUTER_TABLE_NAME = "Computers";
    private static final String COMPUTER_UUID_COLUMN_NAME = "UUID";
    private static final String COMPUTER_NAME_COLUMN_NAME = "ComputerName";
    private static final String ADDRESSES_COLUMN_NAME = "Addresses";
    private interface AddressFields {
        String LOCAL = "local";
        String REMOTE = "remote";
        String MANUAL = "manual";
        String IPv6 = "ipv6";

        String ADDRESS = "address";
        String PORT = "port";
    }

    private static final String MAC_ADDRESS_COLUMN_NAME = "MacAddress";
    private static final String SERVER_CERT_COLUMN_NAME = "ServerCert";

    private SQLiteDatabase computerDb;

    public ComputerDatabaseManager(Context c) {
        computerDb = c.openOrCreateDatabase(COMPUTER_DB_NAME, 0, null,
                db -> LimeLog.severe("Cannot open the saved host database"));
        try {
            initializeDb(c);
        } catch (RuntimeException failure) {
            computerDb.close();
            throw failure;
        }
    }

    public void close() {
        computerDb.close();
    }

    private void initializeDb(Context c) {
        // Create tables if they aren't already there
        computerDb.execSQL(String.format((Locale)null,
                "CREATE TABLE IF NOT EXISTS %s(%s TEXT PRIMARY KEY, %s TEXT NOT NULL, %s TEXT NOT NULL, %s TEXT, %s TEXT)",
                COMPUTER_TABLE_NAME, COMPUTER_UUID_COLUMN_NAME, COMPUTER_NAME_COLUMN_NAME,
                ADDRESSES_COLUMN_NAME, MAC_ADDRESS_COLUMN_NAME, SERVER_CERT_COLUMN_NAME));

        // Import the newest source first. Existing pairings always retain their identity.
        migrateLegacySources(Arrays.asList(
                legacySource(c, LegacyDatabaseReader3.COMPUTER_DB_NAME, LegacyDatabaseReader3::readLegacy),
                legacySource(c, LegacyDatabaseReader2.COMPUTER_DB_NAME, LegacyDatabaseReader2::readLegacy),
                legacySource(c, LegacyDatabaseReader.COMPUTER_DB_NAME, LegacyDatabaseReader::readLegacy)
        ), sqliteMigrationStore());
    }

    interface LegacyMigrationSource {
        String name();
        boolean exists();
        List<ComputerDetails> read();
        void delete();
    }

    interface LegacyMigrationStore {
        void runInTransaction(Runnable work);
        boolean isImported(String source);
        boolean hasComputer(String uuid);
        boolean saveComputer(ComputerDetails computer);
        void markImported(String source);
    }

    private LegacyMigrationSource legacySource(
            Context context, String source,
            java.util.function.Function<Context, List<ComputerDetails>> read) {
        return new LegacyMigrationSource() {
            @Override public String name() { return source; }
            @Override public boolean exists() { return context.getDatabasePath(source).isFile(); }
            @Override public List<ComputerDetails> read() { return read.apply(context); }
            @Override public void delete() { context.deleteDatabase(source); }
        };
    }

    private LegacyMigrationStore sqliteMigrationStore() {
        return new LegacyMigrationStore() {
            @Override
            public void runInTransaction(Runnable work) {
                computerDb.beginTransaction();
                try {
                    computerDb.execSQL("CREATE TABLE IF NOT EXISTS ImportedHostDatabases (source TEXT PRIMARY KEY)");
                    work.run();
                    computerDb.setTransactionSuccessful();
                } finally {
                    computerDb.endTransaction();
                }
            }

            @Override
            public boolean isImported(String source) {
                try (Cursor previous = computerDb.rawQuery(
                        "SELECT 1 FROM ImportedHostDatabases WHERE source=?", new String[] {source})) {
                    return previous.moveToFirst();
                }
            }

            @Override
            public boolean hasComputer(String uuid) {
                return getComputerByUUID(uuid) != null;
            }

            @Override
            public boolean saveComputer(ComputerDetails computer) {
                return updateComputer(computer);
            }

            @Override
            public void markImported(String source) {
                computerDb.execSQL("INSERT INTO ImportedHostDatabases VALUES (?)", new Object[] {source});
            }
        };
    }

    static void migrateLegacySources(List<LegacyMigrationSource> sources, LegacyMigrationStore store) {
        for (LegacyMigrationSource source : sources) {
            if (!migrateSource(source, store)) {
                // Stop before older legacy sources so a transient failure reading a newer
                // source cannot be overwritten or blocked by an older record on a later retry.
                break;
            }
        }
    }

    static boolean migrateSource(LegacyMigrationSource source, LegacyMigrationStore store) {
        if (!source.exists()) return true;
        final boolean[] readyToDelete = {false};
        try {
            store.runInTransaction(() -> {
                // Recheck under the database write lock in case another manager finished first.
                if (!source.exists()) return;
                if (!store.isImported(source.name())) {
                    List<ComputerDetails> computers = source.read();
                    if (computers == null) {
                        throw new IllegalStateException("Legacy host reader returned null for " + source.name());
                    }
                    for (ComputerDetails computer : computers) {
                        if (computer == null) continue;
                        String normalizedUuid = normalizeUuid(computer.uuid);
                        if (normalizedUuid == null || normalizedUuid.isEmpty()) continue;
                        if (computer.name == null) {
                            computer.name = "";
                        }
                        if (!store.hasComputer(normalizedUuid) && !store.saveComputer(computer)) {
                            throw new SQLiteException("Could not import a saved host");
                        }
                    }
                    store.markImported(source.name());
                }
                readyToDelete[0] = true;
            });
        } catch (RuntimeException unavailable) {
            LimeLog.warning("Keeping " + source.name() + " for another migration attempt: " +
                    unavailable.getClass().getSimpleName());
            return false;
        }
        if (readyToDelete[0]) {
            try {
                source.delete();
            } catch (RuntimeException deleteFailure) {
                LimeLog.warning("Imported " + source.name() + " but could not delete legacy file: " +
                        deleteFailure.getClass().getSimpleName());
            }
        }
        return true;
    }

    public void deleteComputer(ComputerDetails details) {
        if (details == null || details.uuid == null || details.uuid.trim().isEmpty()) {
            return;
        }
        computerDb.delete(COMPUTER_TABLE_NAME, COMPUTER_UUID_COLUMN_NAME+"=? COLLATE NOCASE", new String[]{details.uuid});
    }

    public static JSONObject tupleToJson(ComputerDetails.AddressTuple tuple) throws JSONException {
        if (tuple == null) {
            return null;
        }

        JSONObject json = new JSONObject();
        json.put(AddressFields.ADDRESS, tuple.address);
        json.put(AddressFields.PORT, tuple.port);

        return json;
    }

    public static ComputerDetails.AddressTuple tupleFromJson(JSONObject json, String name) throws JSONException {
        if (!json.has(name)) {
            return null;
        }

        JSONObject address = json.getJSONObject(name);
        return new ComputerDetails.AddressTuple(
                address.getString(AddressFields.ADDRESS), address.getInt(AddressFields.PORT));
    }

    static String normalizeUuid(String uuid) {
        return uuid == null ? null : uuid.trim().toLowerCase(Locale.ROOT);
    }

    public boolean updateComputer(ComputerDetails details) {
        String normalizedUuid = details == null ? null : normalizeUuid(details.uuid);
        if (normalizedUuid == null || normalizedUuid.isEmpty()) {
            return false;
        }
        ContentValues values = new ContentValues();
        values.put(COMPUTER_UUID_COLUMN_NAME, normalizedUuid);
        values.put(COMPUTER_NAME_COLUMN_NAME, details.name != null ? details.name : "");

        try {
            JSONObject addresses = new JSONObject();
            addresses.put(AddressFields.LOCAL, tupleToJson(details.localAddress));
            addresses.put(AddressFields.REMOTE, tupleToJson(details.remoteAddress));
            addresses.put(AddressFields.MANUAL, tupleToJson(details.manualAddress));
            addresses.put(AddressFields.IPv6, tupleToJson(details.ipv6Address));
            values.put(ADDRESSES_COLUMN_NAME, addresses.toString());
        } catch (JSONException e) {
            throw new RuntimeException(e);
        }

        values.put(MAC_ADDRESS_COLUMN_NAME, details.macAddress);
        try {
            if (details.serverCert != null) {
                values.put(SERVER_CERT_COLUMN_NAME, details.serverCert.getEncoded());
            }
            else {
                values.put(SERVER_CERT_COLUMN_NAME, (byte[])null);
            }
        } catch (CertificateEncodingException e) {
            LimeLog.warning("ComputerDatabaseManager.updateComputer failed to encode server certificate for "
                    + normalizedUuid + ": " + e.getMessage());
            return false;
        }
        computerDb.beginTransaction();
        try {
            // Remove any legacy case-variant row so CONFLICT_REPLACE on BINARY PK never duplicates it.
            computerDb.delete(
                    COMPUTER_TABLE_NAME,
                    COMPUTER_UUID_COLUMN_NAME + "=? COLLATE NOCASE AND " + COMPUTER_UUID_COLUMN_NAME + "!=?",
                    new String[]{normalizedUuid, normalizedUuid});
            boolean ok = -1 != computerDb.insertWithOnConflict(
                    COMPUTER_TABLE_NAME, null, values, SQLiteDatabase.CONFLICT_REPLACE);
            if (ok) {
                computerDb.setTransactionSuccessful();
            }
            return ok;
        } finally {
            computerDb.endTransaction();
        }
    }

    private ComputerDetails getComputerFromCursor(Cursor c) {
        ComputerDetails details = new ComputerDetails();

        details.uuid = c.getString(0);
        details.name = c.getString(1);
        try {
            JSONObject addresses = new JSONObject(c.getString(2));
            details.localAddress = tupleFromJson(addresses, AddressFields.LOCAL);
            details.remoteAddress = tupleFromJson(addresses, AddressFields.REMOTE);
            details.manualAddress = tupleFromJson(addresses, AddressFields.MANUAL);
            details.ipv6Address = tupleFromJson(addresses, AddressFields.IPv6);
        } catch (JSONException e) {
            throw new RuntimeException(e);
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
            LimeLog.warning("ComputerDatabaseManager.getComputerFromCursor failed to decode server cert: " + e.getMessage());
        }

        // This signifies we don't have dynamic state (like pair state)
        details.state = ComputerDetails.State.UNKNOWN;

        return details;
    }

    public List<ComputerDetails> getAllComputers() {
        try (final Cursor c = computerDb.rawQuery("SELECT * FROM "+COMPUTER_TABLE_NAME, null)) {
            LinkedList<ComputerDetails> computerList = new LinkedList<>();
            while (c.moveToNext()) {
                try {
                    computerList.add(getComputerFromCursor(c));
                } catch (RuntimeException badRow) {
                    // One unreadable row (e.g. truncated Addresses JSON) must not
                    // block the whole list or the legacy migration chain.
                    LimeLog.warning("Skipping unreadable computer row: " +
                            badRow.getClass().getSimpleName());
                }
            }
            return computerList;
        }
    }

    /**
     * Get a computer by name
     * NOTE: It is perfectly valid for multiple computers to have the same name,
     * this function will only return the first one it finds.
     * Consider using getComputerByUUID instead.
     * @param name The name of the computer
     * @see ComputerDatabaseManager#getComputerByUUID(String) for alternative.
     * @return The computer details, or null if no computer with that name exists
     */
    public ComputerDetails getComputerByName(String name) {
        try (final Cursor c = computerDb.query(
                COMPUTER_TABLE_NAME, null, COMPUTER_NAME_COLUMN_NAME+"=?",
                new String[]{ name }, null, null, null)
        ) {
            if (!c.moveToFirst()) {
                // No matching computer
                return null;
            }

            try {
                return getComputerFromCursor(c);
            } catch (RuntimeException badRow) {
                LimeLog.warning("Skipping unreadable computer row in getComputerByName: " +
                        badRow.getClass().getSimpleName());
                return null;
            }
        }
    }

    /**
     * Get a computer by UUID
     * @param uuid The UUID of the computer
     * @see ComputerDatabaseManager#getComputerByName(String) for alternative.
     * @return The computer details, or null if no computer with that UUID exists
     */
    public ComputerDetails getComputerByUUID(String uuid) {
        try (final Cursor c = computerDb.query(
                COMPUTER_TABLE_NAME, null, COMPUTER_UUID_COLUMN_NAME+"=? COLLATE NOCASE",
                new String[]{ uuid }, null, null, null)
        ) {
            if (!c.moveToFirst()) {
                // No matching computer
                return null;
            }

            try {
                return getComputerFromCursor(c);
            } catch (RuntimeException badRow) {
                LimeLog.warning("Skipping unreadable computer row in getComputerByUUID: " +
                        badRow.getClass().getSimpleName());
                return null;
            }
        }
    }

    public ComputerDetails getComputerByServerCert(X509Certificate cert) {
        return findComputerByServerCert(getAllComputers(), cert);
    }

    static ComputerDetails findComputerByServerCert(List<ComputerDetails> computers, X509Certificate cert) {
        if (computers == null || cert == null) {
            return null;
        }
        byte[] target;
        try {
            target = cert.getEncoded();
        } catch (CertificateEncodingException e) {
            return null;
        }
        for (ComputerDetails candidate : computers) {
            if (candidate == null || candidate.serverCert == null) {
                continue;
            }
            try {
                if (Arrays.equals(target, candidate.serverCert.getEncoded())) {
                    return candidate;
                }
            } catch (CertificateEncodingException ignored) {
            }
        }
        return null;
    }
}
