#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoRequest {
    Keyframe,
    Invalidate { first: i64, last: i64 },
}

impl VideoRequest {
    // The client may append a third 64-bit field to the invalidation range.
    pub fn decode(kind: u16, payload: &[u8]) -> Option<Self> {
        match kind {
            0x0302 => Some(Self::Keyframe),
            0x0301 => Some(Self::Invalidate {
                first: i64::from_le_bytes(payload.get(..8)?.try_into().ok()?),
                last: i64::from_le_bytes(payload.get(8..16)?.try_into().ok()?),
            }),
            _ => None,
        }
    }
}
