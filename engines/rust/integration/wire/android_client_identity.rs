//! Self-signed GameStream client identity using the linked OpenSSL SDK.

use std::ffi::{c_char, c_int, c_long, c_void};
use std::ptr::{null_mut, NonNull};

const IDENTITY_CAPACITY: usize = 4096;
const MBSTRING_ASC: c_int = 0x1001;

#[repr(C)]
pub struct IdentityBytes {
    pem: [u8; IDENTITY_CAPACITY],
    pkcs8: [u8; IDENTITY_CAPACITY],
    pem_len: usize,
    pkcs8_len: usize,
}

extern "C" {
    fn pl_android_new_rsa_key() -> *mut c_void;
    fn EVP_PKEY_free(key: *mut c_void);
    fn EVP_PKEY2PKCS8(key: *mut c_void) -> *mut c_void;
    fn EVP_sha256() -> *const c_void;
    fn RAND_bytes(buffer: *mut u8, length: c_int) -> c_int;
    fn ASN1_INTEGER_set_uint64(integer: *mut c_void, value: u64) -> c_int;
    fn ASN1_TIME_set_string_X509(time: *mut c_void, value: *const c_char) -> c_int;
    fn X509_new() -> *mut c_void;
    fn X509_free(cert: *mut c_void);
    fn X509_set_version(cert: *mut c_void, version: c_long) -> c_int;
    fn X509_get_serialNumber(cert: *mut c_void) -> *mut c_void;
    fn X509_getm_notBefore(cert: *mut c_void) -> *mut c_void;
    fn X509_getm_notAfter(cert: *mut c_void) -> *mut c_void;
    fn X509_set_pubkey(cert: *mut c_void, key: *mut c_void) -> c_int;
    fn X509_get_subject_name(cert: *const c_void) -> *mut c_void;
    fn X509_NAME_add_entry_by_txt(
        name: *mut c_void,
        field: *const c_char,
        encoding: c_int,
        bytes: *const u8,
        length: c_int,
        location: c_int,
        set: c_int,
    ) -> c_int;
    fn X509_set_issuer_name(cert: *mut c_void, name: *mut c_void) -> c_int;
    fn X509_sign(cert: *mut c_void, key: *mut c_void, digest: *const c_void) -> c_int;
    fn BIO_s_mem() -> *const c_void;
    fn BIO_new(method: *const c_void) -> *mut c_void;
    fn BIO_free(memory: *mut c_void) -> c_int;
    fn BIO_ctrl_pending(memory: *mut c_void) -> usize;
    fn BIO_read(memory: *mut c_void, output: *mut c_void, output_len: c_int) -> c_int;
    fn PEM_write_bio_X509(memory: *mut c_void, cert: *mut c_void) -> c_int;
    fn i2d_PKCS8_PRIV_KEY_INFO(info: *const c_void, output: *mut *mut u8) -> c_int;
    fn PKCS8_PRIV_KEY_INFO_free(info: *mut c_void);
}

struct OpenSslObject {
    raw: NonNull<c_void>,
    release: unsafe extern "C" fn(*mut c_void),
}

impl OpenSslObject {
    fn new(raw: *mut c_void, release: unsafe extern "C" fn(*mut c_void)) -> Option<Self> {
        Some(Self { raw: NonNull::new(raw)?, release })
    }

    fn as_ptr(&self) -> *mut c_void {
        self.raw.as_ptr()
    }
}

impl Drop for OpenSslObject {
    fn drop(&mut self) {
        unsafe { (self.release)(self.as_ptr()) }
    }
}

unsafe extern "C" fn release_bio(memory: *mut c_void) {
    BIO_free(memory);
}

unsafe fn generate(
    not_before: *const c_char,
    not_after: *const c_char,
    output: &mut IdentityBytes,
) -> Option<()> {
    let key = OpenSslObject::new(pl_android_new_rsa_key(), EVP_PKEY_free)?;
    let certificate = OpenSslObject::new(X509_new(), X509_free)?;
    let cert = certificate.as_ptr();
    let mut random = [0u8; 8];
    if RAND_bytes(random.as_mut_ptr(), random.len() as c_int) != 1 {
        return None;
    }
    let serial = (u64::from_be_bytes(random) >> 1).max(1);
    let subject = X509_get_subject_name(cert);
    let name = b"NVIDIA GameStream Client";
    if subject.is_null()
        || X509_set_version(cert, 2) != 1
        || ASN1_INTEGER_set_uint64(X509_get_serialNumber(cert), serial) != 1
        || ASN1_TIME_set_string_X509(X509_getm_notBefore(cert), not_before) != 1
        || ASN1_TIME_set_string_X509(X509_getm_notAfter(cert), not_after) != 1
        || X509_NAME_add_entry_by_txt(
            subject, c"CN".as_ptr(), MBSTRING_ASC, name.as_ptr(), name.len() as c_int, -1, 0,
        ) != 1
        || X509_set_issuer_name(cert, subject) != 1
        || X509_set_pubkey(cert, key.as_ptr()) != 1
        || X509_sign(cert, key.as_ptr(), EVP_sha256()) <= 0
    {
        return None;
    }

    let pem = OpenSslObject::new(BIO_new(BIO_s_mem()), release_bio)?;
    if PEM_write_bio_X509(pem.as_ptr(), cert) != 1 {
        return None;
    }
    let pem_len = BIO_ctrl_pending(pem.as_ptr());
    if pem_len == 0 || pem_len > output.pem.len()
        || BIO_read(pem.as_ptr(), output.pem.as_mut_ptr().cast(), pem_len as c_int) != pem_len as c_int
    {
        return None;
    }

    let key_info = OpenSslObject::new(EVP_PKEY2PKCS8(key.as_ptr()), PKCS8_PRIV_KEY_INFO_free)?;
    let pkcs8_len = i2d_PKCS8_PRIV_KEY_INFO(key_info.as_ptr(), null_mut());
    if pkcs8_len <= 0 || pkcs8_len as usize > output.pkcs8.len() {
        return None;
    }
    let mut cursor = output.pkcs8.as_mut_ptr();
    if i2d_PKCS8_PRIV_KEY_INFO(key_info.as_ptr(), &mut cursor) != pkcs8_len {
        return None;
    }
    output.pem_len = pem_len;
    output.pkcs8_len = pkcs8_len as usize;
    Some(())
}

/// # Safety
/// Dates are NUL-terminated ASN.1 time strings. The caller supplies a live,
/// initialized output struct and erases its private key after consuming it.
#[no_mangle]
pub unsafe extern "C" fn pl_android_generate_client_identity(
    not_before: *const c_char,
    not_after: *const c_char,
    output: *mut IdentityBytes,
) -> bool {
    let Some(output) = output.as_mut() else { return false; };
    output.pem_len = 0;
    output.pkcs8_len = 0;
    !not_before.is_null() && !not_after.is_null()
        && generate(not_before, not_after, output).is_some()
}
