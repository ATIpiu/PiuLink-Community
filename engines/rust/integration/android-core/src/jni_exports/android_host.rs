use std::path::PathBuf;
use std::sync::Mutex;

use jni::{
    objects::{JByteArray, JClass, JString},
    sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE},
    JNIEnv,
};
use piulink_android_host::HostConfig;
use serde_json::json;

use super::jstr_opt;

#[derive(Clone, Default)]
struct InviteState {
    enabled: bool,
    code: String,
    relay_url: String,
}

static INVITE_STATE: Mutex<Option<InviteState>> = Mutex::new(None);

fn to_jstring(env: &mut JNIEnv<'_>, s: &str) -> jstring {
    env.new_string(s)
        .map(|js| js.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn json_ok(extra: serde_json::Value) -> String {
    let mut obj = match extra {
        serde_json::Value::Object(m) => m,
        other => {
            let mut m = serde_json::Map::new();
            m.insert("data".to_string(), other);
            m
        }
    };
    obj.insert("ok".to_string(), serde_json::Value::Bool(true));
    serde_json::Value::Object(obj).to_string()
}

fn json_err(msg: impl ToString) -> String {
    json!({
        "ok": false,
        "error": msg.to_string(),
    })
    .to_string()
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostStart<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    data_dir: JString<'local>,
    device_name: JString<'local>,
    base_port: jint,
    screen_width: jint,
    screen_height: jint,
    refresh_hz: jint,
) -> jstring {
    let dir = jstr_opt(&mut env, &data_dir).unwrap_or_default();
    let name = jstr_opt(&mut env, &device_name).unwrap_or_else(|| "PiuLink Android".to_string());
    let port = u16::try_from(base_port).unwrap_or(48989);
    let width = u32::try_from(screen_width.max(16)).unwrap_or(1080);
    let height = u32::try_from(screen_height.max(16)).unwrap_or(1920);
    let hz = u32::try_from(refresh_hz.max(1)).unwrap_or(60);

    let cfg = HostConfig {
        data_dir: PathBuf::from(dir),
        device_name: name,
        base_port: port,
        screen_width: width,
        screen_height: height,
        refresh_hz: hz,
    };

    let out = match piulink_android_host::start_host(cfg) {
        Ok(status) => match serde_json::to_value(&status) {
            Ok(val) => json_ok(val),
            Err(e) => json_err(e),
        },
        Err(e) => json_err(format!("{e:#}")),
    };
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostStop<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
) -> jstring {
    let out = match piulink_android_host::stop_host() {
        Ok(status) => match serde_json::to_value(&status) {
            Ok(val) => json_ok(val),
            Err(e) => json_err(e),
        },
        Err(e) => json_err(format!("{e:#}")),
    };
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostStatus<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
) -> jstring {
    let status = piulink_android_host::host_status();
    let out = match serde_json::to_value(&status) {
        Ok(val) => json_ok(val),
        Err(e) => json_err(e),
    };
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostSubmitPin<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    pin: JString<'local>,
) -> jstring {
    let pin_str = jstr_opt(&mut env, &pin).unwrap_or_default();
    let out = match piulink_android_host::submit_pin(&pin_str) {
        Ok(()) => json!({"ok": true}).to_string(),
        Err(e) => json_err(format!("{e:#}")),
    };
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostCancelPin<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
) -> jstring {
    let out = match piulink_android_host::cancel_pin() {
        Ok(()) => json!({"ok": true}).to_string(),
        Err(e) => json_err(format!("{e:#}")),
    };
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostDecideApproval<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    allow: jboolean,
) -> jstring {
    let out = match piulink_android_host::decide_approval(allow != 0) {
        Ok(()) => json!({"ok": true}).to_string(),
        Err(e) => json_err(format!("{e:#}")),
    };
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostListPeers<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
) -> jstring {
    let peers = piulink_android_host::list_peers();
    let out = json_ok(peers);
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostRemovePeer<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    uuid: JString<'local>,
) -> jstring {
    let uuid_str = jstr_opt(&mut env, &uuid).unwrap_or_default();
    let out = match piulink_android_host::remove_peer(&uuid_str) {
        Ok(removed) => json!({"ok": true, "removed": removed}).to_string(),
        Err(e) => json_err(format!("{e:#}")),
    };
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostUpdateScreen<'local>(
    _env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    width: jint,
    height: jint,
    refresh_hz: jint,
) {
    let w = u32::try_from(width.max(16)).unwrap_or(1080);
    let h = u32::try_from(height.max(16)).unwrap_or(1920);
    let hz = u32::try_from(refresh_hz.max(1)).unwrap_or(60);
    piulink_android_host::update_screen(w, h, hz);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostPushVideo<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    data: JByteArray<'local>,
    offset: jint,
    length: jint,
    is_key_frame: jboolean,
    pts_us: jlong,
) -> jboolean {
    if data.is_null() || offset < 0 || length <= 0 {
        return JNI_FALSE;
    }
    let Ok(bytes) = env.convert_byte_array(&data) else {
        return JNI_FALSE;
    };
    let start = offset as usize;
    let len = length as usize;
    let Some(slice) = bytes.get(start..start.saturating_add(len)) else {
        return JNI_FALSE;
    };
    let ok = piulink_android_host::push_video_access_unit(
        slice,
        is_key_frame != 0,
        pts_us.max(0) as u64,
    );
    if ok { JNI_TRUE } else { JNI_FALSE }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostPushAudioOpus<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    data: JByteArray<'local>,
    offset: jint,
    length: jint,
) -> jboolean {
    if data.is_null() || offset < 0 || length <= 0 {
        return JNI_FALSE;
    }
    let Ok(bytes) = env.convert_byte_array(&data) else {
        return JNI_FALSE;
    };
    let start = offset as usize;
    let len = length as usize;
    let Some(slice) = bytes.get(start..start.saturating_add(len)) else {
        return JNI_FALSE;
    };
    if piulink_android_host::push_audio_opus(slice) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostPollEvents<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    max_events: jint,
) -> jstring {
    let max = usize::try_from(max_events.clamp(1, 256)).unwrap_or(32);
    let events = piulink_android_host::poll_events(max);
    let out = serde_json::to_string(&events).unwrap_or_else(|_| "[]".to_string());
    to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostSetClipboard<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    text: JString<'local>,
) {
    if let Some(s) = jstr_opt(&mut env, &text) {
        piulink_android_host::set_clipboard(s);
    }
}

fn generate_invite_code(relay_url: &str) -> String {
    let status = piulink_android_host::host_status();
    let token = uuid::Uuid::new_v4().simple().to_string();
    let fp_short = status.fingerprint.chars().take(16).collect::<String>();
    let payload = json!({
        "v": 1,
        "os": "android",
        "hostId": status.host_id,
        "name": status.device_name,
        "fp": fp_short,
        "ip": status.local_ip,
        "port": status.http_port,
        "relay": relay_url,
        "token": token,
    });
    let encoded = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        payload.to_string().as_bytes(),
    );
    format!("piulink://invite/{encoded}")
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_host_HostNativeBridge_nativeHostUpdateInvite<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    action: JString<'local>,
    relay_url: JString<'local>,
) -> jstring {
    let act = jstr_opt(&mut env, &action).unwrap_or_else(|| "status".to_string());
    let relay = jstr_opt(&mut env, &relay_url)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "https://rendezvous.atipiu.org".to_string());

    let mut guard = INVITE_STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(InviteState::default);

    match act.as_str() {
        "enable" => {
            state.relay_url = relay;
            if !state.enabled || state.code.is_empty() {
                state.code = generate_invite_code(&state.relay_url);
            }
            state.enabled = true;
        }
        "rotate" => {
            state.relay_url = relay;
            state.code = generate_invite_code(&state.relay_url);
            state.enabled = true;
        }
        "disable" => {
            state.enabled = false;
            state.code.clear();
        }
        _ => {}
    }

    let out = json!({
        "ok": true,
        "enabled": state.enabled,
        "inviteCode": state.code,
        "relayUrl": state.relay_url,
    })
    .to_string();
    to_jstring(&mut env, &out)
}
