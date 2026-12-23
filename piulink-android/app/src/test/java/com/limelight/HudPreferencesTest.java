package com.limelight;

import android.content.SharedPreferences;

import org.junit.Test;

import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class HudPreferencesTest {
    @Test
    public void legacyBooleanFallsBackToOffOrSimpleAndMigrates() {
        MemoryPreferences prefs = new MemoryPreferences();
        prefs.edit().putBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, true).commit();
        assertEquals(HudPreferences.MODE_SIMPLE, HudPreferences.getMode(prefs));
        assertTrue(HudPreferences.isEnabled(prefs));

        HudPreferences.migrate(prefs);
        assertEquals("simple", prefs.getString(HudPreferences.KEY_HUD_MODE, null));
        assertTrue(prefs.getBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, false));

        MemoryPreferences offPrefs = new MemoryPreferences();
        offPrefs.edit().putBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, false).commit();
        HudPreferences.migrate(offPrefs);
        assertEquals("off", offPrefs.getString(HudPreferences.KEY_HUD_MODE, null));
        assertFalse(offPrefs.getBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, true));
    }

    @Test
    public void savedTriStateWinsAndRepairsStaleBooleanMirror() {
        MemoryPreferences prefs = new MemoryPreferences();
        prefs.edit()
                .putString(HudPreferences.KEY_HUD_MODE, "detailed")
                .putBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, false)
                .commit();

        assertEquals(HudPreferences.MODE_DETAILED, HudPreferences.getMode(prefs));
        assertTrue(HudPreferences.isEnabled(prefs));

        HudPreferences.migrate(prefs);
        assertTrue(prefs.getBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, false));
        assertEquals("detailed", prefs.getString(HudPreferences.KEY_HUD_MODE, null));
    }

    @Test
    public void setEnabledPreservesDetailedOtherwiseUsesSimple() {
        MemoryPreferences prefs = new MemoryPreferences();

        HudPreferences.setEnabled(prefs, true);
        assertEquals(HudPreferences.MODE_SIMPLE, HudPreferences.getMode(prefs));
        assertTrue(prefs.getBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, false));

        HudPreferences.setMode(prefs, HudPreferences.MODE_DETAILED);
        assertTrue(prefs.getBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, false));
        HudPreferences.setEnabled(prefs, true);
        assertEquals(HudPreferences.MODE_DETAILED, HudPreferences.getMode(prefs));

        HudPreferences.setEnabled(prefs, false);
        assertEquals(HudPreferences.MODE_OFF, HudPreferences.getMode(prefs));
        assertFalse(prefs.getBoolean(HudPreferences.KEY_ENABLE_PERF_OVERLAY, true));
    }

    private static final class MemoryPreferences implements SharedPreferences {
        private final Map<String, Object> values = new HashMap<>();

        @Override
        public Map<String, ?> getAll() {
            return new HashMap<>(values);
        }

        @Override
        public String getString(String key, String defValue) {
            Object value = values.get(key);
            return value instanceof String ? (String) value : defValue;
        }

        @SuppressWarnings("unchecked")
        @Override
        public Set<String> getStringSet(String key, Set<String> defValues) {
            Object value = values.get(key);
            return value instanceof Set ? new HashSet<>((Set<String>) value) : defValues;
        }

        @Override
        public int getInt(String key, int defValue) {
            Object value = values.get(key);
            return value instanceof Integer ? (Integer) value : defValue;
        }

        @Override
        public long getLong(String key, long defValue) {
            Object value = values.get(key);
            return value instanceof Long ? (Long) value : defValue;
        }

        @Override
        public float getFloat(String key, float defValue) {
            Object value = values.get(key);
            return value instanceof Float ? (Float) value : defValue;
        }

        @Override
        public boolean getBoolean(String key, boolean defValue) {
            Object value = values.get(key);
            return value instanceof Boolean ? (Boolean) value : defValue;
        }

        @Override
        public boolean contains(String key) {
            return values.containsKey(key);
        }

        @Override
        public Editor edit() {
            return new MemoryEditor();
        }

        @Override
        public void registerOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener listener) {
        }

        @Override
        public void unregisterOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener listener) {
        }

        private final class MemoryEditor implements Editor {
            private final Map<String, Object> pending = new HashMap<>();
            private final Set<String> removals = new HashSet<>();
            private boolean clear;

            @Override
            public Editor putString(String key, String value) {
                pending.put(key, value);
                return this;
            }

            @Override
            public Editor putStringSet(String key, Set<String> values) {
                pending.put(key, values == null ? null : new HashSet<>(values));
                return this;
            }

            @Override
            public Editor putInt(String key, int value) {
                pending.put(key, value);
                return this;
            }

            @Override
            public Editor putLong(String key, long value) {
                pending.put(key, value);
                return this;
            }

            @Override
            public Editor putFloat(String key, float value) {
                pending.put(key, value);
                return this;
            }

            @Override
            public Editor putBoolean(String key, boolean value) {
                pending.put(key, value);
                return this;
            }

            @Override
            public Editor remove(String key) {
                removals.add(key);
                pending.remove(key);
                return this;
            }

            @Override
            public Editor clear() {
                clear = true;
                pending.clear();
                return this;
            }

            @Override
            public boolean commit() {
                apply();
                return true;
            }

            @Override
            public void apply() {
                if (clear) {
                    values.clear();
                    clear = false;
                }
                for (String key : removals) {
                    values.remove(key);
                }
                removals.clear();
                for (Map.Entry<String, Object> entry : pending.entrySet()) {
                    if (entry.getValue() == null) {
                        values.remove(entry.getKey());
                    } else {
                        values.put(entry.getKey(), entry.getValue());
                    }
                }
                pending.clear();
            }
        }
    }
}