use std::slice;

/// Parses the deliberately small command shape accepted by the Windows Qt
/// streaming bridge and applies the same bounds as the bridge protocol.
/// Returns 1 for bitrate, 2 for content-adaptive, and 0 for invalid input.
fn parse_command(line: &[u8], ceiling_kbps: i32) -> (i32, i32) {
    let mut p = Parser { s: line, i: 0 };
    p.ws();
    if !p.take(b'{') {
        return (0, 0);
    }
    let mut command: Option<&[u8]> = None;
    let mut value: Option<i64> = None;
    let mut has_protocol_version = false;
    loop {
        p.ws();
        if p.take(b'}') {
            break;
        }
        let Some(key) = p.string() else { return (0, 0) };
        p.ws();
        if !p.take(b':') {
            return (0, 0);
        }
        p.ws();
        if key == b"command" {
            if command.is_some() {
                return (0, 0);
            }
            let Some(v) = p.string() else { return (0, 0) };
            command = Some(v);
        } else if key == b"value" {
            if value.is_some() {
                return (0, 0);
            }
            let Some(v) = p.integer() else { return (0, 0) };
            value = Some(v);
        } else if key == b"protocolVersion" {
            if has_protocol_version || p.integer() != Some(1) {
                return (0, 0);
            }
            has_protocol_version = true;
        } else {
            return (0, 0);
        }
        p.ws();
        if p.take(b'}') {
            break;
        }
        if !p.take(b',') {
            return (0, 0);
        }
        p.ws();
        if p.s.get(p.i) == Some(&b'}') {
            return (0, 0);
        }
    }
    p.ws();
    if p.i != line.len() {
        return (0, 0);
    }
    let (Some(command), Some(value)) = (command, value) else {
        return (0, 0);
    };
    match command {
        b"setBitrateKbps" if (500..=500_000).contains(&value) && ceiling_kbps >= 500 => {
            (1, (value as i32).min(ceiling_kbps))
        }
        b"setContentAdaptive" if value == 0 || value == 1 => (2, value as i32),
        _ => (0, 0),
    }
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}
impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }
    fn take(&mut self, b: u8) -> bool {
        if self.s.get(self.i) == Some(&b) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn string(&mut self) -> Option<&'a [u8]> {
        if !self.take(b'"') {
            return None;
        }
        let start = self.i;
        while let Some(&b) = self.s.get(self.i) {
            if b == b'"' {
                let end = self.i;
                self.i += 1;
                return Some(&self.s[start..end]);
            }
            if b == b'\\' || b < 0x20 {
                return None;
            }
            self.i += 1;
        }
        None
    }
    fn integer(&mut self) -> Option<i64> {
        let start = self.i;
        if self.take(b'-') {};
        let digits = self.i;
        while self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
        }
        if self.i == digits || (self.i - digits > 1 && self.s[digits] == b'0') {
            return None;
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()?
            .parse()
            .ok()
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_bridge_command(
    data: *const u8,
    len: usize,
    ceiling_kbps: i32,
    out_value: *mut i32,
) -> i32 {
    if data.is_null() || out_value.is_null() || len == 0 || len > 65_536 {
        return 0;
    }
    let (kind, value) = parse_command(slice::from_raw_parts(data, len), ceiling_kbps);
    if kind != 0 {
        *out_value = value;
    }
    kind
}

#[cfg(test)]
mod tests {
    use super::parse_command;

    #[test]
    fn accepts_valid_bitrate_and_applies_negotiated_ceiling() {
        assert_eq!(
            parse_command(br#"{"command":"setBitrateKbps","value":42000}"#, 20_000),
            (1, 20_000)
        );
    }

    #[test]
    fn accepts_field_order_and_content_adaptive_values() {
        assert_eq!(
            parse_command(br#"{"value":1,"command":"setContentAdaptive"}"#, 30_000),
            (2, 1)
        );
        assert_eq!(
            parse_command(br#"{"command":"setContentAdaptive","value":0}"#, 30_000),
            (2, 0)
        );
    }

    #[test]
    fn accepts_version_one_commands_from_the_wpf_pipe() {
        assert_eq!(
            parse_command(br#"{"protocolVersion":1,"command":"setBitrateKbps","value":45000}"#, 45_000),
            (1, 45_000)
        );
        assert_eq!(
            parse_command(br#"{"value":0,"protocolVersion":1,"command":"setContentAdaptive"}"#, 45_000),
            (2, 0)
        );
    }

    #[test]
    fn rejects_malformed_ambiguous_and_out_of_range_commands() {
        for line in [
            &br#"{"command":"setBitrateKbps","value":499}"#[..],
            &br#"{"command":"setContentAdaptive","value":2}"#[..],
            &br#"{"command":"setContentAdaptive","value":1,}"#[..],
            &br#"{"command":"setBitrateKbps","value":1000,"extra":true}"#[..],
            &br#"{"command":"setBitrateKbps","value":"1000"}"#[..],
            &br#"{"command":"setBitrateKbps","value":1000,"value":2000}"#[..],
            &br#"{"protocolVersion":2,"command":"setBitrateKbps","value":1000}"#[..],
            &br#"{"protocolVersion":1,"protocolVersion":1,"command":"setBitrateKbps","value":1000}"#[..],
            &br#"{"protocolVersion":"1","command":"setBitrateKbps","value":1000}"#[..],
            &b"not-json"[..],
        ] {
            assert_eq!(parse_command(line, 30_000), (0, 0), "{line:?}");
        }
        assert_eq!(
            parse_command(br#"{"command":"setBitrateKbps","value":1000}"#, 400),
            (0, 0)
        );
    }
}
