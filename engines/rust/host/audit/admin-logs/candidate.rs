mod diagnostics {
    include!("diagnostics.rs");

    pub fn replay(encoded: &str) -> String {
        let mut log = Diagnostics::default();
        for (worker, events) in encoded.split('|').enumerate() {
            if worker != 0 {
                let saved = encode_history(&log.shared.state.lock().unwrap().entries);
                log = Diagnostics::with_entries(decode_history(&saved).unwrap());
            }
            for (elapsed, event) in events.chars().enumerate() {
                let event = match event {
                    'a' => Event::AudioRecoveryFailed,
                    'u' => Event::UpnpUnavailable,
                    'd' => Event::DiscoveryUnavailable,
                    'r' => Event::ListenersReady,
                    'v' => Event::VideoEncoderReady,
                    'x' => Event::VideoEncoderUnavailable,
                    'n' => Event::SessionNegotiating,
                    'p' => Event::SessionNegotiated,
                    'f' => Event::FirstVideoFrameSent,
                    'e' => Event::SessionEnded,
                    's' => Event::NegotiationEnded,
                    'z' => Event::SessionFailed,
                    _ => panic!("invalid fixture"),
                };
                log.record_at(event, || elapsed as u128);
            }
        }
        log.snapshot()
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    assert!(args.next().is_some());
    let events = args.next().expect("event fixture");
    assert!(args.next().is_none());
    print!(
        "200\nContent-Type: text/plain\nX-Frame-Options: DENY\nContent-Security-Policy: frame-ancestors 'none';\n\n{}",
        diagnostics::replay(&events)
    );
}
