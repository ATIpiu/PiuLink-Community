//! Unified `PiuLinkRustApp` JNI bindings backed by `piulink-client-app`,
//! `aaudio`, and `mediacodec_ndk`.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use jni::{
    objects::{JClass, JString},
    sys::{jboolean, jint, jstring, JNI_FALSE, JNI_TRUE},
    JNIEnv,
};
use piulink_client_app::{
    build_wol_packet, send_wol, ComputerRecord, ComputerRegistry, StreamPrefs, VideoCodecPref,
    WOL_PACKET_LEN,
};
use serde::Serialize;

use crate::{aaudio, bridge, mediacodec_ndk};

struct RustAppState {
    data_dir: Option<PathBuf>,
    registry: ComputerRegistry,
    prefs: StreamPrefs,
}

impl RustAppState {
    fn new() -> Self {
        Self {
            data_dir: None,
            registry: ComputerRegistry::new(),
            prefs: StreamPrefs::default(),
        }
    }

    fn init_dir(&mut self, dir: PathBuf) {
        let reg_path = dir.join("piulink_computers.json");
        let prefs_path = dir.join("piulink_prefs.json");
        if let Ok(reg) = ComputerRegistry::load_from_file(&reg_path) {
            self.registry = reg;
        }
        if let Ok(prefs) = StreamPrefs::load_from_file(&prefs_path) {
            self.prefs = prefs;
        }
        self.data_dir = Some(dir);
    }
}

static APP_STATE: OnceLock<Mutex<RustAppState>> = OnceLock::new();

fn app_state() -> &'static Mutex<RustAppState> {
    APP_STATE.get_or_init(|| Mutex::new(RustAppState::new()))
}

fn jstr(env: &mut JNIEnv<'_>, s: &JString<'_>) -> Option<String> {
    if s.is_null() {
        return None;
    }
    match env.get_string(s) {
        Ok(val) => Some(val.into()),
        Err(_) => {
            let _ = env.exception_clear();
            None
        }
    }
}

fn return_jstring(env: &mut JNIEnv<'_>, text: &str) -> jstring {
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CapabilityProbeReport {
    core_version: &'static str,
    data_dir: Option<String>,
    computer_count: usize,
    aaudio: aaudio::AAudioCapabilities,
    mediacodec_ndk: mediacodec_ndk::MediaCodecNdkCapabilities,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpResult {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes_sent: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeProbeCapabilities<
    'local,
>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    data_dir: JString<'local>,
) -> jstring {
    let dir_opt = jstr(&mut env, &data_dir).filter(|s| !s.trim().is_empty());
    let computer_count = {
        let mut guard = app_state().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref dir) = dir_opt {
            guard.init_dir(PathBuf::from(dir));
        }
        guard.registry.len()
    };

    let report = CapabilityProbeReport {
        core_version: env!("CARGO_PKG_VERSION"),
        data_dir: dir_opt,
        computer_count,
        aaudio: aaudio::probe_aaudio(),
        mediacodec_ndk: mediacodec_ndk::probe_mediacodec_ndk(),
    };
    let json = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_string());
    return_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeListComputers<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
) -> jstring {
    let json = {
        let guard = app_state().lock().unwrap_or_else(|e| e.into_inner());
        guard.registry.to_json().unwrap_or_else(|_| "{}".to_string())
    };
    return_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeUpsertComputer<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    record_json: JString<'local>,
) -> jstring {
    let Some(raw) = jstr(&mut env, &record_json) else {
        let res = serde_json::to_string(&OpResult {
            ok: false,
            bytes_sent: None,
            error: Some("null recordJson".into()),
        })
        .unwrap_or_default();
        return return_jstring(&mut env, &res);
    };

    let outcome = (|| -> anyhow::Result<()> {
        let record: ComputerRecord = serde_json::from_str(&raw)?;
        let mut guard = app_state().lock().unwrap_or_else(|e| e.into_inner());
        let mut next_registry = guard.registry.clone();
        next_registry.upsert(record)?;
        if let Some(dir) = &guard.data_dir {
            next_registry.save_to_file(&dir.join("piulink_computers.json"))?;
        }
        guard.registry = next_registry;
        Ok(())
    })();

    let res = match outcome {
        Ok(()) => OpResult {
            ok: true,
            bytes_sent: None,
            error: None,
        },
        Err(err) => OpResult {
            ok: false,
            bytes_sent: None,
            error: Some(err.to_string()),
        },
    };
    let json = serde_json::to_string(&res).unwrap_or_default();
    return_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeRemoveComputer<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    uuid: JString<'local>,
) -> jboolean {
    let Some(id) = jstr(&mut env, &uuid) else {
        return JNI_FALSE;
    };
    let mut guard = app_state().lock().unwrap_or_else(|e| e.into_inner());
    let mut next_registry = guard.registry.clone();
    let removed = next_registry.remove(&id).is_some();
    if removed {
        if let Some(dir) = &guard.data_dir {
            if next_registry
                .save_to_file(&dir.join("piulink_computers.json"))
                .is_err()
            {
                return JNI_FALSE;
            }
        }
        guard.registry = next_registry;
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeGetStreamPrefs<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
) -> jstring {
    let json = {
        let guard = app_state().lock().unwrap_or_else(|e| e.into_inner());
        guard.prefs.to_json().unwrap_or_else(|_| "{}".to_string())
    };
    return_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeSaveStreamPrefs<
    'local,
>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    prefs_json: JString<'local>,
) -> jstring {
    let Some(raw) = jstr(&mut env, &prefs_json) else {
        let res = serde_json::to_string(&OpResult {
            ok: false,
            bytes_sent: None,
            error: Some("null prefsJson".into()),
        })
        .unwrap_or_default();
        return return_jstring(&mut env, &res);
    };

    let outcome = (|| -> anyhow::Result<()> {
        let prefs = StreamPrefs::from_json(&raw)?;
        let mut guard = app_state().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = &guard.data_dir {
            prefs.save_to_file(&dir.join("piulink_prefs.json"))?;
        }
        guard.prefs = prefs;
        Ok(())
    })();

    let res = match outcome {
        Ok(()) => OpResult {
            ok: true,
            bytes_sent: None,
            error: None,
        },
        Err(err) => OpResult {
            ok: false,
            bytes_sent: None,
            error: Some(err.to_string()),
        },
    };
    let json = serde_json::to_string(&res).unwrap_or_default();
    return_jstring(&mut env, &json)
}

/// Android Network.bindSocket selects a per-packet route without changing the process default.
#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeBuildWolPacket<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    mac: JString<'local>,
) -> jni::sys::jbyteArray {
    let mac = jstr(&mut env, &mac).unwrap_or_default();
    let Ok(packet) = build_wol_packet(&mac) else {
        return std::ptr::null_mut();
    };
    env.byte_array_from_slice(&packet)
        .map(|bytes| bytes.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeSendWol<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    mac: JString<'local>,
    target_host: JString<'local>,
    port: jint,
) -> jstring {
    let mac_str = jstr(&mut env, &mac).unwrap_or_default();
    let host_str = jstr(&mut env, &target_host).unwrap_or_default();
    if !(1..=u16::MAX as i32).contains(&port) {
        let res = OpResult {
            ok: false,
            bytes_sent: None,
            error: Some(format!("WOL port out of range (1..=65535): {port}")),
        };
        let json = serde_json::to_string(&res).unwrap_or_default();
        return return_jstring(&mut env, &json);
    }
    let port_u16 = port as u16;

    let res = match send_wol(&mac_str, &host_str, port_u16) {
        Ok(bytes) => OpResult {
            ok: true,
            bytes_sent: Some(bytes),
            error: None,
        },
        Err(err) => OpResult {
            ok: false,
            bytes_sent: None,
            error: Some(err.to_string()),
        },
    };
    let json = serde_json::to_string(&res).unwrap_or_default();
    return_jstring(&mut env, &json)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SelfTestCheck {
    name: &'static str,
    ok: bool,
    detail: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SelfTestReport {
    ok: bool,
    data_dir: Option<String>,
    aaudio_backend_enabled: bool,
    checks: Vec<SelfTestCheck>,
}

fn run_self_test_inner(data_dir: Option<&str>) -> SelfTestReport {
    let base_dir = data_dir
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);

    let mut checks = Vec::new();

    // 1. ComputerRegistry add/list/update/remove + disk round-trip
    let reg_res = (|| -> anyhow::Result<String> {
        let reg_path = base_dir.join("piulink_selftest_computers.json");
        let _ = std::fs::remove_file(&reg_path);

        let mut reg = ComputerRegistry::new();
        let mut pc = ComputerRecord::new("selftest-uuid-1", "SelfTest-Host", "192.168.1.99");
        pc.mac_address = Some("AA:BB:CC:DD:EE:FF".into());
        reg.upsert(pc)?;
        if reg.len() != 1 || reg.list().len() != 1 {
            anyhow::bail!("expected 1 computer after add");
        }

        let mut updated = ComputerRecord::new("selftest-uuid-1", "SelfTest-Host-v2", "192.168.1.100");
        updated.mac_address = Some("AA:BB:CC:DD:EE:FF".into());
        reg.upsert(updated)?;
        reg.save_to_file(&reg_path)?;

        let mut reloaded = ComputerRegistry::load_from_file(&reg_path)?;
        let _ = std::fs::remove_file(&reg_path);
        let found = reloaded
            .get_by_uuid("selftest-uuid-1")
            .ok_or_else(|| anyhow::anyhow!("missing record after reload"))?;
        if found.name != "SelfTest-Host-v2" || found.preferred_address() != Some("192.168.1.100") {
            anyhow::bail!(
                "unexpected reloaded record: {} @ {:?}",
                found.name,
                found.preferred_address()
            );
        }

        let removed = reloaded.remove("selftest-uuid-1");
        if removed.is_none() || !reloaded.is_empty() {
            anyhow::bail!("remove failed");
        }
        Ok("add/list/update/save/load/remove verified".to_string())
    })();
    checks.push(SelfTestCheck {
        name: "computer_registry_roundtrip",
        ok: reg_res.is_ok(),
        detail: reg_res.unwrap_or_else(|e| e.to_string()),
    });

    // 2. StreamPrefs save/load round-trip
    let prefs_res = (|| -> anyhow::Result<String> {
        let prefs_path = base_dir.join("piulink_selftest_prefs.json");
        let _ = std::fs::remove_file(&prefs_path);

        let prefs = StreamPrefs {
            width: 2560,
            height: 1440,
            fps: 120,
            bitrate_kbps: 45_000,
            codec: VideoCodecPref::Av1,
            ..StreamPrefs::default()
        };
        prefs.validate()?;
        prefs.save_to_file(&prefs_path)?;
        let loaded = StreamPrefs::load_from_file(&prefs_path)?;
        let _ = std::fs::remove_file(&prefs_path);
        if loaded != prefs {
            anyhow::bail!("reloaded StreamPrefs mismatch");
        }
        Ok(format!(
            "{}x{}@{}fps {}kbps {:?}",
            loaded.width, loaded.height, loaded.fps, loaded.bitrate_kbps, loaded.codec
        ))
    })();
    checks.push(SelfTestCheck {
        name: "stream_prefs_roundtrip",
        ok: prefs_res.is_ok(),
        detail: prefs_res.unwrap_or_else(|e| e.to_string()),
    });

    // 3. build_wol_packet verification
    let wol_res = (|| -> anyhow::Result<String> {
        let pkt = build_wol_packet("AA:BB:CC:DD:EE:FF")?;
        if pkt.len() != WOL_PACKET_LEN {
            anyhow::bail!("unexpected WOL packet len: {}", pkt.len());
        }
        if pkt[..6] != [0xFF; 6] {
            anyhow::bail!("invalid WOL sync header");
        }
        let mac = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];
        for i in 0..16 {
            if pkt[6 + i * 6..12 + i * 6] != mac {
                anyhow::bail!("invalid WOL MAC repetition at index {i}");
            }
        }
        Ok(format!("{WOL_PACKET_LEN}-byte magic packet verified"))
    })();
    checks.push(SelfTestCheck {
        name: "build_wol_packet",
        ok: wol_res.is_ok(),
        detail: wol_res.unwrap_or_else(|e| e.to_string()),
    });

    // 4. AAudio probe
    let aaudio_caps = aaudio::probe_aaudio();
    let aaudio_ok = aaudio_caps.available && aaudio_caps.symbols_loaded == aaudio_caps.symbols_total;
    checks.push(SelfTestCheck {
        name: "aaudio_probe",
        ok: aaudio_ok,
        detail: if aaudio_ok {
            format!(
                "available ({}/{} symbols, backend_enabled={})",
                aaudio_caps.symbols_loaded,
                aaudio_caps.symbols_total,
                bridge::is_aaudio_enabled()
            )
        } else {
            aaudio_caps.error.unwrap_or_else(|| {
                format!(
                    "unavailable ({}/{} symbols)",
                    aaudio_caps.symbols_loaded, aaudio_caps.symbols_total
                )
            })
        },
    });

    // 5. AMediaCodec / ANativeWindow probe (lazy decoder probe on explicit self-test)
    let media_caps = mediacodec_ndk::probe_mediacodec_ndk_with_decoders();
    let media_ok = media_caps.mediandk_available
        && media_caps.android_window_available
        && media_caps.mediandk_symbols_loaded == media_caps.mediandk_symbols_total
        && media_caps.window_symbols_loaded == media_caps.window_symbols_total;
    checks.push(SelfTestCheck {
        name: "mediacodec_ndk_probe",
        ok: media_ok,
        detail: if media_ok {
            format!(
                "mediandk {}/{}, window {}/{}, decoders={:?}",
                media_caps.mediandk_symbols_loaded,
                media_caps.mediandk_symbols_total,
                media_caps.window_symbols_loaded,
                media_caps.window_symbols_total,
                media_caps.probed_decoders
            )
        } else {
            media_caps.error.unwrap_or_else(|| "mediacodec ndk unavailable".into())
        },
    });

    // 6. Real AAudioStream open / start / stop / close
    #[cfg(unix)]
    {
        let aaudio_stream_res = aaudio::AAudioSink::open(48_000, 2).and_then(|mut sink| {
            sink.start()?;
            let detail = format!(
                "opened+started+stopped+closed (rate={}Hz, ch={}, burst={})",
                sink.sample_rate(),
                sink.channel_count(),
                sink.frames_per_burst()
            );
            sink.stop();
            drop(sink);
            Ok(detail)
        });
        checks.push(SelfTestCheck {
            name: "aaudio_stream_open_close",
            ok: aaudio_stream_res.is_ok(),
            detail: aaudio_stream_res.unwrap_or_else(|e| e),
        });
    }

    // 7. Real AMediaCodec H.264 (video/avc) create / configure / start / stop / delete
    #[cfg(unix)]
    {
        let codec_res =
            mediacodec_ndk::NdkVideoDecoder::new("video/avc", 1280, 720, None).and_then(|mut dec| {
                dec.start()?;
                drop(dec);
                Ok("video/avc 1280x720 created+configured+started+stopped+deleted".to_string())
            });
        checks.push(SelfTestCheck {
            name: "mediacodec_h264_create_delete",
            ok: codec_res.is_ok(),
            detail: codec_res.unwrap_or_else(|e| e),
        });
    }

    let ok = checks.iter().all(|c| c.ok);
    SelfTestReport {
        ok,
        data_dir: Some(base_dir.to_string_lossy().into_owned()),
        aaudio_backend_enabled: bridge::is_aaudio_enabled(),
        checks,
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeRunSelfTest<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    data_dir: JString<'local>,
) -> jstring {
    let dir_opt = jstr(&mut env, &data_dir);
    let report = run_self_test_inner(dir_opt.as_deref());
    let json = serde_json::to_string(&report).unwrap_or_else(|_| "{\"ok\":false}".to_string());
    return_jstring(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeSetAAudioMuted(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    muted: jboolean,
) {
    crate::aaudio::set_output_muted(muted == JNI_TRUE);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeSetAAudioEnabled(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    enabled: jboolean,
) -> jboolean {
    let prev = bridge::set_aaudio_enabled(enabled == JNI_TRUE);
    if prev {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeIsAAudioEnabled(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jboolean {
    if bridge::is_aaudio_enabled() {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeAttachStreamSurface<
    'local,
>(
    mut env: JNIEnv<'local>,
    clazz: JClass<'local>,
    surface: jni::objects::JObject<'local>,
    initial: jboolean,
) -> jboolean {
    bridge::register_rust_bridge_class(&mut env, &clazz);
    if bridge::attach_stream_surface(&mut env, &surface, initial == JNI_TRUE) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeDetachStreamSurface(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) {
    bridge::detach_stream_surface();
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeSetNdkVideoEnabled(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    enabled: jboolean,
) -> jboolean {
    if bridge::set_ndk_video_enabled(enabled == JNI_TRUE) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeIsNdkVideoActive(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jboolean {
    if bridge::is_ndk_video_active() {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeGetNdkFrameAges(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jni::sys::jlong {
    bridge::ndk_frame_ages()
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeGetNdkDecodedFrames(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jni::sys::jlong {
    bridge::get_ndk_decoded_frames() as jni::sys::jlong
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeTranslateKeyCode(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    keycode: jint,
) -> jni::sys::jshort {
    crate::android_app::input::translate_android_keycode(keycode) as jni::sys::jshort
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeClassifyTouchpadTap(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    action_index: jint,
    maximum_pointer_count: jint,
    pointer_count_before_up: jint,
    gesture_was_cancelled: jboolean,
    gesture_moved: jboolean,
    gesture_dragged: jboolean,
    gesture_scrolled: jboolean,
    within_tap_bounds: jboolean,
    elapsed_ms: jni::sys::jlong,
    tap_timeout_ms: jni::sys::jlong,
) -> jint {
    match crate::android_app::input::classify_touchpad_tap(
        action_index,
        maximum_pointer_count,
        pointer_count_before_up,
        gesture_was_cancelled == JNI_TRUE,
        gesture_moved == JNI_TRUE,
        gesture_dragged == JNI_TRUE,
        gesture_scrolled == JNI_TRUE,
        within_tap_bounds == JNI_TRUE,
        elapsed_ms,
        tap_timeout_ms,
    ) {
        crate::android_app::input::TapButton::None => 0,
        crate::android_app::input::TapButton::Left => 1,
        crate::android_app::input::TapButton::Right => 2,
    }
}

static RELATIVE_MOUSE_STATE: OnceLock<Mutex<crate::android_app::input::RelativeMouseMotion>> =
    OnceLock::new();

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeRelativeMouseUpdate(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    device_id: jint,
    dx: jni::sys::jfloat,
    dy: jni::sys::jfloat,
) -> jint {
    let mut guard = RELATIVE_MOUSE_STATE
        .get_or_init(|| Mutex::new(crate::android_app::input::RelativeMouseMotion::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (x, y) = guard.update(device_id, dx, dy);
    (((x as u16) as u32) << 16 | ((y as u16) as u32)) as jint
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeRelativeMouseReset(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) {
    if let Some(m) = RELATIVE_MOUSE_STATE.get() {
        m.lock().unwrap_or_else(|e| e.into_inner()).reset();
    }
}

static HELD_KEYS_STATE: OnceLock<Mutex<crate::android_app::input::HeldRemoteKeys>> =
    OnceLock::new();

fn held_keys() -> &'static Mutex<crate::android_app::input::HeldRemoteKeys> {
    HELD_KEYS_STATE.get_or_init(|| Mutex::new(crate::android_app::input::HeldRemoteKeys::default()))
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeHeldKeysPress(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    device: jint,
    source: jint,
    key: jni::sys::jshort,
    modifier: jni::sys::jbyte,
) -> jboolean {
    let first = held_keys()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .press(device, source, key, modifier);
    if first { JNI_TRUE } else { JNI_FALSE }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeHeldKeysRelease(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    device: jint,
    source: jint,
    key: jni::sys::jshort,
) -> jboolean {
    let last = held_keys()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .release(device, source, key);
    if last { JNI_TRUE } else { JNI_FALSE }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeHeldKeysContains(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    key: jni::sys::jshort,
) -> jboolean {
    let has = held_keys()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(key);
    if has { JNI_TRUE } else { JNI_FALSE }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeHeldKeysModifiers(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jni::sys::jbyte {
    held_keys()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .modifiers()
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeHeldKeysClear(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) {
    held_keys()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeFormatHud<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    mode: JString<'local>,
    rtt_ms: jint,
    rtt_var_ms: jint,
    target_kbps: jint,
    route: JString<'local>,
    extra: JString<'local>,
) -> jstring {
    let mode_str = jstr(&mut env, &mode).unwrap_or_default();
    let route_str = jstr(&mut env, &route).unwrap_or_default();
    let extra_str = jstr(&mut env, &extra).unwrap_or_default();
    let hud_mode = piulink_client_app::HudMode::from_str_loose(&mode_str);
    let snap = bridge::build_hud_snapshot(
        rtt_ms.max(0) as u32,
        rtt_var_ms.max(0) as u32,
        target_kbps.max(0) as u32,
        route_str,
        extra_str,
    );
    let text = match hud_mode {
        piulink_client_app::HudMode::Off => String::new(),
        piulink_client_app::HudMode::Simple => snap.format_simple(),
        piulink_client_app::HudMode::Detailed => snap.format_detailed(),
    };
    return_jstring(&mut env, &text)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeFormatHudLogLine<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    rtt_ms: jint,
    rtt_var_ms: jint,
    target_kbps: jint,
    route: JString<'local>,
) -> jstring {
    let route_str = jstr(&mut env, &route).unwrap_or_default();
    let snap = bridge::build_hud_snapshot(
        rtt_ms.max(0) as u32,
        rtt_var_ms.max(0) as u32,
        target_kbps.max(0) as u32,
        route_str,
        String::new(),
    );
    let line = snap.format_detailed_log_jsonl("android");
    return_jstring(&mut env, &line)
}
