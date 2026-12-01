#define PL_ANDROID_FEEDBACK_STATE_BYTES 88
extern bool pl_android_auto_bitrate_feedback_init(uint8_t *, uintptr_t, bool, int32_t, int32_t, bool);
extern int32_t pl_android_auto_bitrate_feedback_step(uint8_t *, uintptr_t, int32_t, int32_t, int32_t, int32_t, int32_t, int64_t);

JNIEXPORT jboolean JNICALL Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateFeedbackInit(
        JNIEnv *env, jclass klass, jbyteArray state, jboolean vpn, jint startup, jint bandwidth, jboolean hold) {
    if (state == NULL || (*env)->GetArrayLength(env, state) != PL_ANDROID_FEEDBACK_STATE_BYTES) return JNI_FALSE;
    uint8_t bytes[PL_ANDROID_FEEDBACK_STATE_BYTES] = {0};
    bool ok = pl_android_auto_bitrate_feedback_init(bytes, sizeof(bytes), vpn == JNI_TRUE, startup, bandwidth, hold == JNI_TRUE);
    if (ok) (*env)->SetByteArrayRegion(env, state, 0, sizeof(bytes), (const jbyte *)bytes);
    return ok ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT jint JNICALL Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateFeedbackStep(
        JNIEnv *env, jclass klass, jbyteArray state, jint applied, jint received, jint lost,
        jint frames, jint rtt, jlong now) {
    if (state == NULL || (*env)->GetArrayLength(env, state) != PL_ANDROID_FEEDBACK_STATE_BYTES) return 0;
    uint8_t bytes[PL_ANDROID_FEEDBACK_STATE_BYTES];
    (*env)->GetByteArrayRegion(env, state, 0, sizeof(bytes), (jbyte *)bytes);
    if ((*env)->ExceptionCheck(env)) return 0;
    jint target = pl_android_auto_bitrate_feedback_step(bytes, sizeof(bytes), applied, received, lost, frames, rtt, now);
    (*env)->SetByteArrayRegion(env, state, 0, sizeof(bytes), (const jbyte *)bytes);
    return target;
}
