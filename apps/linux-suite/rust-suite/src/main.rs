fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(err) = piulink_linux_suite::run_cli(&args) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}
