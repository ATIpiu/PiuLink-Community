pub(super) fn replay() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let start = Instant::now();
    let tokens = Tokens::default();
    for args in args.chunks_exact(4) {
        let time = start + Duration::from_millis(args[1].parse().unwrap());
        let scope = Sha256::digest(args[2].as_bytes()).into();
        if args[0] == "issue" {
            let byte = args[3].as_bytes()[0];
            tokens.remember(scope, Zeroizing::new([byte; TOKEN_BYTES]), time);
            println!("issued {}", args[3].repeat(TOKEN_BYTES));
        } else {
            let value = if args[3] == "-" { "" } else { &args[3] };
            match tokens.verify_at(scope, value, time) {
                Ok(()) => println!("accept"),
                Err(error) => println!("{}", error.message()),
            }
        }
    }
}
