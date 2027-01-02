package com.limelight.piulink.transfer;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import com.limelight.LimeLog;

import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.Locale;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Encrypts per-host file transfer authorization tokens using AndroidKeyStore AES-256-GCM
 * and seamlessly migrates legacy plaintext SharedPreferences entries on read.
 */
final class FileTransferTokenStore {
    private static final String PREFS = "file_transfer";
    private static final String KEY_ALIAS = "piulink_file_transfer_token_v1";
    private static final String ANDROID_KEYSTORE = "AndroidKeyStore";
    private static final String TRANSFORMATION = "AES/GCM/NoPadding";
    private static final int IV_BYTES = 12;
    private static final int TAG_BITS = 128;

    private FileTransferTokenStore() {}

    static boolean hasAnyToken(Context context) {
        if (context == null) return false;
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M && SessionTransferTokens.INSTANCE.hasAny()) return true;
        return !context.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE).getAll().isEmpty();
    }

    static synchronized boolean saveToken(Context context, String hostUuid, String legacyHostAddress, String token) {
        if (context == null || hostUuid == null || hostUuid.trim().isEmpty() || token == null || token.isEmpty()) {
            return false;
        }
        SharedPreferences prefs = context.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        return saveToken(prefs, hostUuid, legacyHostAddress, token, Build.VERSION.SDK_INT < Build.VERSION_CODES.M);
    }

    static synchronized boolean saveToken(SharedPreferences prefs, String hostUuid, String legacyHostAddress,
                                          String token, boolean sessionOnly) {
        SharedPreferences.Editor editor = prefs.edit()
                .remove(legacyKey(hostUuid))
                .remove(legacyKey(hostUuid.toLowerCase(Locale.ROOT)));
        if (legacyHostAddress != null && !legacyHostAddress.isEmpty()) {
            editor.remove(legacyHostAddress + ":token").remove(legacyHostAddress + ":port");
        }
        if (sessionOnly) {
            // Only delete legacy plaintext for this authorized host. Never downgrade an encrypted entry.
            if (!editor.commit()) return false;
            SessionTransferTokens.INSTANCE.put(hostUuid, token);
            return true;
        }
        try {
            String encrypted = encrypt(hostUuid, token);
            editor.putString(encryptedKey(hostUuid), encrypted);
            return editor.commit();
        } catch (Exception error) {
            LimeLog.warning("FileTransferTokenStore: Keystore encryption failed: " + error.getMessage());
            return false;
        }
    }

    static synchronized String loadToken(Context context, String hostUuid) {
        if (context == null || hostUuid == null || hostUuid.trim().isEmpty()) {
            return null;
        }
        SharedPreferences prefs = context.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        return loadToken(prefs, hostUuid, Build.VERSION.SDK_INT < Build.VERSION_CODES.M);
    }

    static synchronized String loadToken(SharedPreferences prefs, String hostUuid, boolean sessionOnly) {
        if (sessionOnly) {
            String cached = SessionTransferTokens.INSTANCE.get(hostUuid);
            if (cached != null) return cached;
        }
        String encKey = encryptedKey(hostUuid);
        String encoded = prefs.getString(encKey, null);
        if (encoded != null && !encoded.isEmpty()) {
            if (sessionOnly) return null;
            try {
                return decrypt(hostUuid, encoded);
            } catch (Exception error) {
                LimeLog.warning("FileTransferTokenStore: failed to decrypt token: " + error.getMessage());
                return null;
            }
        }
        // Seamless migration from legacy plaintext key.
        String legacy = prefs.getString(legacyKey(hostUuid), null);
        if (legacy == null) {
            legacy = prefs.getString(legacyKey(hostUuid.toLowerCase(Locale.ROOT)), null);
        }
        if (legacy != null && !legacy.isEmpty()) {
            if (sessionOnly) return saveToken(prefs, hostUuid, null, legacy, true) ? legacy : null;
            try {
                String encrypted = encrypt(hostUuid, legacy);
                boolean committed = prefs.edit()
                        .putString(encKey, encrypted)
                        .remove(legacyKey(hostUuid))
                        .remove(legacyKey(hostUuid.toLowerCase(Locale.ROOT)))
                        .commit();
                if (committed) {
                    return legacy;
                }
                LimeLog.warning("FileTransferTokenStore: legacy token migration commit failed, preserving legacy token for retry");
            } catch (Exception error) {
                LimeLog.warning("FileTransferTokenStore: legacy token migration failed, preserving legacy token for retry: " + error.getMessage());
            }
            return null;
        }
        return null;
    }

    private static String normalizedUuid(String hostUuid) {
        return hostUuid.trim().toLowerCase(Locale.ROOT);
    }

    private static String legacyKey(String hostUuid) {
        return "host:" + hostUuid + ":token";
    }

    private static String encryptedKey(String hostUuid) {
        return "enc:host:" + normalizedUuid(hostUuid) + ":token";
    }

    private static String encrypt(String hostUuid, String plaintext) throws Exception {
        SecretKey key = getOrCreateKey();
        Cipher cipher = Cipher.getInstance(TRANSFORMATION);
        cipher.init(Cipher.ENCRYPT_MODE, key);
        cipher.updateAAD(normalizedUuid(hostUuid).getBytes(StandardCharsets.UTF_8));
        byte[] iv = cipher.getIV();
        if (iv == null || iv.length != IV_BYTES) {
            throw new IllegalStateException("Unexpected GCM IV length");
        }
        byte[] ciphertext = cipher.doFinal(plaintext.getBytes(StandardCharsets.UTF_8));
        byte[] combined = new byte[iv.length + ciphertext.length];
        System.arraycopy(iv, 0, combined, 0, iv.length);
        System.arraycopy(ciphertext, 0, combined, iv.length, ciphertext.length);
        return Base64.encodeToString(combined, Base64.NO_WRAP);
    }

    private static String decrypt(String hostUuid, String encoded) throws Exception {
        byte[] combined = Base64.decode(encoded, Base64.NO_WRAP);
        if (combined.length <= IV_BYTES) {
            return null;
        }
        SecretKey key = getExistingKey();
        if (key == null) {
            return null;
        }
        Cipher cipher = Cipher.getInstance(TRANSFORMATION);
        GCMParameterSpec spec = new GCMParameterSpec(TAG_BITS, combined, 0, IV_BYTES);
        cipher.init(Cipher.DECRYPT_MODE, key, spec);
        cipher.updateAAD(normalizedUuid(hostUuid).getBytes(StandardCharsets.UTF_8));
        byte[] plain = cipher.doFinal(combined, IV_BYTES, combined.length - IV_BYTES);
        String value = new String(plain, StandardCharsets.UTF_8);
        java.util.Arrays.fill(plain, (byte) 0);
        return value;
    }

    private static SecretKey getExistingKey() throws Exception {
        KeyStore ks = KeyStore.getInstance(ANDROID_KEYSTORE);
        ks.load(null);
        KeyStore.Entry entry = ks.getEntry(KEY_ALIAS, null);
        if (entry instanceof KeyStore.SecretKeyEntry) {
            return ((KeyStore.SecretKeyEntry) entry).getSecretKey();
        }
        return null;
    }

    private static SecretKey getOrCreateKey() throws Exception {
        SecretKey existing = getExistingKey();
        if (existing != null) {
            return existing;
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            throw new IllegalStateException("AndroidKeyStore AES requires API 23+");
        }
        KeyGenerator keyGenerator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE);
        keyGenerator.init(new KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return keyGenerator.generateKey();
    }
}
