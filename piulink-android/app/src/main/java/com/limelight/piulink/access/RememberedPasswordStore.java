package com.limelight.piulink.access;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import java.nio.charset.StandardCharsets;
import java.security.KeyStore;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Per-host remembered access password store encrypted via AndroidKeyStore AES-256-GCM.
 */
public final class RememberedPasswordStore {
    private static final String PREFS_NAME = "piulink_remembered_access_passwords";
    private static final String KEY_ALIAS = "piulink_remembered_pwd_aes_v1";
    private static final String ANDROID_KEYSTORE = "AndroidKeyStore";
    private static final String TRANSFORMATION = "AES/GCM/NoPadding";
    private static final String PREFIX_V1 = "v1:";
    private static final int GCM_IV_BYTES = 12;
    private static final int GCM_TAG_BITS = 128;

    private RememberedPasswordStore() {}

    private static String normalizeKey(String hostUuid) {
        if (hostUuid == null) return "";
        return hostUuid.trim().toLowerCase(java.util.Locale.ROOT);
    }

    private static boolean isValidPassword(String password) {
        if (password == null) return false;
        String trimmed = password.trim();
        if (trimmed.isEmpty() || trimmed.length() > 128) return false;
        for (int i = 0; i < trimmed.length(); i++) {
            char c = trimmed.charAt(i);
            if (c < 0x20 || c == 0x7f) return false;
        }
        return true;
    }

    private static SecretKey getOrCreateKey() throws Exception {
        KeyStore ks = KeyStore.getInstance(ANDROID_KEYSTORE);
        ks.load(null);
        if (ks.containsAlias(KEY_ALIAS)) {
            KeyStore.Entry entry = ks.getEntry(KEY_ALIAS, null);
            if (entry instanceof KeyStore.SecretKeyEntry) {
                return ((KeyStore.SecretKeyEntry) entry).getSecretKey();
            }
        }
        KeyGenerator gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE);
        gen.init(new KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return gen.generateKey();
    }

    public static void save(Context context, String hostUuid, String password) {
        if (context == null) return;
        String key = normalizeKey(hostUuid);
        if (key.isEmpty() || !isValidPassword(password)) return;
        String trimmed = password.trim();
        try {
            SecretKey secretKey = getOrCreateKey();
            Cipher cipher = Cipher.getInstance(TRANSFORMATION);
            cipher.init(Cipher.ENCRYPT_MODE, secretKey);
            byte[] iv = cipher.getIV();
            byte[] ct = cipher.doFinal(trimmed.getBytes(StandardCharsets.UTF_8));
            byte[] combined = new byte[iv.length + ct.length];
            System.arraycopy(iv, 0, combined, 0, iv.length);
            System.arraycopy(ct, 0, combined, iv.length, ct.length);
            String encoded = PREFIX_V1 + Base64.encodeToString(combined, Base64.NO_WRAP);
            SharedPreferences prefs = context.getApplicationContext()
                    .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
            prefs.edit().putString(key, encoded).apply();
        } catch (Exception ignored) {
            // Do not store plaintext if Keystore encryption fails.
        }
    }

    public static String load(Context context, String hostUuid) {
        if (context == null) return null;
        String key = normalizeKey(hostUuid);
        if (key.isEmpty()) return null;
        SharedPreferences prefs = context.getApplicationContext()
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        String stored = prefs.getString(key, null);
        if (stored == null || !stored.startsWith(PREFIX_V1)) return null;
        try {
            byte[] combined = Base64.decode(stored.substring(PREFIX_V1.length()), Base64.NO_WRAP);
            if (combined.length <= GCM_IV_BYTES) return null;
            byte[] iv = new byte[GCM_IV_BYTES];
            byte[] ct = new byte[combined.length - GCM_IV_BYTES];
            System.arraycopy(combined, 0, iv, 0, GCM_IV_BYTES);
            System.arraycopy(combined, GCM_IV_BYTES, ct, 0, ct.length);
            SecretKey secretKey = getOrCreateKey();
            Cipher cipher = Cipher.getInstance(TRANSFORMATION);
            cipher.init(Cipher.DECRYPT_MODE, secretKey, new GCMParameterSpec(GCM_TAG_BITS, iv));
            String plain = new String(cipher.doFinal(ct), StandardCharsets.UTF_8);
            return isValidPassword(plain) ? plain.trim() : null;
        } catch (Exception ignored) {
            prefs.edit().remove(key).apply();
            return null;
        }
    }

    public static void clear(Context context, String hostUuid) {
        if (context == null) return;
        String key = normalizeKey(hostUuid);
        if (key.isEmpty()) return;
        SharedPreferences prefs = context.getApplicationContext()
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        prefs.edit().remove(key).apply();
    }
}
