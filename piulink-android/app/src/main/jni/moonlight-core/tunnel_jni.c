#include <jni.h>

extern JNICALL jlong pl_android_tunnel_start(JNIEnv *env, jclass cls, jstring config_json);
extern JNICALL jlong pl_android_tunnel_start_on_network(
        JNIEnv *env, jclass cls, jstring config_json, jstring iface_name, jlong network_handle);
extern JNICALL jboolean pl_android_tunnel_alive(JNIEnv *env, jclass cls, jlong handle);
extern JNICALL jint pl_android_tunnel_file_transfer_local_port(JNIEnv *env, jclass cls, jlong handle);
extern JNICALL jstring pl_android_tunnel_peer_address(JNIEnv *env, jclass cls, jlong handle);
extern JNICALL jstring pl_android_tunnel_stats_json(JNIEnv *env, jclass cls, jlong handle);
extern JNICALL void pl_android_tunnel_destroy(JNIEnv *env, jclass cls, jlong handle);
extern JNICALL jstring pl_android_tunnel_check_update(
        JNIEnv *env, jclass cls, jstring channel, jstring installed);
extern JNICALL jstring pl_android_tunnel_prepare_confirmed_update(
        JNIEnv *env, jclass cls, jstring channel, jstring installed,
        jstring cache, jstring seed, jstring version, jstring sha256);

JNIEXPORT jlong JNICALL
Java_com_limelight_piulink_NativeTunnel_nativeStart(
        JNIEnv *env, jclass cls, jstring config_json) {
    return pl_android_tunnel_start(env, cls, config_json);
}

JNIEXPORT jlong JNICALL
Java_com_limelight_piulink_NativeTunnel_nativeStartOnNetwork(
        JNIEnv *env, jclass cls, jstring config_json, jstring iface_name, jlong network_handle) {
    return pl_android_tunnel_start_on_network(env, cls, config_json, iface_name, network_handle);
}

JNIEXPORT jboolean JNICALL
Java_com_limelight_piulink_NativeTunnel_nativeAlive(
        JNIEnv *env, jclass cls, jlong handle) {
    return pl_android_tunnel_alive(env, cls, handle);
}

JNIEXPORT jint JNICALL
Java_com_limelight_piulink_NativeTunnel_nativeFileTransferLocalPort(
        JNIEnv *env, jclass cls, jlong handle) {
    return pl_android_tunnel_file_transfer_local_port(env, cls, handle);
}

JNIEXPORT jstring JNICALL
Java_com_limelight_piulink_NativeTunnel_nativePeerAddress(
        JNIEnv *env, jclass cls, jlong handle) {
    return pl_android_tunnel_peer_address(env, cls, handle);
}

JNIEXPORT jstring JNICALL
Java_com_limelight_piulink_NativeTunnel_nativeStatsJson(
        JNIEnv *env, jclass cls, jlong handle) {
    return pl_android_tunnel_stats_json(env, cls, handle);
}

JNIEXPORT void JNICALL
Java_com_limelight_piulink_NativeTunnel_nativeDestroy(
        JNIEnv *env, jclass cls, jlong handle) {
    pl_android_tunnel_destroy(env, cls, handle);
}

JNIEXPORT jstring JNICALL
Java_com_limelight_piulink_NativeTunnel_nativeCheckUpdate(
        JNIEnv *env, jclass cls, jstring channel, jstring installed) {
    return pl_android_tunnel_check_update(env, cls, channel, installed);
}

JNIEXPORT jstring JNICALL
Java_com_limelight_piulink_NativeTunnel_nativePrepareConfirmedUpdate(
        JNIEnv *env, jclass cls, jstring channel, jstring installed,
        jstring cache, jstring seed, jstring version, jstring sha256) {
    return pl_android_tunnel_prepare_confirmed_update(
            env, cls, channel, installed, cache, seed, version, sha256);
}
