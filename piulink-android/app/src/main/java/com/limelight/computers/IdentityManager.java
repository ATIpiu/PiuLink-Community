package com.limelight.computers;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.Locale;

import com.limelight.LimeLog;

import android.content.Context;

public class IdentityManager {
    private static final String UNIQUE_ID_FILE_NAME = "uniqueid";
    private static final int UID_SIZE_IN_BYTES = 8;
    private static final int UID_HEX_LENGTH = UID_SIZE_IN_BYTES * 2;
    private static final int WRITE_RETRY_ATTEMPTS = 3;
    private static final Object LOCK = new Object();

    private final String uniqueId;

    public IdentityManager(Context c) {
        this(c.getFilesDir());
    }

    IdentityManager(File filesDir) {
        synchronized (LOCK) {
            String loaded = loadUniqueId(filesDir);
            if (loaded == null) {
                loaded = generateNewUniqueId(filesDir);
            }
            uniqueId = loaded;
        }

        LimeLog.info("UID is now: " + uniqueId);
    }

    public String getUniqueId() {
        return uniqueId;
    }

    private static boolean isValidUniqueId(String value) {
        if (value == null || value.length() != UID_HEX_LENGTH) {
            return false;
        }
        for (int i = 0; i < value.length(); i++) {
            char ch = value.charAt(i);
            boolean hex = (ch >= '0' && ch <= '9')
                    || (ch >= 'a' && ch <= 'f')
                    || (ch >= 'A' && ch <= 'F');
            if (!hex) {
                return false;
            }
        }
        return true;
    }

    private static String loadUniqueId(File filesDir) {
        File file = new File(filesDir, UNIQUE_ID_FILE_NAME);
        char[] uid = new char[UID_HEX_LENGTH];
        LimeLog.info("Reading UID from disk");
        try (InputStreamReader reader = new InputStreamReader(new FileInputStream(file), StandardCharsets.US_ASCII)) {
            int read = 0;
            while (read < UID_HEX_LENGTH) {
                int n = reader.read(uid, read, UID_HEX_LENGTH - read);
                if (n == -1) {
                    break;
                }
                read += n;
            }
            if (read != UID_HEX_LENGTH) {
                LimeLog.severe("UID file data is truncated");
                return null;
            }
            String value = new String(uid);
            if (!isValidUniqueId(value)) {
                LimeLog.severe("UID file data is invalid");
                return null;
            }
            return value.toLowerCase(Locale.ROOT);
        } catch (FileNotFoundException e) {
            LimeLog.info("No UID file found");
            return null;
        } catch (IOException e) {
            LimeLog.severe("Error while reading UID file");
            e.printStackTrace();
            return null;
        }
    }

    private static String generateNewUniqueId(File filesDir) {
        LimeLog.info("Generating new UID");
        String uidStr = String.format(Locale.ROOT, "%016x", new SecureRandom().nextLong());
        File target = new File(filesDir, UNIQUE_ID_FILE_NAME);
        File temp = new File(filesDir, UNIQUE_ID_FILE_NAME + ".tmp");
        IOException lastError = null;
        for (int attempt = 1; attempt <= WRITE_RETRY_ATTEMPTS; attempt++) {
            try {
                if (filesDir != null && !filesDir.exists() && !filesDir.mkdirs() && !filesDir.isDirectory()) {
                    throw new IOException("Unable to create identity directory: " + filesDir);
                }
                try (FileOutputStream out = new FileOutputStream(temp)) {
                    out.write(uidStr.getBytes(StandardCharsets.US_ASCII));
                    out.getFD().sync();
                }
                if (target.exists() && !target.delete()) {
                    throw new IOException("Unable to replace existing UID file: " + target);
                }
                if (!temp.renameTo(target)) {
                    throw new IOException("Unable to commit UID file: " + target);
                }
                LimeLog.info("UID written to disk");
                return uidStr;
            } catch (IOException e) {
                lastError = e;
                temp.delete();
                LimeLog.severe("Error while writing UID file (attempt " + attempt + "/" + WRITE_RETRY_ATTEMPTS + ")");
            }
        }
        throw new IllegalStateException("Unable to persist client unique ID", lastError);
    }
}
