package com.limelight.piulink;

final class AutoBitratePolicy {
    static final int MIN_BITRATE_KBPS = 3_000;

    private AutoBitratePolicy() {
    }

    static DisplayInventoryClient.Mode fitTvOutput(DisplayInventoryClient.Mode stream,
                                                    java.util.List<DisplayInventoryClient.Mode> outputs) {
        if (stream.width <= 0 || stream.height <= 0) return stream;
        double bestScale = 0;
        int bestFps = 0;
        for (DisplayInventoryClient.Mode output : outputs) {
            if (output.width <= 0 || output.height <= 0 || output.fps <= 0) continue;
            int fps = Math.min(stream.fps, output.fps);
            double scale = Math.min(1d, Math.min((double) output.width / stream.width,
                    (double) output.height / stream.height));
            if (fps > bestFps || (fps == bestFps && scale > bestScale)) {
                bestFps = fps;
                bestScale = scale;
            }
        }
        if (bestFps == 0 || (bestScale == 1 && bestFps == stream.fps)) return stream;
        return new DisplayInventoryClient.Mode(Math.max(2, (int) (stream.width * bestScale) & ~1),
                Math.max(2, (int) (stream.height * bestScale) & ~1), bestFps);
    }

    static DisplayInventoryClient.Mode physicalMode(String route, int width, int height,
                                                     boolean automatic, String preference, boolean saveData) {
        return physicalMode(route, width, height, 60, automatic, preference, saveData);
    }

    static DisplayInventoryClient.Mode physicalMode(String route, int width, int height, int configuredFps,
                                                     boolean automatic, String preference, boolean saveData) {
        try {
            org.json.JSONObject p = new org.json.JSONObject();
            p.put("route", route != null ? route : "local");
            p.put("width", width);
            p.put("height", height);
            p.put("fps", configuredFps);
            p.put("automatic", automatic);
            p.put("preference", preference != null ? preference : "balanced");
            p.put("saveData", saveData);
            org.json.JSONObject res = new org.json.JSONObject(PiuLinkRustBridge.invoke("evalPhysicalMode", p.toString()));
            if (res.optBoolean("ok", false) && res.optJSONObject("data") != null) {
                org.json.JSONObject d = res.optJSONObject("data");
                return new DisplayInventoryClient.Mode(
                        d.optInt("width", width),
                        d.optInt("height", height),
                        d.optInt("fps", configuredFps > 0 ? configuredFps : 60));
            }
        } catch (Exception ignored) {
        }
        return new DisplayInventoryClient.Mode(width, height, configuredFps > 0 ? configuredFps : 60);
    }

}
