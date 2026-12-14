package com.limelight.computers;

import com.limelight.nvstream.http.ComputerDetails;

import org.junit.Test;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

public class ComputerDatabaseMigrationTest {
    private static ComputerDetails host(String uuid, String name) {
        ComputerDetails details = new ComputerDetails();
        details.uuid = uuid;
        details.name = name;
        return details;
    }

    private static final class InMemoryMigrationStore implements ComputerDatabaseManager.LegacyMigrationStore {
        final Map<String, ComputerDetails> committedHosts = new HashMap<>();
        final Set<String> committedImports = new HashSet<>();
        private Map<String, ComputerDetails> txHosts;
        private Set<String> txImports;
        boolean failSave;

        @Override
        public void runInTransaction(Runnable work) {
            txHosts = new HashMap<>(committedHosts);
            txImports = new HashSet<>(committedImports);
            try {
                work.run();
                committedHosts.clear();
                committedHosts.putAll(txHosts);
                committedImports.clear();
                committedImports.addAll(txImports);
            } finally {
                txHosts = null;
                txImports = null;
            }
        }

        @Override
        public boolean isImported(String source) {
            return txImports.contains(source);
        }

        @Override
        public boolean hasComputer(String uuid) {
            return txHosts.containsKey(uuid.toLowerCase());
        }

        @Override
        public boolean saveComputer(ComputerDetails computer) {
            if (failSave) {
                return false;
            }
            txHosts.put(computer.uuid.toLowerCase(), computer);
            return true;
        }

        @Override
        public void markImported(String source) {
            txImports.add(source);
        }
    }

    private static final class FakeLegacySource implements ComputerDatabaseManager.LegacyMigrationSource {
        final String sourceName;
        boolean present = true;
        boolean failRead;
        int readCalls;
        int deleteCalls;
        List<ComputerDetails> records;

        FakeLegacySource(String sourceName, List<ComputerDetails> records) {
            this.sourceName = sourceName;
            this.records = records;
        }

        @Override public String name() { return sourceName; }
        @Override public boolean exists() { return present; }

        @Override
        public List<ComputerDetails> read() {
            readCalls++;
            if (failRead) {
                throw new RuntimeException("transient legacy DB lock");
            }
            return records;
        }

        @Override
        public void delete() {
            deleteCalls++;
            present = false;
        }
    }

    @Test
    public void newerLegacyReadFailureDoesNotMarkDeleteOrAllowOlderOverwrite() {
        InMemoryMigrationStore store = new InMemoryMigrationStore();
        FakeLegacySource v3 = new FakeLegacySource(
                LegacyDatabaseReader3.COMPUTER_DB_NAME,
                Collections.singletonList(host("uuid-1", "Newer-V3-Host")));
        v3.failRead = true;
        FakeLegacySource v2 = new FakeLegacySource(
                LegacyDatabaseReader2.COMPUTER_DB_NAME,
                Arrays.asList(host("uuid-1", "Older-V2-Host"), host("uuid-2", "Legacy-Only-Host")));

        ComputerDatabaseManager.migrateLegacySources(Arrays.asList(v3, v2), store);

        assertTrue("Failed newer source must remain on disk", v3.present);
        assertEquals(0, v3.deleteCalls);
        assertFalse("Failed newer source must not be marked imported",
                store.committedImports.contains(v3.name()));
        assertEquals("Older source must not be read while newer source failed", 0, v2.readCalls);
        assertTrue("Older source must remain on disk until newer source succeeds", v2.present);
        assertNull("Older record must not be imported before newer source recovers",
                store.committedHosts.get("uuid-1"));

        // Later recovery succeeds: v3 imports first, then v2 fills only missing UUIDs.
        v3.failRead = false;
        ComputerDatabaseManager.migrateLegacySources(Arrays.asList(v3, v2), store);

        assertFalse(v3.present);
        assertFalse(v2.present);
        assertEquals(1, v3.deleteCalls);
        assertEquals(1, v2.deleteCalls);
        assertTrue(store.committedImports.contains(v3.name()));
        assertTrue(store.committedImports.contains(v2.name()));
        assertNotNull(store.committedHosts.get("uuid-1"));
        assertEquals("Newer-V3-Host", store.committedHosts.get("uuid-1").name);
        assertNotNull(store.committedHosts.get("uuid-2"));
        assertEquals("Legacy-Only-Host", store.committedHosts.get("uuid-2").name);
    }

    @Test
    public void missingNewerSourceAllowsOlderSourceMigration() {
        InMemoryMigrationStore store = new InMemoryMigrationStore();
        FakeLegacySource v3 = new FakeLegacySource(
                LegacyDatabaseReader3.COMPUTER_DB_NAME,
                Collections.singletonList(host("uuid-1", "Newer-V3-Host")));
        v3.present = false;
        FakeLegacySource v2 = new FakeLegacySource(
                LegacyDatabaseReader2.COMPUTER_DB_NAME,
                Collections.singletonList(host("uuid-1", "Older-V2-Host")));

        ComputerDatabaseManager.migrateLegacySources(Arrays.asList(v3, v2), store);

        assertEquals(0, v3.readCalls);
        assertEquals(1, v2.readCalls);
        assertFalse(v2.present);
        assertEquals("Older-V2-Host", store.committedHosts.get("uuid-1").name);
    }

    @Test
    public void saveFailureRollsBackWithoutDeletingOrContinuingToOlderSources() {
        InMemoryMigrationStore store = new InMemoryMigrationStore();
        store.failSave = true;
        FakeLegacySource v3 = new FakeLegacySource(
                LegacyDatabaseReader3.COMPUTER_DB_NAME,
                Collections.singletonList(host("uuid-1", "Newer-V3-Host")));
        FakeLegacySource v2 = new FakeLegacySource(
                LegacyDatabaseReader2.COMPUTER_DB_NAME,
                Collections.singletonList(host("uuid-2", "Older-V2-Host")));

        ComputerDatabaseManager.migrateLegacySources(Arrays.asList(v3, v2), store);

        assertTrue(v3.present);
        assertFalse(store.committedImports.contains(v3.name()));
        assertEquals(0, v2.readCalls);
        assertTrue(store.committedHosts.isEmpty());
    }
}
