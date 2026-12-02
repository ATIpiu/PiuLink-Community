#include <jni.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint8_t *bytes;
    size_t len;
} PlHostXmlResult;

extern PlHostXmlResult pl_android_parse_host_xml(
        const uint8_t *xml, size_t xml_len, const uint8_t *field, size_t field_len);
extern void pl_android_free_host_xml(PlHostXmlResult result);

JNIEXPORT jbyteArray JNICALL
Java_com_limelight_nvstream_http_HostXml_nativeParse(
        JNIEnv *env, jclass type, jbyteArray xml, jbyteArray field) {
    (void)type;
    if (xml == NULL) return NULL;
    size_t xml_len = (size_t)(*env)->GetArrayLength(env, xml);
    size_t field_len = field == NULL ? 0 : (size_t)(*env)->GetArrayLength(env, field);
    jbyte *xml_bytes = (*env)->GetByteArrayElements(env, xml, NULL);
    if (xml_bytes == NULL) return NULL;
    jbyte *field_bytes = field == NULL ? NULL : (*env)->GetByteArrayElements(env, field, NULL);
    if (field != NULL && field_bytes == NULL) {
        (*env)->ReleaseByteArrayElements(env, xml, xml_bytes, JNI_ABORT);
        return NULL;
    }

    PlHostXmlResult result = pl_android_parse_host_xml(
            (const uint8_t *)xml_bytes, xml_len, (const uint8_t *)field_bytes, field_len);
    (*env)->ReleaseByteArrayElements(env, xml, xml_bytes, JNI_ABORT);
    if (field_bytes != NULL) (*env)->ReleaseByteArrayElements(env, field, field_bytes, JNI_ABORT);

    jbyteArray response = (*env)->NewByteArray(env, (jsize)result.len);
    if (response != NULL) {
        (*env)->SetByteArrayRegion(env, response, 0, (jsize)result.len, (const jbyte *)result.bytes);
    }
    pl_android_free_host_xml(result);
    return response;
}
