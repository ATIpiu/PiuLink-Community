fn main() {
    println!("cargo:rerun-if-changed=native/macos_shell.m");
    println!("cargo:rerun-if-changed=piulink_apple_app.h");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
        cc::Build::new()
            .file("native/macos_shell.m")
            .include(".")
            .flag("-fobjc-arc")
            .flag("-mmacosx-version-min=12.0")
            .flag("-Wall")
            .flag("-Wextra")
            .flag("-Werror")
            .compile("piulink_macos_shell");
        println!("cargo:rustc-link-lib=framework=Cocoa");
        println!("cargo:rustc-link-lib=framework=CoreImage");
        println!("cargo:rustc-link-lib=framework=WebKit");
        println!("cargo:rustc-link-lib=framework=ApplicationServices");
    }
}
