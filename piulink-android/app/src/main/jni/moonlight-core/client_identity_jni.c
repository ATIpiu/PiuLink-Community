#include <jni.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include <openssl/crypto.h>
#include <openssl/evp.h>
#include <openssl/rsa.h>

typedef struct {
    uint8_t pem[4096];
    uint8_t pkcs8[4096];
    size_t pem_len;
    size_t pkcs8_len;
} PlIdentityBytes;

extern bool pl_android_generate_client_identity(
        const char *not_before, const char *not_after, PlIdentityBytes *output);

EVP_PKEY *pl_android_new_rsa_key(void) {
    EVP_PKEY_CTX *context = EVP_PKEY_CTX_new_id(EVP_PKEY_RSA, NULL);
    if (context == NULL) return NULL;

    EVP_PKEY *key = NULL;
    if (EVP_PKEY_keygen_init(context) <= 0 ||
            EVP_PKEY_CTX_set_rsa_keygen_bits(context, 2048) <= 0 ||
            EVP_PKEY_keygen(context, &key) <= 0) {
        EVP_PKEY_free(key);
        key = NULL;
    }
    EVP_PKEY_CTX_free(context);
    return key;
}

JNIEXPORT jobjectArray JNICALL
Java_com_limelight_binding_crypto_AndroidCryptoProvider_nativeGenerateIdentity(
        JNIEnv *env, jclass type, jstring not_before, jstring not_after) {
    (void)type;
    const char *start = (*env)->GetStringUTFChars(env, not_before, NULL);
    if (start == NULL) return NULL;
    const char *end = (*env)->GetStringUTFChars(env, not_after, NULL);
    PlIdentityBytes bytes = {0};
    bool generated = false;
    if (end != NULL) {
        generated = pl_android_generate_client_identity(start, end, &bytes);
        (*env)->ReleaseStringUTFChars(env, not_after, end);
    }
    (*env)->ReleaseStringUTFChars(env, not_before, start);

    jobjectArray pair = NULL;
    if (!generated) goto done;
    jclass byte_array = (*env)->FindClass(env, "[B");
    if (byte_array == NULL) goto done;
    pair = (*env)->NewObjectArray(env, 2, byte_array, NULL);
    if (pair == NULL) goto done;

    jbyteArray pem = (*env)->NewByteArray(env, (jsize)bytes.pem_len);
    if (pem == NULL) goto done;
    (*env)->SetByteArrayRegion(env, pem, 0, (jsize)bytes.pem_len, (const jbyte *)bytes.pem);
    if ((*env)->ExceptionCheck(env)) goto done;
    jbyteArray key = (*env)->NewByteArray(env, (jsize)bytes.pkcs8_len);
    if (key == NULL) goto done;
    (*env)->SetByteArrayRegion(env, key, 0, (jsize)bytes.pkcs8_len, (const jbyte *)bytes.pkcs8);
    if ((*env)->ExceptionCheck(env)) goto done;
    (*env)->SetObjectArrayElement(env, pair, 0, pem);
    if ((*env)->ExceptionCheck(env)) goto done;
    (*env)->SetObjectArrayElement(env, pair, 1, key);

done:
    OPENSSL_cleanse(bytes.pkcs8, sizeof(bytes.pkcs8));
    return (*env)->ExceptionCheck(env) ? NULL : pair;
}
