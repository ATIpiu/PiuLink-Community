pub(super) fn replay() {
    let trace = std::env::args().nth(1).unwrap();
    let mut handshake = Handshake::Starting;
    for event in trace.bytes() {
        if event == b'A' {
            handshake.accept();
        } else {
            let _ = handshake.before_verification();
            print!("{}", u8::from(handshake != Handshake::Untagged));
            if event == b'V' {
                handshake.sent();
            }
        }
    }
    println!();
}
