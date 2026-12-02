#include <jni.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

extern int32_t pl_android_trackpad_state_size(void);
extern bool pl_android_trackpad_init(void *state, size_t capacity, int32_t action_index,
                                     int32_t reference_width, int32_t reference_height, int32_t touch_slop);
extern bool pl_android_trackpad_event(void *state, size_t capacity, int32_t kind,
                                      int32_t x, int32_t y, int64_t time, int32_t first_arg,
                                      int32_t second_arg, bool new_finger);

JNIEXPORT jint JNICALL
Java_com_limelight_binding_input_touch_RelativeTouchContext_nativeStateSize(JNIEnv *env, jclass type) {
    (void)env;
    (void)type;
    return pl_android_trackpad_state_size();
}

JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_input_touch_RelativeTouchContext_nativeInit(
        JNIEnv *env, jclass type, jobject buffer, jint action_index, jint reference_width,
        jint reference_height, jint touch_slop) {
    (void)type;
    jlong capacity = (*env)->GetDirectBufferCapacity(env, buffer);
    if (capacity != pl_android_trackpad_state_size()) return JNI_FALSE;

    void *state = (*env)->GetDirectBufferAddress(env, buffer);
    return pl_android_trackpad_init(state, (size_t)capacity, action_index,
                                    reference_width, reference_height, touch_slop);
}

JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_input_touch_RelativeTouchContext_nativeEvent(
        JNIEnv *env, jclass type, jobject buffer, jint kind, jint x, jint y, jlong time,
        jint first_arg, jint second_arg, jboolean new_finger) {
    (void)type;
    jlong capacity = (*env)->GetDirectBufferCapacity(env, buffer);
    if (capacity != pl_android_trackpad_state_size()) return JNI_FALSE;

    void *state = (*env)->GetDirectBufferAddress(env, buffer);
    return pl_android_trackpad_event(state, (size_t)capacity, kind, x, y, time,
                                     first_arg, second_arg, new_finger == JNI_TRUE);
}