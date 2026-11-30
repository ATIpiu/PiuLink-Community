#include <stdbool.h>
#include <stdint.h>

extern uint64_t pl_android_auto_bitrate_startup(
        int32_t route, int32_t width, int32_t height, int32_t fps,
        int32_t downstreamEstimateKbps, bool saveDataOnMetered,
        int32_t tuning, bool vpnInvite);

JNIEXPORT jlong JNICALL Java_com_limelight_nvstream_jni_MoonBridge_rustAutoBitrateStartup(
        JNIEnv *env, jclass klass, jint route, jint width, jint height, jint fps,
        jint downstreamEstimateKbps, jboolean saveDataOnMetered,
        jint tuning, jboolean vpnInvite) {
    return (jlong)pl_android_auto_bitrate_startup(
            route, width, height, fps, downstreamEstimateKbps,
            saveDataOnMetered == JNI_TRUE, tuning, vpnInvite == JNI_TRUE);
}
