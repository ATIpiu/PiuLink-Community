use std::ffi::CString;
use std::ptr;

use jni::{
    objects::{JByteArray, JByteBuffer, JClass, JIntArray, JObject, JObjectArray, JString},
    sys::{jboolean, jint, jlong, JNI_FALSE, JNI_TRUE},
    JNIEnv,
};
use zeroize::Zeroize;

use super::jstr_opt;

fn clear_if_exception(env: &JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn byte_array_or_null<'local>(env: &JNIEnv<'local>, bytes: &[u8]) -> JByteArray<'local> {
    match env.byte_array_from_slice(bytes) {
        Ok(arr) => arr,
        Err(_) => {
            clear_if_exception(env);
            JObject::null().into()
        }
    }
}

fn direct_buffer_addr(env: &JNIEnv<'_>, buffer: &JByteBuffer<'_>, expected_len: usize) -> Option<*mut u8> {
    let cap = match env.get_direct_buffer_capacity(buffer) {
        Ok(c) => c,
        Err(_) => {
            clear_if_exception(env);
            return None;
        }
    };
    if cap != expected_len {
        return None;
    }
    match env.get_direct_buffer_address(buffer) {
        Ok(addr) => Some(addr),
        Err(_) => {
            clear_if_exception(env);
            None
        }
    }
}

// === AndroidCryptoProvider JNI ===

#[no_mangle]
pub extern "system" fn Java_com_limelight_binding_crypto_AndroidCryptoProvider_nativeGenerateIdentity<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    not_before: JString<'local>,
    not_after: JString<'local>,
) -> JObjectArray<'local> {
    let Some(start_s) = jstr_opt(&mut env, &not_before) else {
        return JObject::null().into();
    };
    let Some(end_s) = jstr_opt(&mut env, &not_after) else {
        return JObject::null().into();
    };
    let (Ok(c_start), Ok(c_end)) = (CString::new(start_s), CString::new(end_s)) else {
        return JObject::null().into();
    };
    let mut bytes = piulink_wire::android_client_identity::IdentityBytes {
        pem: [0u8; 4096],
        pkcs8: [0u8; 4096],
        pem_len: 0,
        pkcs8_len: 0,
    };
    let ok = unsafe {
        piulink_wire::android_client_identity::pl_android_generate_client_identity(
            c_start.as_ptr(),
            c_end.as_ptr(),
            &mut bytes,
        )
    };
    let out = if ok {
        let pem_len = bytes.pem_len.min(bytes.pem.len());
        let pkcs8_len = bytes.pkcs8_len.min(bytes.pkcs8.len());
        (|| {
            let byte_arr_cls = env.find_class("[B").ok()?;
            let pair = env
                .new_object_array(2, &byte_arr_cls, JObject::null())
                .ok()?;
            let pem_arr = env.byte_array_from_slice(&bytes.pem[..pem_len]).ok()?;
            let key_arr = env.byte_array_from_slice(&bytes.pkcs8[..pkcs8_len]).ok()?;
            env.set_object_array_element(&pair, 0, pem_arr).ok()?;
            env.set_object_array_element(&pair, 1, key_arr).ok()?;
            Some(pair)
        })()
    } else {
        None
    };
    bytes.pkcs8.zeroize();
    if out.is_none() && env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    out.unwrap_or_else(|| JObject::null().into())
}

// === HostXml JNI ===

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_http_HostXml_nativeParse<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    xml: JByteArray<'local>,
    field: JByteArray<'local>,
) -> JByteArray<'local> {
    if xml.is_null() {
        return JObject::null().into();
    }
    let Ok(xml_bytes) = env.convert_byte_array(&xml) else {
        let _ = env.exception_clear();
        return JObject::null().into();
    };
    let field_bytes = if field.is_null() {
        Vec::new()
    } else {
        match env.convert_byte_array(&field) {
            Ok(b) => b,
            Err(_) => {
                let _ = env.exception_clear();
                return JObject::null().into();
            }
        }
    };
    let res = unsafe {
        piulink_wire::android_host_xml::pl_android_parse_host_xml(
            xml_bytes.as_ptr(),
            xml_bytes.len(),
            if field.is_null() {
                ptr::null()
            } else {
                field_bytes.as_ptr()
            },
            field_bytes.len(),
        )
    };
    let out = if res.bytes.is_null() || res.len == 0 {
        byte_array_or_null(&env, &[])
    } else {
        let slice = unsafe { std::slice::from_raw_parts(res.bytes, res.len) };
        byte_array_or_null(&env, slice)
    };
    unsafe {
        piulink_wire::android_host_xml::pl_android_free_host_xml(res);
    }
    out
}

// === AndroidSessionDisplayPolicy JNI ===

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_AndroidSessionDisplayPolicy_resolutions<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    desktop_width: jint,
    desktop_height: jint,
    desktop_hz: jint,
    video_width: jint,
    video_height: jint,
    candidates: JIntArray<'local>,
) -> JIntArray<'local> {
    let raw_len = if candidates.is_null() {
        0
    } else {
        env.get_array_length(&candidates).unwrap_or_else(|_| {
            let _ = env.exception_clear();
            0
        })
    };
    let len = raw_len.max(0) as usize;
    if len == 0 {
        let Ok(res) = env.new_int_array(1) else {
            let _ = env.exception_clear();
            return JObject::null().into();
        };
        if env.set_int_array_region(&res, 0, &[-1]).is_err() {
            let _ = env.exception_clear();
        }
        return res;
    }
    let mut input = vec![0i32; len];
    if env.get_int_array_region(&candidates, 0, &mut input).is_err() {
        let _ = env.exception_clear();
        return JObject::null().into();
    }
    let count = len / 4;
    let mut output = vec![0i32; 1 + 2 * count];
    let written = unsafe {
        piulink_wire::android_display_routes::pl_android_resolution_choices(
            desktop_width,
            desktop_height,
            desktop_hz,
            video_width,
            video_height,
            input.as_ptr() as *const [i32; 4],
            count,
            output.as_mut_ptr(),
        )
    };
    let written = (written.max(0) as usize).min(output.len());
    let Ok(res) = env.new_int_array(written as i32) else {
        let _ = env.exception_clear();
        return JObject::null().into();
    };
    if written > 0 && env.set_int_array_region(&res, 0, &output[..written]).is_err() {
        let _ = env.exception_clear();
    }
    res
}

// === RelativeTouchContext JNI ===

#[no_mangle]
pub extern "system" fn Java_com_limelight_binding_input_touch_RelativeTouchContext_nativeStateSize(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jint {
    piulink_wire::android_trackpad::pl_android_trackpad_state_size()
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_binding_input_touch_RelativeTouchContext_nativeInit<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    buffer: JByteBuffer<'local>,
    action_index: jint,
    ref_width: jint,
    ref_height: jint,
    touch_slop: jint,
) -> jboolean {
    let expected = piulink_wire::android_trackpad::pl_android_trackpad_state_size() as usize;
    let Some(addr) = direct_buffer_addr(&env, &buffer, expected) else {
        return JNI_FALSE;
    };
    let ok = unsafe {
        piulink_wire::android_trackpad::pl_android_trackpad_init(
            addr.cast(),
            expected,
            action_index,
            ref_width,
            ref_height,
            touch_slop,
        )
    };
    if ok { JNI_TRUE } else { JNI_FALSE }
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_binding_input_touch_RelativeTouchContext_nativeEvent<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    buffer: JByteBuffer<'local>,
    kind: jint,
    x: jint,
    y: jint,
    time: jlong,
    first_arg: jint,
    second_arg: jint,
    new_finger: jboolean,
) -> jboolean {
    let expected = piulink_wire::android_trackpad::pl_android_trackpad_state_size() as usize;
    let Some(addr) = direct_buffer_addr(&env, &buffer, expected) else {
        return JNI_FALSE;
    };
    let ok = unsafe {
        piulink_wire::android_trackpad::pl_android_trackpad_event(
            addr.cast(),
            expected,
            kind,
            x,
            y,
            time,
            first_arg,
            second_arg,
            new_finger == JNI_TRUE,
        )
    };
    if ok { JNI_TRUE } else { JNI_FALSE }
}

#[cfg(target_os = "android")]
mod native_tunnel_jni {
    use jni::{
        objects::{JClass, JString},
        sys::{jboolean, jint, jlong, jstring},
        JNIEnv,
    };

    #[no_mangle]
    pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeCreateCancelToken(
        env: JNIEnv<'_>,
        class: JClass<'_>,
    ) -> jlong {
        piulink_tunnel::android_jni::pl_android_tunnel_cancel_create(env, class)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeSignalCancelToken(
        env: JNIEnv<'_>,
        class: JClass<'_>,
        cancel_handle: jlong,
    ) {
        piulink_tunnel::android_jni::pl_android_tunnel_cancel_signal(env, class, cancel_handle)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeDestroyCancelToken(
        env: JNIEnv<'_>,
        class: JClass<'_>,
        cancel_handle: jlong,
    ) {
        piulink_tunnel::android_jni::pl_android_tunnel_cancel_destroy(env, class, cancel_handle)
    }

    #[no_mangle]
    pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeStart<'local>(
        env: JNIEnv<'local>,
        class: JClass<'local>,
        config_json: JString<'local>,
        cancel_handle: jlong,
    ) -> jlong {
        piulink_tunnel::android_jni::pl_android_tunnel_start_cancellable(
            env,
            class,
            config_json,
            cancel_handle,
        )
    }

    #[no_mangle]
    pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeStartOnNetwork<'local>(
        env: JNIEnv<'local>,
        class: JClass<'local>,
        config_json: JString<'local>,
        iface_name: JString<'local>,
        network_handle: jlong,
        cancel_handle: jlong,
    ) -> jlong {
        piulink_tunnel::android_jni::pl_android_tunnel_start_on_network_cancellable(
            env,
            class,
            config_json,
            iface_name,
            network_handle,
            cancel_handle,
        )
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeAlive(
        env: JNIEnv<'_>,
        class: JClass<'_>,
        handle: jlong,
    ) -> jboolean {
        piulink_tunnel::android_jni::pl_android_tunnel_alive(env, class, handle)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeFileTransferLocalPort(
        env: JNIEnv<'_>,
        class: JClass<'_>,
        handle: jlong,
    ) -> jint {
        piulink_tunnel::android_jni::pl_android_tunnel_file_transfer_local_port(env, class, handle)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativePeerAddress<'local>(
        env: JNIEnv<'local>,
        class: JClass<'local>,
        handle: jlong,
    ) -> jstring {
        piulink_tunnel::android_jni::pl_android_tunnel_peer_address(env, class, handle)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeStatsJson<'local>(
        env: JNIEnv<'local>,
        class: JClass<'local>,
        handle: jlong,
    ) -> jstring {
        piulink_tunnel::android_jni::pl_android_tunnel_stats_json(env, class, handle)
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeDestroy(
        env: JNIEnv<'_>,
        class: JClass<'_>,
        handle: jlong,
    ) {
        piulink_tunnel::android_jni::pl_android_tunnel_destroy(env, class, handle)
    }

    #[no_mangle]
    pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeCheckUpdate<'local>(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        channel: JString<'local>,
        installed: JString<'local>,
        cache: JString<'local>,
    ) -> jstring {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (Ok(channel), Ok(installed), Ok(cache)) = (
            env.get_string(&channel).map(String::from),
            env.get_string(&installed).map(String::from),
            env.get_string(&cache).map(String::from),
        ) else {
            let _ = env.throw_new("java/io/IOException", "invalid update parameters");
            return std::ptr::null_mut();
        };
        match piulink_tunnel::updates::check_with_cache(&channel, &installed, &cache) {
            Ok(rel) => env.new_string(serde_json::to_string(&rel).unwrap_or_default())
                .map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
            Err(err) => {
                let _ = env.throw_new("java/io/IOException", err);
                std::ptr::null_mut()
            }
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativeVerifyUpdateCatalog<
        'local,
    >(
        mut env: JNIEnv<'local>,
        _class: JClass<'local>,
        catalog_bytes: jni::objects::JByteArray<'local>,
        sig_bytes: jni::objects::JByteArray<'local>,
        channel: JString<'local>,
        installed: JString<'local>,
        cache: JString<'local>,
        staged: JString<'local>,
        confirmed_version: JString<'local>,
        confirmed_sha: JString<'local>,
    ) -> jstring {
        let Ok(catalog) = env.convert_byte_array(&catalog_bytes) else {
            let _ = env.throw_new("java/io/IOException", "invalid update catalog bytes");
            return std::ptr::null_mut();
        };
        let Ok(sig) = env.convert_byte_array(&sig_bytes) else {
            let _ = env.throw_new("java/io/IOException", "invalid update signature bytes");
            return std::ptr::null_mut();
        };
        let Ok(ch) = env.get_string(&channel).map(String::from) else {
            let _ = env.throw_new("java/io/IOException", "invalid update channel");
            return std::ptr::null_mut();
        };
        let Ok(inst) = env.get_string(&installed).map(String::from) else {
            let _ = env.throw_new("java/io/IOException", "invalid installed version");
            return std::ptr::null_mut();
        };

        let (Ok(cache), Ok(staged), Ok(version), Ok(sha)) = (
            env.get_string(&cache).map(String::from),
            env.get_string(&staged).map(String::from),
            env.get_string(&confirmed_version).map(String::from),
            env.get_string(&confirmed_sha).map(String::from),
        ) else {
            let _ = env.throw_new("java/io/IOException", "invalid update parameters");
            return std::ptr::null_mut();
        };
        let cache = std::path::Path::new(&cache);
        let result = if staged.is_empty() {
            piulink_tunnel::updates::verify_external_catalog(&catalog, &sig, &ch, &inst, cache)
                .map(|rel| serde_json::to_string(&rel))
        } else {
            piulink_tunnel::updates::accept_external_android_update(
                &catalog, &sig, &ch, &inst, cache, &staged, (&version, &sha),
            ).map(|update| serde_json::to_string(&update))
        };
        match result.and_then(|json| json.map_err(|e| e.to_string())) {
            Ok(json) => env.new_string(json).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
            Err(err) => {
                let _ = env.throw_new("java/io/IOException", err);
                std::ptr::null_mut()
            }
        }
    }

    #[no_mangle]
    #[allow(clippy::too_many_arguments)]
    pub extern "system" fn Java_com_limelight_piulink_NativeTunnel_nativePrepareConfirmedUpdate<'local>(
        env: JNIEnv<'local>,
        class: JClass<'local>,
        channel: JString<'local>,
        installed: JString<'local>,
        cache: JString<'local>,
        seed: JString<'local>,
        version: JString<'local>,
        sha256: JString<'local>,
    ) -> jstring {
        piulink_tunnel::android_jni::pl_android_tunnel_prepare_confirmed_update(
            env,
            class,
            channel,
            installed,
            cache,
            seed,
            version,
            sha256,
        )
    }
}
