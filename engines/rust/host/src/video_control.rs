#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoRequest {
    Keyframe,
    Invalidate { first: i64, last: i64 },
    Extension { operation: u32, value: u32 },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Extension {
    Reply(u32),
    Capabilities,
    Change(RateRequest),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateRequest {
    Manual(u32),
    Adaptive(bool),
}

impl RateRequest {
    pub fn operation(self) -> u32 {
        match self {
            Self::Manual(_) => 1,
            Self::Adaptive(_) => 3,
        }
    }
    pub fn confirmed(self) -> u32 {
        match self {
            Self::Manual(kbps) => kbps,
            Self::Adaptive(on) => 1 + u32::from(on),
        }
    }
}

pub fn extension(operation: u32, value: u32) -> Option<Extension> {
    match (operation, value) {
        (0, _) => Some(Extension::Capabilities),
        (1, 500..=150_000) => Some(Extension::Change(RateRequest::Manual(value))),
        (3, 0 | 1) => Some(Extension::Change(RateRequest::Adaptive(value == 1))),
        (1, _) | (2, 0 | 1) => Some(Extension::Reply(0)),
        _ => None,
    }
}

impl VideoRequest {
    // The client may append a third 64-bit field to the invalidation range.
    pub fn decode(kind: u16, payload: &[u8]) -> Option<Self> {
        match kind {
            0x55a0 if payload.len() == 8 => Some(Self::Extension {
                operation: u32::from_le_bytes(payload[..4].try_into().ok()?),
                value: u32::from_le_bytes(payload[4..].try_into().ok()?),
            }),
            0x0302 => Some(Self::Keyframe),
            0x0301 => Some(Self::Invalidate {
                first: i64::from_le_bytes(payload.get(..8)?.try_into().ok()?),
                last: i64::from_le_bytes(payload.get(8..16)?.try_into().ok()?),
            }),
            _ => None,
        }
    }
}
