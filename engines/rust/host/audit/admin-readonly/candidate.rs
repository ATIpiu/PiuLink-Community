mod engine_config;
mod vigembus_status;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().expect("missing mode");
    let argument = args.next().expect("missing fixture");
    assert!(args.next().is_none());
    let response = match mode.to_str() {
        Some("locale") => {
            let bytes = std::fs::read_to_string(argument).unwrap();
            serde_json::json!({"status":true,"locale":engine_config::locale(&bytes)})
        }
        Some("driver") => {
            if argument != "actual" {
                std::env::set_var("SystemRoot", argument);
            }
            vigembus_status::status()
        }
        _ => panic!("unknown mode"),
    };
    println!("{response}");
}
