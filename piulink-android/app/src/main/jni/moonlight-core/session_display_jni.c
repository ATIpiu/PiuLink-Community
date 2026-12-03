#include <jni.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

extern size_t pl_android_resolution_choices(
        int32_t desktop_width, int32_t desktop_height, int32_t desktop_hz,
        int32_t video_width, int32_t video_height,
        const int32_t (*candidates)[4], size_t count, int32_t *output);

JNIEXPORT jintArray JNICALL Java_com_limelight_nvstream_jni_AndroidSessionDisplayPolicy_resolutions(
        JNIEnv *env, jclass type, jint desktop_width, jint desktop_height, jint desktop_hz,
        jint video_width, jint video_height, jintArray candidates) {
    (void)type;
    jsize length = (*env)->GetArrayLength(env, candidates);
    if (length == 0) {
        jint selected = -1;
        jintArray result = (*env)->NewIntArray(env, 1);
        if (result != NULL) (*env)->SetIntArrayRegion(env, result, 0, 1, &selected);
        return result;
    }
    size_t count = (size_t)length / 4;
    jint *output = malloc((1 + 2 * count) * sizeof(*output));
    if (output == NULL) {
        jclass out_of_memory = (*env)->FindClass(env, "java/lang/OutOfMemoryError");
        if (out_of_memory != NULL) (*env)->ThrowNew(env, out_of_memory, "Display resolution choices");
        return NULL;
    }
    jintArray result = NULL;
    const jint *input = (*env)->GetIntArrayElements(env, candidates, NULL);
    if (input != NULL) {
        jsize written = (jsize)pl_android_resolution_choices(
                desktop_width, desktop_height, desktop_hz, video_width, video_height,
                (const int32_t (*)[4])input, count, output);
        (*env)->ReleaseIntArrayElements(env, candidates, (jint *)input, JNI_ABORT);
        result = (*env)->NewIntArray(env, written);
        if (result != NULL) (*env)->SetIntArrayRegion(env, result, 0, written, output);
    }
    free(output);
    return result;
}
