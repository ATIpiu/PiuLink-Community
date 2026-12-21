package com.limelight.piulink.ssh;

import android.content.Context;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.AtomicFile;

import com.limelight.piulink.PiuLinkRustBridge;

import org.json.JSONObject;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.Arrays;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/** Private material is encrypted with a non-exportable Android Keystore wrapping key; keygen & pubkey run in pure Rust (russh). */
final class DeviceSshIdentity implements AutoCloseable {
    final byte[] privateKey;
    final String publicKey;
    private DeviceSshIdentity(byte[] key, String pub) { privateKey = key; publicKey = pub; }

    static synchronized DeviceSshIdentity load(Context context) throws Exception {
        if (android.os.Build.VERSION.SDK_INT < 23)
            throw new IOException("设备密钥登录需要 Android 6.0 或更新版本。");
        final String alias = "piulink-ssh-device-v1";
        KeyStore store = KeyStore.getInstance("AndroidKeyStore"); store.load(null);
        AtomicFile file = new AtomicFile(new File(context.getNoBackupFilesDir(), "ssh-device-v1"));
        if (!store.containsAlias(alias)) {
            if (file.getBaseFile().exists()) throw new IOException("SSH device key unavailable; restore device authorization");
            KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
            generator.init(new KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build());
            generator.generateKey();
        }
        SecretKey wrapping = (SecretKey) store.getKey(alias, null);
        byte[] plain;
        String pubKey;
        if (file.getBaseFile().exists()) {
            try (DataInputStream input = new DataInputStream(file.openRead())) {
                if (input.readInt() != 1) throw new IOException("Unsupported SSH key format");
                byte[] iv = new byte[12]; input.readFully(iv);
                int length = input.readInt();
                if (length < 16 || length > 65536) throw new IOException("Invalid SSH key file");
                byte[] encrypted = new byte[length]; input.readFully(encrypted);
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                cipher.init(Cipher.DECRYPT_MODE, wrapping, new GCMParameterSpec(128, iv));
                plain = cipher.doFinal(encrypted);
            }
            JSONObject rpc = new JSONObject();
            rpc.put("privatePem", new String(plain, StandardCharsets.UTF_8));
            rpc.put("comment", "PiuLink-phone");
            JSONObject resp = new JSONObject(PiuLinkRustBridge.invoke("sshPublicKeyFromPrivate", rpc.toString()));
            if (!resp.optBoolean("ok", false)) {
                Arrays.fill(plain, (byte) 0);
                throw new IOException(resp.optString("error", "Invalid SSH key"));
            }
            pubKey = resp.getJSONObject("data").getString("publicOpenssh").trim();
        } else {
            JSONObject rpc = new JSONObject().put("comment", "PiuLink-phone");
            JSONObject resp = new JSONObject(PiuLinkRustBridge.invoke("sshGenerateKeypair", rpc.toString()));
            if (!resp.optBoolean("ok", false)) {
                throw new IOException(resp.optString("error", "Rust SSH keygen failed"));
            }
            JSONObject data = resp.getJSONObject("data");
            plain = data.getString("privatePem").getBytes(StandardCharsets.UTF_8);
            pubKey = data.getString("publicOpenssh").trim();
            try {
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding"); cipher.init(Cipher.ENCRYPT_MODE, wrapping);
                byte[] encrypted = cipher.doFinal(plain);
                FileOutputStream stream = file.startWrite();
                try {
                    DataOutputStream output = new DataOutputStream(stream);
                    output.writeInt(1); output.write(cipher.getIV()); output.writeInt(encrypted.length); output.write(encrypted); output.flush();
                    file.finishWrite(stream);
                } catch (Exception e) { file.failWrite(stream); throw e; }
            } catch (Exception e) { Arrays.fill(plain, (byte) 0); throw e; }
        }
        return new DeviceSshIdentity(plain, pubKey);
    }

    @Override public void close() { Arrays.fill(privateKey, (byte) 0); }
}
