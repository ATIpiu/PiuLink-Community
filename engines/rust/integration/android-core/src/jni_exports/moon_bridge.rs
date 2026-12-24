use jni::{
    objects::{JByteArray, JClass, JLongArray, JObject, JString},
    sys::{jboolean, jbyte, jfloat, jint, jlong, jshort, JNI_FALSE, JNI_TRUE},
    JNIEnv,
};

use super::jstr_opt;
use crate::{bridge, net_utils, session};

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_init<'local>(
    mut env: JNIEnv<'local>,
    clazz: JClass<'local>,
) {
    bridge::init_bridge(&mut env, &clazz);
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_startConnection<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    address: JString<'local>,
    app_version: JString<'local>,
    _gfe_version: JString<'local>,
    rtsp_session_url: JString<'local>,
    server_codec_mode_support: jint,
    width: jint,
    height: jint,
    fps: jint,
    bitrate: jint,
    packet_size: jint,
    streaming_remotely: jint,
    audio_configuration: jint,
    supported_video_formats: jint,
    client_refresh_rate_x100: jint,
    ri_aes_key: JByteArray<'local>,
    ri_aes_iv: JByteArray<'local>,
    video_capabilities: jint,
    color_space: jint,
    color_range: jint,
) -> jint {
    let Some(addr) = jstr_opt(&mut env, &address) else {
        return -1;
    };
    let Some(ver) = jstr_opt(&mut env, &app_version) else {
        return -1;
    };
    let rtsp_url = jstr_opt(&mut env, &rtsp_session_url);

    if ri_aes_key.is_null() || ri_aes_iv.is_null() {
        return -1;
    }
    let Ok(key_vec) = env.convert_byte_array(&ri_aes_key) else {
        let _ = env.exception_clear();
        return -1;
    };
    let Ok(iv_vec) = env.convert_byte_array(&ri_aes_iv) else {
        let _ = env.exception_clear();
        return -1;
    };
    if key_vec.len() < 16 || iv_vec.len() < 4 {
        return -1;
    }
    let mut key = [0u8; 16];
    key.copy_from_slice(&key_vec[..16]);
    let key_id = u32::from_be_bytes([iv_vec[0], iv_vec[1], iv_vec[2], iv_vec[3]]);

    session::start_connection(session::StartParams {
        address: addr,
        app_version: ver,
        rtsp_session_url: rtsp_url,
        server_codec_modes: server_codec_mode_support as u32,
        width,
        height,
        fps,
        bitrate_kbps: bitrate,
        packet_size,
        streaming_remotely,
        audio_configuration,
        supported_video_formats: supported_video_formats as u32,
        client_refresh_rate_x100,
        ri_aes_key: key,
        ri_key_id: key_id,
        video_capabilities,
        color_space,
        color_range,
    })
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_stopConnection(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) {
    session::stop_connection();
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_interruptConnection(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) {
    session::interrupt_connection();
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_setNetworkHandle(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    network_handle: jlong,
) {
    session::set_network_handle(network_handle as u64);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendMouseMove(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    dx: jshort,
    dy: jshort,
) {
    session::send_mouse_move(dx, dy);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendMousePosition(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    x: jshort,
    y: jshort,
    ref_w: jshort,
    ref_h: jshort,
) {
    session::send_mouse_position(x, y, ref_w, ref_h);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendMouseMoveAsMousePosition(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    dx: jshort,
    dy: jshort,
    ref_w: jshort,
    ref_h: jshort,
) {
    session::send_mouse_move_as_position(dx, dy, ref_w, ref_h);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendMouseButton(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    button_event: jbyte,
    mouse_button: jbyte,
) {
    session::send_mouse_button(button_event, mouse_button);
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendMultiControllerInput(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    controller_number: jshort,
    active_gamepad_mask: jshort,
    button_flags: jint,
    left_trigger: jbyte,
    right_trigger: jbyte,
    left_stick_x: jshort,
    left_stick_y: jshort,
    right_stick_x: jshort,
    right_stick_y: jshort,
) {
    session::send_multi_controller(
        controller_number,
        active_gamepad_mask,
        button_flags,
        left_trigger as u8,
        right_trigger as u8,
        left_stick_x,
        left_stick_y,
        right_stick_x,
        right_stick_y,
    );
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendTouchEvent(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    event_type: jbyte,
    pointer_id: jint,
    x: jfloat,
    y: jfloat,
    pressure: jfloat,
    contact_major: jfloat,
    contact_minor: jfloat,
    rotation: jshort,
) -> jint {
    session::send_touch_event(
        event_type as u8,
        pointer_id as u32,
        x,
        y,
        pressure,
        contact_major,
        contact_minor,
        rotation as u16,
    )
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendPenEvent(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    event_type: jbyte,
    tool_type: jbyte,
    pen_buttons: jbyte,
    x: jfloat,
    y: jfloat,
    pressure: jfloat,
    contact_major: jfloat,
    contact_minor: jfloat,
    rotation: jshort,
    tilt: jbyte,
) -> jint {
    session::send_pen_event(
        event_type as u8,
        tool_type as u8,
        pen_buttons as u8,
        x,
        y,
        pressure,
        contact_major,
        contact_minor,
        rotation as u16,
        tilt as u8,
    )
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendControllerArrivalEvent(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    controller_number: jbyte,
    active_gamepad_mask: jshort,
    ctype: jbyte,
    supported_button_flags: jint,
    capabilities: jshort,
) -> jint {
    session::send_controller_arrival(
        controller_number as u8,
        active_gamepad_mask as u16,
        ctype as u8,
        supported_button_flags as u32,
        capabilities as u16,
    )
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendControllerTouchEvent(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    controller_number: jbyte,
    event_type: jbyte,
    pointer_id: jint,
    x: jfloat,
    y: jfloat,
    pressure: jfloat,
) -> jint {
    session::send_controller_touch(
        controller_number as u8,
        event_type as u8,
        pointer_id as u32,
        x,
        y,
        pressure,
    )
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendControllerMotionEvent(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    controller_number: jbyte,
    motion_type: jbyte,
    x: jfloat,
    y: jfloat,
    z: jfloat,
) -> jint {
    session::send_controller_motion(controller_number as u8, motion_type as u8, x, y, z)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendControllerBatteryEvent(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    controller_number: jbyte,
    battery_state: jbyte,
    battery_percentage: jbyte,
) -> jint {
    session::send_controller_battery(
        controller_number as u8,
        battery_state as u8,
        battery_percentage as u8,
    )
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendKeyboardInput(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    key_map: jshort,
    key_direction: jbyte,
    modifier: jbyte,
    flags: jbyte,
) {
    session::send_keyboard_input(key_map, key_direction, modifier, flags);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendMouseHighResScroll(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    scroll_amount: jshort,
) {
    session::send_high_res_scroll(scroll_amount);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendMouseHighResHScroll(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    scroll_amount: jshort,
) {
    session::send_high_res_hscroll(scroll_amount);
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendUtf8TextBytes<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    text: JByteArray<'local>,
) {
    if text.is_null() {
        return;
    }
    match env.convert_byte_array(&text) {
        Ok(bytes) => session::send_utf8_text(&bytes),
        Err(_) => {
            let _ = env.exception_clear();
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_sendPiuLinkControl(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    op: jint,
    value: jint,
) -> jint {
    session::send_piulink_control(op, value)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_getPiuLinkAck(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    op: jint,
) -> jint {
    session::get_piulink_ack(op)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_getStageName<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    stage: jint,
) -> JString<'local> {
    env.new_string(net_utils::stage_name(stage))
        .unwrap_or_default()
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_findExternalAddressIP4<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    stun_host: JString<'local>,
    stun_port: jint,
) -> JString<'local> {
    let Some(host) = jstr_opt(&mut env, &stun_host) else {
        return JObject::null().into();
    };
    match net_utils::find_external_address_ip4(&host, stun_port as u16, session::network_handle()) {
        Some(ip) => env.new_string(ip.to_string()).unwrap_or_default(),
        None => JObject::null().into(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_getPendingAudioDuration(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jint {
    0
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_readVideoFrameProgress(
    env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    counts: JLongArray<'_>,
) -> jboolean {
    let Some((observed, complete)) = session::video_frame_progress() else {
        return JNI_FALSE;
    };
    if counts.is_null() {
        return JNI_FALSE;
    }
    match env.get_array_length(&counts) {
        Ok(2) => {}
        Ok(_) => return JNI_FALSE,
        Err(_) => {
            let _ = env.exception_clear();
            return JNI_FALSE;
        }
    }
    if env.set_long_array_region(&counts, 0, &[observed as jlong, complete as jlong]).is_ok() {
        JNI_TRUE
    } else {
        let _ = env.exception_clear();
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_getPendingVideoFrames(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jint {
    0
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_testClientConnectivity<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    test_server: JString<'local>,
    reference_port: jint,
    test_flags: jint,
) -> jint {
    let Some(host) = jstr_opt(&mut env, &test_server) else {
        return net_utils::ML_TEST_RESULT_INCONCLUSIVE as jint;
    };
    net_utils::test_client_connectivity(&host, reference_port as u16, test_flags as u32) as jint
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_getPortFlagsFromStage(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    stage: jint,
) -> jint {
    net_utils::port_flags_from_stage(stage) as jint
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_getPortFlagsFromTerminationErrorCode(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    error_code: jint,
) -> jint {
    net_utils::port_flags_from_termination_error(error_code) as jint
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_stringifyPortFlags<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    port_flags: jint,
    separator: JString<'local>,
) -> JString<'local> {
    let sep = jstr_opt(&mut env, &separator).unwrap_or_default();
    let out = net_utils::stringify_port_flags(port_flags as u32, &sep);
    env.new_string(out).unwrap_or_default()
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_getEstimatedRttInfo(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jlong {
    session::estimated_rtt_info()
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_getLaunchUrlQueryParameters<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
) -> JString<'local> {
    env.new_string("&corever=1").unwrap_or_default()
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_guessControllerType(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    vendor_id: jint,
    product_id: jint,
) -> jbyte {
    net_utils::guess_controller_type(vendor_id as u16, product_id as u16)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_guessControllerHasPaddles(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    vendor_id: jint,
    product_id: jint,
) -> jboolean {
    if net_utils::guess_controller_has_paddles(vendor_id as u16, product_id as u16) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_guessControllerHasShareButton(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    vendor_id: jint,
    product_id: jint,
) -> jboolean {
    if net_utils::guess_controller_has_share_button(vendor_id as u16, product_id as u16) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}
