fn main() {
    println!("cargo:rerun-if-changed=src/gamepad_native.m");
    println!("cargo:rerun-if-changed=src/login_input.m");
    println!("cargo:rerun-if-changed=src/cursor_shape.m");
    println!("cargo:rerun-if-changed=src/input_source.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    cc::Build::new()
        .file("src/gamepad_native.m")
        .file("src/login_input.m")
        .file("src/cursor_shape.m")
        .file("src/input_source.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .flag("-mmacosx-version-min=12.0")
        .compile("piulink_gamepad_bridge");
    for framework in ["AppKit", "Carbon", "Foundation", "CoreFoundation", "IOKit", "Security", "CoreGraphics"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
