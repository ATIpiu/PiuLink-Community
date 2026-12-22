use std::io;

use piulink_wire::session as wire_session;

use super::NegotiatedOpus;

pub(super) fn select_video_format(sdp: &str, client: u32, host: u32) -> i32 {
    let mut fmt = 1i32;
    let mut normal = wire_session::Opus::default();
    let mut high = wire_session::Opus::default();
    let mut hq = false;
    let mut rfi = false;
    let rc = unsafe {
        wire_session::pl_rtsp_describe(
            sdp.as_ptr(),
            sdp.len() as i32,
            client,
            host,
            2,
            &mut fmt,
            &mut normal,
            &mut high,
            &mut hq,
            &mut rfi,
        )
    };
    if rc == 0 {
        fmt
    } else {
        1
    }
}

pub(super) fn parse_opus_layouts(
    sdp: &str,
    channels: usize,
) -> io::Result<(bool, NegotiatedOpus, NegotiatedOpus)> {
    let base = NegotiatedOpus {
        sample_rate: 48_000,
        channels,
        streams: 1,
        coupled: 1,
        samples_per_frame: 240,
        mapping: [0, 1, 0, 0, 0, 0, 0, 0],
    };
    if channels == 2 {
        return Ok((false, base.clone(), base));
    }
    let prefix = format!("a=fmtp:97 surround-params={channels}");
    let mut parsed = Vec::new();
    for line in sdp.lines() {
        if let Some(rest) = line.strip_prefix(&prefix) {
            if let Some(bytes) = rest.as_bytes().get(..channels + 2) {
                if bytes.iter().all(u8::is_ascii_digit) {
                    let streams = usize::from(bytes[0] - b'0');
                    let coupled = usize::from(bytes[1] - b'0');
                    let mut map = [0u8; 8];
                    for i in 0..channels {
                        map[i] = bytes[i + 2] - b'0';
                    }
                    if streams > 0 && coupled <= streams && streams + coupled == channels {
                        if parsed.is_empty() && matches!(channels, 6 | 8) {
                            map[3..channels].rotate_right(1);
                        }
                        parsed.push(NegotiatedOpus {
                            sample_rate: 48_000,
                            channels,
                            streams,
                            coupled,
                            samples_per_frame: 240,
                            mapping: map,
                        });
                    }
                }
            }
        }
    }
    if let Some(first) = parsed.first().cloned() {
        let second = parsed.get(1).cloned().unwrap_or_else(|| first.clone());
        return Ok((parsed.len() >= 2, first, second));
    }
    if channels == 6 {
        let fallback = NegotiatedOpus {
            sample_rate: 48_000,
            channels: 6,
            streams: 4,
            coupled: 2,
            samples_per_frame: 240,
            mapping: [0, 4, 1, 5, 2, 3, 0, 0],
        };
        return Ok((false, fallback.clone(), fallback));
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "Unsupported Opus surround layout",
    ))
}

pub(super) fn sdp_value(sdp: &str, name: &str) -> Option<u32> {
    let raw = sdp
        .lines()
        .filter_map(|l| l.strip_prefix("a=")?.split_once(':'))
        .find(|(k, _)| *k == name)?
        .1
        .trim();
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        raw.parse().ok()
    }
}
