extern int32_t pl_android_decoder_recovery_merge(int32_t, int32_t);
JNIEXPORT jint JNICALL Java_com_limelight_nvstream_jni_MoonBridge_rustDecoderRecovery(
        JNIEnv *env, jclass klass, jint current, jint exceptionKind) {
    return pl_android_decoder_recovery_merge(current, exceptionKind);
}
