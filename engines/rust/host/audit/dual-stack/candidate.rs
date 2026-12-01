fn report_endpoint(addr: HostAddress) {
    let display = Bind { address: addr.with_port(0), dual_stack: false };
    println!("{} {} {} {}", if addr.ip().is_ipv4() { "v4" } else { "v6" },
             display, addr.advertised_ipv4(), addr.with_port(48010));
}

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
            report_endpoint(addr);
        }
        "accepted" => {
            let listener = Bind::configured("address_family=both").unwrap().tcp(0).unwrap();
            let ip = args[1].parse::<IpAddr>().unwrap();
            let _client = std::net::TcpStream::connect((ip, listener.local_addr().unwrap().port())).unwrap();
            let (server, peer) = listener.accept().unwrap();
            report_endpoint(HostAddress::from(server.local_addr().unwrap()));
            report_endpoint(HostAddress::from(peer));
        }
        _ => panic!("invalid replay fixture"),
    }
}
