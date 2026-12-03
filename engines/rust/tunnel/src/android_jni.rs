use crate::{updates, Config, InputConfig, Role, TunnelSession};
use jni::{
    objects::{JClass, JString},
    sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE},
    JNIEnv,
};
use std::{ffi::c_int, io, ptr, sync::Arc};

extern "C" {
    fn android_setsocknetwork(network: u64, fd: c_int) -> c_int;
}

fn jstr(env: &mut JNIEnv<'_>, s: &JString<'_>) -> Result<String, String> {
    env.get_string(s)
        .map(Into::into)
        .map_err(|e| format!("invalid JNI string: {e}"))
}

fn throw_io(env: &mut JNIEnv<'_>, msg: &str) {
    let _ = env.throw_new("java/io/IOException", msg);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeStart<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    config_json: JString<'local>,
) -> jlong {
    let Ok(raw) = jstr(&mut env, &config_json) else {
        throw_io(&mut env, "invalid PiuLink tunnel configuration");
        return 0;
    };
    let Ok(input) = serde_json::from_str::<InputConfig>(&raw) else {
        throw_io(&mut env, "invalid PiuLink tunnel configuration");
        return 0;
    };
    let ephemeral = input.role == Role::Source;
    let cfg = Config::from_input(input, ephemeral, 0);
    match TunnelSession::start(cfg, None) {
        Ok(session) => Box::into_raw(Box::new(session)) as jlong,
        Err(err) => {
            throw_io(&mut env, &err);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeStartOnNetwork<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    config_json: JString<'local>,
    iface_name: JString<'local>,
    network_handle: jlong,
) -> jlong {
    let (Ok(raw), Ok(iface)) = (jstr(&mut env, &config_json), jstr(&mut env, &iface_name)) else {
        throw_io(&mut env, "invalid PiuLink tunnel configuration");
        return 0;
    };
    if iface.is_empty() || network_handle == 0 {
        throw_io(&mut env, "missing direct network");
        return 0;
    }
    let Ok(input) = serde_json::from_str::<InputConfig>(&raw) else {
        throw_io(&mut env, "invalid PiuLink tunnel configuration");
        return 0;
    };
    let ephemeral = input.role == Role::Source;
    let cfg = Config::from_input(input, ephemeral, 0);
    let handle_u64 = network_handle as u64;
    let binder: Arc<crate::SocketBinder> = Arc::new(move |fd: i32| {
        let rc = unsafe { android_setsocknetwork(handle_u64, fd as c_int) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(-rc))
        }
    });
    match TunnelSession::start_on_network(cfg, &iface, binder, None) {
        Ok(session) => Box::into_raw(Box::new(session)) as jlong,
        Err(err) => {
            throw_io(&mut env, &err);
            0
        }
    }
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeAlive(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jboolean {
    if handle == 0 {
        return JNI_FALSE;
    }
    let session = &*(handle as *const TunnelSession);
    if session.alive() {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeFileTransferLocalPort(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    if handle == 0 {
        return 0;
    }
    let session = &*(handle as *const TunnelSession);
    session.file_transfer_local_port() as jint
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativePeerAddress<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let text = if handle == 0 {
        ""
    } else {
        (&*(handle as *const TunnelSession)).peer_address()
    };
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeStatsJson<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let json = if handle == 0 {
        "{}".to_owned()
    } else {
        let session = &*(handle as *const TunnelSession);
        serde_json::to_string(&session.stats()).unwrap_or_else(|_| "{}".into())
    };
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeDestroy(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    if handle != 0 {
        let session = Box::from_raw(handle as *mut TunnelSession);
        session.stop();
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeCheckUpdate<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    channel: JString<'local>,
    installed: JString<'local>,
) -> jstring {
    let (Ok(ch), Ok(inst)) = (jstr(&mut env, &channel), jstr(&mut env, &installed)) else {
        throw_io(&mut env, "invalid update parameters");
        return ptr::null_mut();
    };
    match updates::check(&ch, &inst) {
        Ok(rel) => {
            let json = serde_json::to_string(&rel).unwrap_or_else(|_| "null".into());
            env.new_string(json)
                .map(|s| s.into_raw())
                .unwrap_or(ptr::null_mut())
        }
        Err(err) => {
            throw_io(&mut env, &err);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativePrepareConfirmedUpdate<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    channel: JString<'local>,
    installed: JString<'local>,
    cache: JString<'local>,
    seed: JString<'local>,
    version: JString<'local>,
    sha256: JString<'local>,
) -> jstring {
    let (Ok(ch), Ok(inst), Ok(ca), Ok(se), Ok(ver), Ok(sha)) = (
        jstr(&mut env, &channel),
        jstr(&mut env, &installed),
        jstr(&mut env, &cache),
        jstr(&mut env, &seed),
        jstr(&mut env, &version),
        jstr(&mut env, &sha256),
    ) else {
        throw_io(&mut env, "invalid update parameters");
        return ptr::null_mut();
    };
    match updates::prepare_confirmed(&ch, &inst, &ca, &se, &ver, &sha) {
        Ok(res) => {
            let json = serde_json::to_string(&res).unwrap_or_default();
            env.new_string(json)
                .map(|s| s.into_raw())
                .unwrap_or(ptr::null_mut())
        }
        Err(err) => {
            throw_io(&mut env, &err);
            ptr::null_mut()
        }
    }
}
