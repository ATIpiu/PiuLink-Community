fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        return;
    }

    println!("cargo:rerun-if-changed=native/macos_player_bridge.m");

    cc::Build::new()
        .file("native/macos_player_bridge.m")
        .flag("-fobjc-arc")
        .flag("-O2")
        .flag("-mmacosx-version-min=12.0")
        .flag("-Wno-deprecated-declarations")
        .compile("piulink_macos_player_native");

    for fw in [
        "VideoToolbox",
        "CoreMedia",
        "CoreVideo",
        "CoreFoundation",
        "AudioToolbox",
        "CoreAudio",
        "AudioUnit",
        "Cocoa",
        "QuartzCore",
        "CoreGraphics",
        "GameController",
        "CoreHaptics",
        "IOKit",
    ] {
        println!("cargo:rustc-link-lib=framework={fw}");
    }
}
