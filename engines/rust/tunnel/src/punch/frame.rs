use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

pub const MAGIC_BYTE: u8 = 0x09;
pub const PUNCH_MAGIC: [u8; 4] = [MAGIC_BYTE, b'P', b'L', b'3'];
pub const PUNCH_FRAME_LEN: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum FrameKind {
    Ping = 1,
    Pong = 2,
    Confirm = 3,
    ConfirmAck = 4,
}

impl FrameKind {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Ping),
            2 => Some(Self::Pong),
            3 => Some(Self::Confirm),
            4 => Some(Self::ConfirmAck),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct PunchCrypto {
    session_tag: [u8; 8],
    punch_key: [u8; 32],
}

impl Drop for PunchCrypto {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.punch_key.zeroize();
    }
}

impl PunchCrypto {
    pub(super) fn new(secret: &[u8; 32], lease_id: &str) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(lease_id.as_bytes()), secret);
        let mut session_tag = [0u8; 8];
        hk.expand(b"piulink-punch-v3/tag", &mut session_tag)
            .expect("8B tag expand");
        let mut punch_key = [0u8; 32];
        hk.expand(b"piulink-punch-v3/mac", &mut punch_key)
            .expect("32B key expand");
        Self {
            session_tag,
            punch_key,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PunchFrame {
    pub(super) kind: FrameKind,
    pub(super) stage: u8,
    pub(super) flags: u8,
    pub(super) tx_id: u64,
    pub(super) cand_id: u32,
    pub(super) send_ts_ms: u32,
}

impl PunchFrame {
    pub(super) fn encode(&self, crypto: &PunchCrypto) -> [u8; PUNCH_FRAME_LEN] {
        let mut out = [0u8; PUNCH_FRAME_LEN];
        out[0..4].copy_from_slice(&PUNCH_MAGIC);
        out[4] = 1; // version
        out[5] = self.kind as u8;
        out[6] = self.stage;
        out[7] = self.flags;
        out[8..16].copy_from_slice(&crypto.session_tag);
        out[16..24].copy_from_slice(&self.tx_id.to_be_bytes());
        out[24..28].copy_from_slice(&self.cand_id.to_be_bytes());
        out[28..32].copy_from_slice(&self.send_ts_ms.to_be_bytes());
        let mut mac = Hmac::<Sha256>::new_from_slice(&crypto.punch_key).unwrap();
        mac.update(&out[0..32]);
        let digest = mac.finalize().into_bytes();
        out[32..48].copy_from_slice(&digest[..16]);
        out
    }

    pub(super) fn decode(buf: &[u8], crypto: &PunchCrypto) -> Option<Self> {
        if buf.len() != PUNCH_FRAME_LEN || buf[0..4] != PUNCH_MAGIC || buf[4] != 1 {
            return None;
        }
        if !bool::from(buf[8..16].ct_eq(&crypto.session_tag)) {
            return None;
        }
        let kind = FrameKind::from_u8(buf[5])?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&crypto.punch_key).unwrap();
        mac.update(&buf[0..32]);
        let expected = mac.finalize().into_bytes();
        if !bool::from(buf[32..48].ct_eq(&expected[..16])) {
            return None;
        }
        Some(Self {
            kind,
            stage: buf[6],
            flags: buf[7],
            tx_id: u64::from_be_bytes(buf[16..24].try_into().unwrap()),
            cand_id: u32::from_be_bytes(buf[24..28].try_into().unwrap()),
            send_ts_ms: u32::from_be_bytes(buf[28..32].try_into().unwrap()),
        })
    }
}

