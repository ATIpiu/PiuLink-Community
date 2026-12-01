use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=PIULINK_FRAME_PROBE_SDK");
    println!("cargo:rerun-if-env-changed=PIULINK_FRAME_PROBE_CC");
    println!("cargo:rerun-if-changed=encoder_layout.c");
    let sdk = std::env::var_os("PIULINK_FRAME_PROBE_SDK")
        .expect("set PIULINK_FRAME_PROBE_SDK to the exact FFmpeg SDK Library directory");
    let sdk = PathBuf::from(sdk);
    println!("cargo:rerun-if-changed={}", sdk.join("include").display());
    for library in ["avcodec.lib", "avutil.lib"] {
        println!(
            "cargo:rerun-if-changed={}",
            sdk.join("lib").join(library).display()
        );
    }
    println!(
        "cargo:rustc-link-search=native={}",
        sdk.join("lib").display()
    );
    let cc = PathBuf::from(
        env::var_os("PIULINK_FRAME_PROBE_CC")
            .expect("set PIULINK_FRAME_PROBE_CC to the local x64 UCRT gcc.exe"),
    );
    let system_path = env::var_os("PATH").unwrap_or_default();
    let compiler_path = env::join_paths(
        cc.parent()
            .into_iter()
            .map(PathBuf::from)
            .chain(env::split_paths(&system_path)),
    )
    .expect("create C compiler path");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let layout = out.join("encoder-layout.exe");
    let status = Command::new(cc)
        .env("PATH", compiler_path)
        .args(["-std=c11", "-static", "-I"])
        .arg(sdk.join("include"))
        .args(["encoder_layout.c", "-o"])
        .arg(&layout)
        .status()
        .expect("start exact-SDK C layout probe");
    assert!(status.success(), "compile exact-SDK C layout probe");
    let result = Command::new(layout).output().expect("run C layout probe");
    assert!(result.status.success(), "C layout probe exit");
    fs::write(out.join("encoder_layout.rs"), result.stdout).expect("write encoder ABI constants");
}
