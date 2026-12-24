use aes_gcm::{
    aead::{AeadInPlace, KeyInit},
    aes::{
        self,
        cipher::{
            block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, InnerIvInit,
        },
    },
    Aes128Gcm, Nonce, Tag,
};
use std::{cell::RefCell, panic::{catch_unwind, AssertUnwindSafe}, ptr, slice};
use zeroize::Zeroize;

struct CachedControlCipher {
    key: [u8; 16],
    cipher: Aes128Gcm,
}

impl Drop for CachedControlCipher {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

struct CachedOpusCiphers {
    key: [u8; 16],
    enc: aes::Aes128Enc,
    dec: aes::Aes128Dec,
}

impl Drop for CachedOpusCiphers {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

thread_local! {
    static CONTROL_GCM_CACHE: RefCell<Option<CachedControlCipher>> = const { RefCell::new(None) };
    static OPUS_CBC_CACHE: RefCell<Option<CachedOpusCiphers>> = const { RefCell::new(None) };
    static OPUS_AEAD_CACHE: RefCell<Option<CachedControlCipher>> = const { RefCell::new(None) };
}

#[allow(dead_code)]
pub(crate) fn clear_thread_caches() {
    CONTROL_GCM_CACHE.with(|slot| *slot.borrow_mut() = None);
    OPUS_CBC_CACHE.with(|slot| *slot.borrow_mut() = None);
    OPUS_AEAD_CACHE.with(|slot| *slot.borrow_mut() = None);
}

fn ct_eq_16(a: &[u8; 16], b: &[u8; 16]) -> bool {
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// The outer four bytes count only the following sequence, tag and ciphertext.
pub(crate) fn control(key: &[u8], host: bool, encrypt: bool, seq: u32, wire: &mut [u8]) -> bool {
    control_packet(key, true, host, encrypt, seq, wire)
}

fn crypt_control_modern(
    key: &[u8],
    nonce: &Nonce<aes_gcm::aead::consts::U12>,
    body: &mut [u8],
    tag: &mut [u8],
    encrypt: bool,
) -> bool {
    let Ok(key_arr) = <&[u8; 16]>::try_from(key) else {
        return false;
    };
    CONTROL_GCM_CACHE.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let needs_init = match borrow.as_ref() {
            Some(cached) => !ct_eq_16(&cached.key, key_arr),
            None => true,
        };
        if needs_init {
            let Ok(cipher) = Aes128Gcm::new_from_slice(key_arr) else {
                return false;
            };
            *borrow = Some(CachedControlCipher {
                key: *key_arr,
                cipher,
            });
        }
        let aes = &borrow.as_ref().unwrap().cipher;
        if encrypt {
            let Ok(result) = aes.encrypt_in_place_detached(nonce, b"", body) else {
                return false;
            };
            tag.copy_from_slice(&result);
            true
        } else {
            aes.decrypt_in_place_detached(nonce, b"", body, Tag::from_slice(tag))
                .is_ok()
        }
    })
}

pub fn control_packet(
    key: &[u8],
    modern: bool,
    host: bool,
    encrypt: bool,
    seq: u32,
    wire: &mut [u8],
) -> bool {
    let allow_legacy = !modern && std::env::var_os("PIULINK_ALLOW_LEGACY_CONTROL").is_some();
    control_packet_inner(key, modern, allow_legacy, host, encrypt, seq, wire)
}

fn control_packet_inner(
    key: &[u8],
    modern: bool,
    allow_legacy: bool,
    host: bool,
    encrypt: bool,
    seq: u32,
    wire: &mut [u8],
) -> bool {
    if !(28..=65539).contains(&wire.len()) {
        return false;
    }
    if !modern && !allow_legacy {
        // Legacy pre-7.1.431 GFE control encryption (16-byte nonce) is disabled by default;
        // require explicit opt-in via PIULINK_ALLOW_LEGACY_CONTROL matching pair_client.rs.
        return false;
    }
    let length = (wire.len() - 4) as u16;
    let (hdr, body) = wire.split_at_mut(24);
    let seq = if encrypt {
        seq
    } else {
        if hdr[..2] != 1u16.to_le_bytes() || hdr[2..4] != length.to_le_bytes() {
            return false;
        }
        let Ok(seq_bytes) = hdr[4..8].try_into() else {
            return false;
        };
        u32::from_le_bytes(seq_bytes)
    };
    let valid_payload =
        |body: &[u8]| u16::from_le_bytes([body[2], body[3]]) as usize == body.len() - 4;
    if encrypt && !valid_payload(body) {
        return false;
    }
    let sealed = if modern {
        let mut nonce = [0; 12];
        nonce[..4].copy_from_slice(&seq.to_le_bytes());
        nonce[10] = if host { b'H' } else { b'C' };
        nonce[11] = b'C';
        crypt_control_modern(key, (&nonce).into(), body, &mut hdr[8..], encrypt)
    } else {
        use aes_gcm::{aead::generic_array::typenum::U16, AesGcm};
        let mut nonce = [0; 16];
        nonce[..4].copy_from_slice(&seq.to_le_bytes());
        let Ok(aes) = AesGcm::<aes::Aes128, U16>::new_from_slice(key) else {
            return false;
        };
        if encrypt {
            let Ok(result) = aes.encrypt_in_place_detached((&nonce).into(), b"", body) else {
                return false;
            };
            hdr[8..].copy_from_slice(&result);
            true
        } else {
            aes.decrypt_in_place_detached((&nonce).into(), b"", body, Tag::from_slice(&hdr[8..]))
                .is_ok()
        }
    };
    if !sealed {
        return false;
    }
    if encrypt {
        hdr[..2].copy_from_slice(&1u16.to_le_bytes());
        hdr[2..4].copy_from_slice(&length.to_le_bytes());
        hdr[4..8].copy_from_slice(&seq.to_le_bytes());
    }
    encrypt || valid_payload(body)
}

#[no_mangle]
pub unsafe extern "C" fn pl_control_record(
    key: *const u8,
    len: usize,
    host: bool,
    encrypt: bool,
    seq: u32,
    record: *mut u8,
    size: usize,
) -> bool {
    if key.is_null() || len != 16 || record.is_null() || size > 65539 {
        return false;
    }
    catch_unwind(AssertUnwindSafe(|| {
        control(
            slice::from_raw_parts(key, len),
            host,
            encrypt,
            seq,
            slice::from_raw_parts_mut(record, size),
        )
    }))
    .unwrap_or(false)
}

#[no_mangle]
pub unsafe extern "C" fn pl_opus_crypt(
    key: *const u8,
    keylen: usize,
    iv: *const u8,
    encrypt: bool,
    input: *const u8,
    length: usize,
    output: *mut u8,
    cap: usize,
) -> i32 {
    if key.is_null()
        || keylen != 16
        || iv.is_null()
        || input.is_null()
        || output.is_null()
        || length == 0
        || length > 65535
    {
        return -1;
    }
    let needed = if encrypt {
        length / 16 * 16 + 16
    } else {
        length
    };
    if cap < needed || (!encrypt && length % 16 != 0) {
        return -1;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let key = &*key.cast::<[u8; 16]>();
        let iv = &*iv.cast::<[u8; 16]>();
        let disjoint = (input as usize).abs_diff(output as usize) >= needed;

        OPUS_CBC_CACHE.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let needs_init = match borrow.as_ref() {
                Some(cached) => !ct_eq_16(&cached.key, key),
                None => true,
            };
            if needs_init {
                use aes_gcm::aes::cipher::KeyInit as _;
                *borrow = Some(CachedOpusCiphers {
                    key: *key,
                    enc: aes::Aes128Enc::new(key.into()),
                    dec: aes::Aes128Dec::new(key.into()),
                });
            }
            let cached = borrow.as_ref().unwrap();
            if disjoint {
                let src = slice::from_raw_parts(input, length);
                let dst = slice::from_raw_parts_mut(output, needed);
                if encrypt {
                    cbc::Encryptor::<aes::Aes128Enc>::inner_iv_init(cached.enc.clone(), iv.into())
                        .encrypt_padded_b2b_mut::<Pkcs7>(src, dst)
                        .map_or(-1, |x| x.len() as i32)
                } else {
                    cbc::Decryptor::<aes::Aes128Dec>::inner_iv_init(cached.dec.clone(), iv.into())
                        .decrypt_padded_b2b_mut::<Pkcs7>(src, dst)
                        .map_or(-1, |x| x.len() as i32)
                }
            } else {
                ptr::copy(input, output, length);
                let buf = slice::from_raw_parts_mut(output, needed);
                if encrypt {
                    cbc::Encryptor::<aes::Aes128Enc>::inner_iv_init(cached.enc.clone(), iv.into())
                        .encrypt_padded_mut::<Pkcs7>(buf, length)
                        .map_or(-1, |x| x.len() as i32)
                } else {
                    cbc::Decryptor::<aes::Aes128Dec>::inner_iv_init(cached.dec.clone(), iv.into())
                        .decrypt_padded_mut::<Pkcs7>(buf)
                        .map_or(-1, |x| x.len() as i32)
                }
            }
        })
    }))
    .unwrap_or(-1)
}

/// Authenticated Opus audio packet cipher (AES-128-GCM, 12-byte nonce, 16-byte trailing tag).
/// Additive AEAD capability alongside legacy GameStream CBC `pl_opus_crypt`.
#[no_mangle]
pub unsafe extern "C" fn pl_opus_crypt_aead(
    key: *const u8,
    keylen: usize,
    nonce: *const u8,
    noncelen: usize,
    aad: *const u8,
    aadlen: usize,
    encrypt: bool,
    input: *const u8,
    length: usize,
    output: *mut u8,
    cap: usize,
) -> i32 {
    const TAG_LEN: usize = 16;
    if key.is_null()
        || keylen != 16
        || nonce.is_null()
        || noncelen != 12
        || (aadlen > 0 && aad.is_null())
        || aadlen > 1024
        || input.is_null()
        || output.is_null()
        || length == 0
        || length > 65535
    {
        return -1;
    }
    let out_len = if encrypt {
        let Some(n) = length.checked_add(TAG_LEN) else {
            return -1;
        };
        n
    } else {
        if length <= TAG_LEN {
            return -1;
        }
        length - TAG_LEN
    };
    if cap < out_len {
        return -1;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let key_arr = &*key.cast::<[u8; 16]>();
        let nonce_arr = &*nonce.cast::<[u8; 12]>();
        let aad_bytes = if aadlen == 0 {
            &[]
        } else {
            slice::from_raw_parts(aad, aadlen)
        };
        OPUS_AEAD_CACHE.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let needs_init = match borrow.as_ref() {
                Some(cached) => !ct_eq_16(&cached.key, key_arr),
                None => true,
            };
            if needs_init {
                let Ok(cipher) = Aes128Gcm::new_from_slice(key_arr) else {
                    return -1;
                };
                *borrow = Some(CachedControlCipher {
                    key: *key_arr,
                    cipher,
                });
            }
            let aes = &borrow.as_ref().unwrap().cipher;
            let disjoint = (input as usize).abs_diff(output as usize) >= length.max(out_len);
            if disjoint {
                let src = slice::from_raw_parts(input, length);
                let dst = slice::from_raw_parts_mut(output, out_len);
                if encrypt {
                    dst[..length].copy_from_slice(src);
                    let (ct, tag_out) = dst.split_at_mut(length);
                    let Ok(tag) = aes.encrypt_in_place_detached(nonce_arr.into(), aad_bytes, ct) else {
                        return -1;
                    };
                    tag_out.copy_from_slice(&tag);
                    out_len as i32
                } else {
                    let (ct, tag_in) = src.split_at(out_len);
                    dst.copy_from_slice(ct);
                    if aes
                        .decrypt_in_place_detached(
                            nonce_arr.into(),
                            aad_bytes,
                            dst,
                            Tag::from_slice(tag_in),
                        )
                        .is_err()
                    {
                        dst.zeroize();
                        return -1;
                    }
                    out_len as i32
                }
            } else if encrypt {
                ptr::copy(input, output, length);
                let dst = slice::from_raw_parts_mut(output, out_len);
                let (ct, tag_out) = dst.split_at_mut(length);
                let Ok(tag) = aes.encrypt_in_place_detached(nonce_arr.into(), aad_bytes, ct) else {
                    return -1;
                };
                tag_out.copy_from_slice(&tag);
                out_len as i32
            } else {
                let mut tag_buf = [0u8; TAG_LEN];
                ptr::copy_nonoverlapping(input.add(out_len), tag_buf.as_mut_ptr(), TAG_LEN);
                ptr::copy(input, output, out_len);
                let dst = slice::from_raw_parts_mut(output, out_len);
                let res = aes.decrypt_in_place_detached(
                    nonce_arr.into(),
                    aad_bytes,
                    dst,
                    Tag::from_slice(&tag_buf),
                );
                tag_buf.zeroize();
                if res.is_err() {
                    dst.zeroize();
                    return -1;
                }
                out_len as i32
            }
        })
    }))
    .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_direction_and_nested_payload_length() {
        let mut wire = vec![0; 24];
        wire.extend_from_slice(&[0, 2, 2, 0, 4, 0]);
        assert!(control(&[0x65; 16], false, true, 0, &mut wire));
        assert!(!control(&[0x65; 16], true, false, 0, &mut wire));
        let mut truncated = wire.clone();
        truncated.pop();
        assert!(!control(&[0x65; 16], false, false, 0, &mut truncated));
        assert!(control(&[0x65; 16], false, false, 0, &mut wire));
        assert_eq!(&wire[24..], &[0, 2, 2, 0, 4, 0]);
        wire[26] = 4;
        assert!(!control(&[0x65; 16], true, true, 2, &mut wire));

        // Key rotation invalidates cached GCM state cleanly.
        let mut wire2 = vec![0; 24];
        wire2.extend_from_slice(&[0, 2, 2, 0, 7, 9]);
        assert!(control(&[0x99; 16], false, true, 1, &mut wire2));
        assert!(!control(&[0x65; 16], false, false, 1, &mut wire2));
        assert!(control(&[0x99; 16], false, false, 1, &mut wire2));
        assert_eq!(&wire2[24..], &[0, 2, 2, 0, 7, 9]);
    }
    #[test]
    fn opus_cbc_checks_padding_and_output_capacity() {
        let key = [0x03; 16];
        let iv = [0x08; 16];
        let mut buf = [0x41; 64];
        let mut dst = [0u8; 64];
        for n in [1, 15, 16, 17, 31, 32] {
            let len = unsafe {
                pl_opus_crypt(
                    key.as_ptr(),
                    16,
                    iv.as_ptr(),
                    true,
                    buf.as_ptr(),
                    n,
                    dst.as_mut_ptr(),
                    64,
                )
            };
            assert_eq!(len as usize, n / 16 * 16 + 16);
            let clear = unsafe {
                pl_opus_crypt(
                    key.as_ptr(),
                    16,
                    iv.as_ptr(),
                    false,
                    dst.as_ptr(),
                    len as usize,
                    buf.as_mut_ptr(),
                    64,
                )
            };
            assert_eq!(clear, n as i32);
            assert_eq!(&buf[..n], &[0x41; 64][..n]);
            // Also verify overlapping in-place encryption & decryption.
            let mut inplace = [0x41; 64];
            let enc_in = unsafe {
                pl_opus_crypt(
                    key.as_ptr(),
                    16,
                    iv.as_ptr(),
                    true,
                    inplace.as_ptr(),
                    n,
                    inplace.as_mut_ptr(),
                    64,
                )
            };
            assert_eq!(enc_in, len);
            assert_eq!(&inplace[..len as usize], &dst[..len as usize]);
            let dec_in = unsafe {
                pl_opus_crypt(
                    key.as_ptr(),
                    16,
                    iv.as_ptr(),
                    false,
                    inplace.as_ptr(),
                    len as usize,
                    inplace.as_mut_ptr(),
                    64,
                )
            };
            assert_eq!(dec_in, n as i32);
            assert_eq!(&inplace[..n], &[0x41; 64][..n]);
            buf.fill(0x41);
        }
        assert_eq!(
            unsafe {
                pl_opus_crypt(
                    key.as_ptr(),
                    16,
                    iv.as_ptr(),
                    true,
                    buf.as_ptr(),
                    16,
                    dst.as_mut_ptr(),
                    16,
                )
            },
            -1
        );
    }

    #[test]
    fn legacy_control_mode_is_rejected() {
        let mut wire = vec![0; 24];
        wire.extend_from_slice(&[0, 2, 2, 0, 4, 0]);
        assert!(!control_packet(&[0x65; 16], false, false, true, 0, &mut wire));
        assert!(!control_packet(&[0x65; 16], false, true, false, 0, &mut wire));
    }

    #[test]
    fn legacy_control_mode_does_not_truncate_seq_or_reuse_nonce_at_256() {
        let key = [0x65; 16];
        let payload = [0, 2, 2, 0, 4, 0];

        let mut wire0 = vec![0; 24];
        wire0.extend_from_slice(&payload);
        assert!(control_packet_inner(&key, false, true, false, true, 0, &mut wire0));

        let mut wire256 = vec![0; 24];
        wire256.extend_from_slice(&payload);
        assert!(control_packet_inner(&key, false, true, false, true, 256, &mut wire256));

        // Full 4-byte little-endian seq in nonce ensures seq=0 and seq=256 produce distinct
        // ciphertexts and authentication tags (no 1-byte nonce truncation / reuse).
        assert_ne!(&wire0[8..24], &wire256[8..24]);
        assert_ne!(&wire0[24..], &wire256[24..]);

        // Tampering seq header from 256 -> 0 must fail authentication.
        let mut forged = wire256.clone();
        forged[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(!control_packet_inner(&key, false, true, false, false, 0, &mut forged));

        // Legitimate decryption of both seq=0 and seq=256 succeeds.
        assert!(control_packet_inner(&key, false, true, false, false, 0, &mut wire0));
        assert_eq!(&wire0[24..], &payload);
        assert!(control_packet_inner(&key, false, true, false, false, 0, &mut wire256));
        assert_eq!(&wire256[24..], &payload);
    }

    #[test]
    fn opus_aead_roundtrip_and_tamper_rejection() {
        let key = [0x22; 16];
        let nonce = [0x33; 12];
        let aad = b"rtp-hdr";
        let plain = b"opus frame bytes";
        let mut sealed = [0u8; 64];
        let sealed_len = unsafe {
            pl_opus_crypt_aead(
                key.as_ptr(),
                16,
                nonce.as_ptr(),
                12,
                aad.as_ptr(),
                aad.len(),
                true,
                plain.as_ptr(),
                plain.len(),
                sealed.as_mut_ptr(),
                sealed.len(),
            )
        };
        assert_eq!(sealed_len as usize, plain.len() + 16);

        let mut out = [0u8; 64];
        let dec_len = unsafe {
            pl_opus_crypt_aead(
                key.as_ptr(),
                16,
                nonce.as_ptr(),
                12,
                aad.as_ptr(),
                aad.len(),
                false,
                sealed.as_ptr(),
                sealed_len as usize,
                out.as_mut_ptr(),
                out.len(),
            )
        };
        assert_eq!(dec_len as usize, plain.len());
        assert_eq!(&out[..plain.len()], plain);

        // Tamper tag -> fails and zeroes output.
        sealed[plain.len()] ^= 1;
        assert_eq!(
            unsafe {
                pl_opus_crypt_aead(
                    key.as_ptr(),
                    16,
                    nonce.as_ptr(),
                    12,
                    aad.as_ptr(),
                    aad.len(),
                    false,
                    sealed.as_ptr(),
                    sealed_len as usize,
                    out.as_mut_ptr(),
                    out.len(),
                )
            },
            -1
        );
        assert!(out[..plain.len()].iter().all(|&b| b == 0));

        // Null pointer checks.
        assert_eq!(
            unsafe {
                pl_opus_crypt_aead(
                    ptr::null(),
                    16,
                    nonce.as_ptr(),
                    12,
                    ptr::null(),
                    0,
                    true,
                    plain.as_ptr(),
                    plain.len(),
                    out.as_mut_ptr(),
                    out.len(),
                )
            },
            -1
        );
    }

    #[test]
    fn opus_aead_in_place_and_overlapping_buffers_work_without_aliasing() {
        let key = [0x2a; 16];
        let nonce = [0x11; 12];
        let aad = b"opus-aead-inplace";
        let plain = b"audio frame payload for in-place encryption";

        // Exact in-place (input == output) encrypt and decrypt.
        let mut buf = vec![0u8; plain.len() + 16];
        buf[..plain.len()].copy_from_slice(plain);
        let sealed_len = unsafe {
            pl_opus_crypt_aead(
                key.as_ptr(),
                16,
                nonce.as_ptr(),
                12,
                aad.as_ptr(),
                aad.len(),
                true,
                buf.as_ptr(),
                plain.len(),
                buf.as_mut_ptr(),
                buf.len(),
            )
        };
        assert_eq!(sealed_len as usize, plain.len() + 16);
        let open_len = unsafe {
            pl_opus_crypt_aead(
                key.as_ptr(),
                16,
                nonce.as_ptr(),
                12,
                aad.as_ptr(),
                aad.len(),
                false,
                buf.as_ptr(),
                sealed_len as usize,
                buf.as_mut_ptr(),
                buf.len(),
            )
        };
        assert_eq!(open_len as usize, plain.len());
        assert_eq!(&buf[..plain.len()], plain);

        // Partial overlap (output shifted forward by 4 bytes).
        let mut ov = vec![0u8; plain.len() + 24];
        ov[..plain.len()].copy_from_slice(plain);
        let ov_sealed = unsafe {
            pl_opus_crypt_aead(
                key.as_ptr(),
                16,
                nonce.as_ptr(),
                12,
                aad.as_ptr(),
                aad.len(),
                true,
                ov.as_ptr(),
                plain.len(),
                ov.as_mut_ptr().add(4),
                ov.len() - 4,
            )
        };
        assert_eq!(ov_sealed as usize, plain.len() + 16);
        let ov_open = unsafe {
            pl_opus_crypt_aead(
                key.as_ptr(),
                16,
                nonce.as_ptr(),
                12,
                aad.as_ptr(),
                aad.len(),
                false,
                ov.as_ptr().add(4),
                ov_sealed as usize,
                ov.as_mut_ptr(),
                ov.len(),
            )
        };
        assert_eq!(ov_open as usize, plain.len());
        assert_eq!(&ov[..plain.len()], plain);
    }
}
