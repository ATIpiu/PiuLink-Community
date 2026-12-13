#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupChannel {
    Audio,
    Video,
    Control,
}

impl SetupChannel {
    pub fn from_target(target: &[u8]) -> Option<Self> {
        let after = target
            .windows(b"streamid=".len())
            .position(|window| window.eq_ignore_ascii_case(b"streamid="))
            .map(|pos| &target[pos + b"streamid=".len()..])
            .or_else(|| {
                let separator = target.iter().position(|&byte| byte == b'=')?;
                Some(&target[separator + 1..])
            })?;
        match after.split(|&byte| byte == b'/' || byte == b'&').next()? {
            b"audio" => Some(Self::Audio),
            b"video" => Some(Self::Video),
            b"control" => Some(Self::Control),
            _ => None,
        }
    }
}
