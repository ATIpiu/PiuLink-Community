use std::ffi::c_void;

use jni::{
    objects::{
        JByteArray, JByteBuffer, JClass, JIntArray, JLongArray, JMethodID, JObject, JValue,
    },
    signature::{Primitive, ReturnType},
    sys::{jboolean, jfloat, jint, jlong, JNI_FALSE, JNI_TRUE},
    JNIEnv,
};

use crate::bridge;

// === Rust-native MoonBridge UI / Viewport / Bitrate / Pairing / MediaCodec Helpers ===

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustViewportSize(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
) -> jint {
    piulink_wire::android_viewport::pl_android_viewport_size() as jint
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustViewportUpdate<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    state: JByteBuffer<'local>,
    operation: jint,
    a: jfloat,
    b: jfloat,
    c: jfloat,
    d: jfloat,
    e: jfloat,
    f: jfloat,
    flag: jboolean,
) -> jboolean {
    let Ok(cap) = env.get_direct_buffer_capacity(&state) else {
        return JNI_FALSE;
    };
    if cap != piulink_wire::android_viewport::pl_android_viewport_size() {
        return JNI_FALSE;
    }
    let Ok(addr) = env.get_direct_buffer_address(&state) else {
        return JNI_FALSE;
    };
    let values = [a, b, c, d, e, f];
    let ok = unsafe {
        piulink_wire::android_viewport::pl_android_viewport_update(
            addr.cast(),
            cap,
            operation,
            &values,
            flag == JNI_TRUE,
        )
    };
    if ok { JNI_TRUE } else { JNI_FALSE }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustViewportApproach(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    shown: jfloat,
    target: jfloat,
    elapsed: jfloat,
    response: jfloat,
) -> jfloat {
    piulink_wire::android_viewport::pl_android_viewport_approach(shown, target, elapsed, response)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustPinchClassify(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    change: jfloat,
    travel: f64,
    slop: jint,
) -> jint {
    piulink_wire::android_viewport::pl_android_pinch_classify(change, travel, slop)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustCrashFrames<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    tombstone: JByteArray<'local>,
) -> JLongArray<'local> {
    if tombstone.is_null() {
        return JObject::null().into();
    }
    let Ok(len) = env.get_array_length(&tombstone) else {
        let _ = env.exception_clear();
        return JObject::null().into();
    };
    if len <= 0 || len > 2 * 1024 * 1024 {
        return env.new_long_array(0).unwrap_or_else(|_| {
            let _ = env.exception_clear();
            JObject::null().into()
        });
    }
    let Ok(data) = env.convert_byte_array(&tombstone) else {
        let _ = env.exception_clear();
        return JObject::null().into();
    };
    let mut frames = [0u64; 16];
    let raw_count = unsafe {
        piulink_wire::android_crash_frames::pl_android_crash_frames(
            data.as_ptr(),
            data.len(),
            &mut frames,
        )
    };
    let count = (raw_count.max(0) as usize).min(frames.len());
    let Ok(arr) = env.new_long_array(count as i32) else {
        let _ = env.exception_clear();
        return JObject::null().into();
    };
    if count > 0 {
        let mut vals = [0i64; 16];
        for i in 0..count {
            vals[i] = frames[i] as i64;
        }
        if env.set_long_array_region(&arr, 0, &vals[..count]).is_err() {
            let _ = env.exception_clear();
        }
    }
    arr
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustDisplayRouteAction(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    virtual_target: jboolean,
    captured: jboolean,
    exclusive: jboolean,
    super_screen_profile: jboolean,
    active: jboolean,
    live_supported: jboolean,
    protected_session: jboolean,
) -> jint {
    piulink_wire::android_display_routes::pl_android_display_route_action(
        virtual_target == JNI_TRUE,
        captured == JNI_TRUE,
        exclusive == JNI_TRUE,
        super_screen_profile == JNI_TRUE,
        active == JNI_TRUE,
        live_supported == JNI_TRUE,
        protected_session == JNI_TRUE,
    )
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustStreamModeChoices<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    width: jint,
    height: jint,
    fps: jint,
    frame_rates: jboolean,
) -> JIntArray<'local> {
    let mut modes = [piulink_wire::android_stream_settings::StreamMode {
        width: 0,
        height: 0,
        fps: 0,
    }; 12];
    let raw_count = unsafe {
        piulink_wire::android_stream_settings::pl_android_stream_mode_choices(
            width,
            height,
            fps,
            frame_rates == JNI_TRUE,
            &mut modes,
        )
    };
    let count = (raw_count.max(0) as usize).min(modes.len());
    let Ok(arr) = env.new_int_array((count * 3) as i32) else {
        let _ = env.exception_clear();
        return JObject::null().into();
    };
    if count > 0 {
        let mut flat = [0i32; 36];
        for i in 0..count {
            flat[i * 3] = modes[i].width;
            flat[i * 3 + 1] = modes[i].height;
            flat[i * 3 + 2] = modes[i].fps;
        }
        if env.set_int_array_region(&arr, 0, &flat[..count * 3]).is_err() {
            let _ = env.exception_clear();
        }
    }
    arr
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustStreamBitrateStatus(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    target: jint,
    ack: jint,
    elapsed_ms: jlong,
) -> jint {
    piulink_wire::android_stream_settings::pl_android_stream_bitrate_status(target, ack, elapsed_ms)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustDecoderRecovery(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    current: jint,
    exception_kind: jint,
) -> jint {
    piulink_wire::android_decoder_recovery::pl_android_decoder_recovery_merge(current, exception_kind)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateFeedbackInit<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    state: JByteArray<'local>,
    vpn: jboolean,
    startup: jint,
    bandwidth: jint,
    hold: jboolean,
) -> jboolean {
    if state.is_null() || env.get_array_length(&state).unwrap_or(0) != 88 {
        return JNI_FALSE;
    }
    let mut bytes = [0u8; 88];
    let ok = unsafe {
        piulink_wire::pl_android_auto_bitrate_feedback_init(
            bytes.as_mut_ptr(),
            88,
            vpn == JNI_TRUE,
            startup,
            bandwidth,
            hold == JNI_TRUE,
        )
    };
    if ok {
        let i8_slice = unsafe { std::slice::from_raw_parts(bytes.as_ptr() as *const i8, 88) };
        let _ = env.set_byte_array_region(&state, 0, i8_slice);
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateFeedbackSetLocalLan<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    state: JByteArray<'local>,
    local_lan: jboolean,
) -> jboolean {
    if state.is_null() || env.get_array_length(&state).unwrap_or(0) != 88 {
        return JNI_FALSE;
    }
    let mut bytes = [0i8; 88];
    if env.get_byte_array_region(&state, 0, &mut bytes).is_err() {
        return JNI_FALSE;
    }
    let u8_ptr = bytes.as_mut_ptr() as *mut u8;
    let ok = unsafe {
        piulink_wire::android_auto_bitrate::pl_android_auto_bitrate_feedback_set_local_lan(
            u8_ptr,
            88,
            local_lan == JNI_TRUE,
        )
    };
    if ok {
        let _ = env.set_byte_array_region(&state, 0, &bytes);
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateFeedbackStep<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    state: JByteArray<'local>,
    applied: jint,
    received: jint,
    lost: jint,
    frames: jint,
    rtt: jint,
    now: jlong,
) -> jint {
    if state.is_null() || env.get_array_length(&state).unwrap_or(0) != 88 {
        return 0;
    }
    let mut bytes = [0i8; 88];
    if env.get_byte_array_region(&state, 0, &mut bytes).is_err() {
        return 0;
    }
    let u8_ptr = bytes.as_mut_ptr() as *mut u8;
    let target = unsafe {
        piulink_wire::pl_android_auto_bitrate_feedback_step(
            u8_ptr, 88, applied, received, lost, frames, rtt, now,
        )
    };
    let _ = env.set_byte_array_region(&state, 0, &bytes);
    target
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateStartup(
    _env: JNIEnv<'_>,
    _clazz: JClass<'_>,
    route: jint,
    width: jint,
    height: jint,
    fps: jint,
    downstream_kbps: jint,
    save_data: jboolean,
    tuning: jint,
    vpn_invite: jboolean,
) -> jlong {
    piulink_wire::pl_android_auto_bitrate_startup(
        route,
        width,
        height,
        fps,
        downstream_kbps,
        save_data == JNI_TRUE,
        tuning,
        vpn_invite == JNI_TRUE,
    ) as jlong
}

struct CodecJniCtx<'a, 'local> {
    env: &'a mut JNIEnv<'local>,
    backend: &'a JObject<'local>,
    method: JMethodID,
}

extern "C" fn codec_step_trampoline(opaque: *mut c_void, step: i32, value: i32) -> i32 {
    let ctx = unsafe { &mut *(opaque as *mut CodecJniCtx<'_, '_>) };
    let res = unsafe {
        ctx.env.call_method_unchecked(
            ctx.backend,
            ctx.method,
            ReturnType::Primitive(Primitive::Int),
            &[JValue::Int(step).as_jni(), JValue::Int(value).as_jni()],
        )
    };
    if ctx.env.exception_check().unwrap_or(false) {
        let _ = ctx.env.exception_clear();
        return i32::MIN;
    }
    res.and_then(|v| v.i()).unwrap_or(i32::MIN)
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustCodec<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    kind: jint,
    arg: jint,
    option: jboolean,
    backend: JObject<'local>,
) -> jint {
    let method = bridge::cache()
        .and_then(|c| c.codec_step)
        .or_else(|| {
            let cls = env.get_object_class(&backend).ok()?;
            env.get_method_id(&cls, "step", "(II)I").ok()
        });
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    let Some(method) = method else {
        return i32::MIN;
    };
    let mut ctx = CodecJniCtx {
        env: &mut env,
        backend: &backend,
        method,
    };
    unsafe {
        piulink_wire::decoder::pl_codec_run(
            kind,
            arg,
            option == JNI_TRUE,
            (&mut ctx as *mut CodecJniCtx<'_, '_>).cast(),
            codec_step_trampoline,
        )
    }
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustBalancedFrame<'local>(
    env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    memory: JByteBuffer<'local>,
    op: jint,
    index: jint,
    now: jlong,
    last: jlong,
    fps: jint,
) -> jint {
    let expected = std::mem::size_of::<piulink_wire::display_queue::DisplayQueue>();
    if env.get_direct_buffer_capacity(&memory).unwrap_or(0) != expected {
        return -1;
    }
    let Ok(addr) = env.get_direct_buffer_address(&memory) else {
        return -1;
    };
    let queue = unsafe { &mut *(addr as *mut piulink_wire::display_queue::DisplayQueue) };
    piulink_wire::display_queue::pl_balanced_frame(queue, op, index, now, last, fps)
}

struct PresentJniCtx<'a, 'local> {
    env: &'a mut JNIEnv<'local>,
    codec: &'a JObject<'local>,
    info: &'a JObject<'local>,
    dequeue: JMethodID,
    discard: JMethodID,
    present: JMethodID,
    pts_field: jni::objects::JFieldID,
    pts: i64,
}

extern "C" fn present_next_trampoline(opaque: *mut c_void) -> i32 {
    let ctx = unsafe { &mut *(opaque as *mut PresentJniCtx<'_, '_>) };
    let res = unsafe {
        ctx.env.call_method_unchecked(
            ctx.codec,
            ctx.dequeue,
            ReturnType::Primitive(Primitive::Int),
            &[
                JValue::Object(ctx.info).as_jni(),
                JValue::Long(0).as_jni(),
            ],
        )
    };
    if ctx.env.exception_check().unwrap_or(false) {
        let _ = ctx.env.exception_clear();
        return i32::MIN;
    }
    let idx = res.and_then(|v| v.i()).unwrap_or(i32::MIN);
    if idx >= 0 {
        if let Ok(val) = ctx.env.get_field_unchecked(ctx.info, ctx.pts_field, ReturnType::Primitive(Primitive::Long)) {
            if let Ok(p) = val.j() {
                ctx.pts = p;
            }
        }
    }
    idx
}

extern "C" fn present_release_trampoline(opaque: *mut c_void, index: i32, mode: i32) -> bool {
    let ctx = unsafe { &mut *(opaque as *mut PresentJniCtx<'_, '_>) };
    if mode == 0 {
        let _ = unsafe {
            ctx.env.call_method_unchecked(
                ctx.codec,
                ctx.discard,
                ReturnType::Primitive(Primitive::Void),
                &[
                    JValue::Int(index).as_jni(),
                    JValue::Bool(JNI_FALSE).as_jni(),
                ],
            )
        };
    } else {
        #[allow(unused_mut)]
        let mut ts_ns = 0i64;
        if mode == 2 {
            #[cfg(unix)]
            unsafe {
                let mut ts: libc::timespec = std::mem::zeroed();
                if libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) == 0 {
                    ts_ns = (ts.tv_sec as i64) * 1_000_000_000 + (ts.tv_nsec as i64);
                }
            }
        }
        let _ = unsafe {
            ctx.env.call_method_unchecked(
                ctx.codec,
                ctx.present,
                ReturnType::Primitive(Primitive::Void),
                &[
                    JValue::Int(index).as_jni(),
                    JValue::Long(ts_ns).as_jni(),
                ],
            )
        };
    }
    if ctx.env.exception_check().unwrap_or(true) {
        let _ = ctx.env.exception_clear();
        return false;
    }
    true
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_nvstream_jni_MoonBridge_rustPresentLatest<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    codec: JObject<'local>,
    info: JObject<'local>,
    first: jint,
    keep: jboolean,
) -> jlong {
    let Some(c) = bridge::cache() else {
        return -1;
    };
    let (Some(dequeue), Some(discard), Some(present), Some(pts_field)) = (
        c.dequeue_output,
        c.discard_output,
        c.present_output,
        c.output_pts,
    ) else {
        return -1;
    };
    let initial_pts = env
        .get_field_unchecked(&info, pts_field, ReturnType::Primitive(Primitive::Long))
        .ok()
        .and_then(|v| v.j().ok())
        .unwrap_or(0);
    let mut ctx = PresentJniCtx {
        env: &mut env,
        codec: &codec,
        info: &info,
        dequeue,
        discard,
        present,
        pts_field,
        pts: initial_pts,
    };
    let ops = piulink_wire::display_queue::OutputOps {
        next: present_next_trampoline,
        release: present_release_trampoline,
    };
    let result = piulink_wire::display_queue::pl_present_latest(
        (&mut ctx as *mut PresentJniCtx<'_, '_>).cast(),
        first,
        keep == JNI_TRUE,
        &ops,
    );
    let new_pts = ctx.pts;
    if !env.exception_check().unwrap_or(true) {
        let _ = env.set_field_unchecked(&info, pts_field, JValue::Long(new_pts));
    }
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    result
}
