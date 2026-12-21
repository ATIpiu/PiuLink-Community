package com.limelight.piulink;

import org.json.JSONObject;

/** Thin shim delegating codec selection & Tailscale detection to pure Rust ({@code android_app::policies}). */
public final class AutoCodecPolicy {
    private AutoCodecPolicy() { }

    public static boolean preferAv1(String host, int width, int height, boolean meteredNetwork) {
        try {
            JSONObject p = new JSONObject();
            p.put("host", host != null ? host : "");
            p.put("width", width);
            p.put("height", height);
            p.put("meteredNetwork", meteredNetwork);
            JSONObject res = new JSONObject(PiuLinkRustBridge.invoke("evalPreferAv1", p.toString()));
            if (res.optBoolean("ok", false) && res.optJSONObject("data") != null) {
                return res.optJSONObject("data").optBoolean("preferAv1", false);
            }
        } catch (Exception ignored) {
        }
        return meteredNetwork || (long) width * height > 1920L * 1080L;
    }

    static boolean isTailscaleAddress(String host) {
        try {
            JSONObject p = new JSONObject();
            p.put("host", host != null ? host : "");
            JSONObject res = new JSONObject(PiuLinkRustBridge.invoke("evalPreferAv1", p.toString()));
            if (res.optBoolean("ok", false) && res.optJSONObject("data") != null) {
                return res.optJSONObject("data").optBoolean("isTailscale", false);
            }
        } catch (Exception ignored) {
        }
        return false;
    }
}
