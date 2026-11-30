pub(super) fn replay() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args[0].as_str() {
        "bind" => {
            let mut config = String::new();
            for (key, value) in ["address_family", "bind_address"]
                .into_iter()
                .zip(&args[1..])
            {
                if value != "-" {
                    config.push_str(&format!("{key}={value}\n"));
                }
            }
            match Bind::configured(&config).and_then(|bind| Ok((bind, bind.tcp(0)?))) {
                Ok((bind, _listener)) => println!("{bind}"),
                Err(_) => println!("invalid"),
            }
        }
        "advertise" => {
            let addr: HostAddress = args[1].parse().unwrap();
            println!("{} {}", addr.advertised_ipv4(), addr.with_port(48010));
        }
        _ => panic!("invalid replay fixture"),
    }
}
