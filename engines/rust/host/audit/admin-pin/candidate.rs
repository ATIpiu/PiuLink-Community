mod admin_pin;

use serde_json::json;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap();
    let body = std::fs::read(args.next().unwrap())?;
    let request = admin_pin::Request::parse(&body);
    let resumed = request.is_ok() && matches!(mode.as_str(), "http" | "https");
    let code = if request.is_ok() { 200 } else { 400 };
    let name = if resumed { request.unwrap().name } else { String::new() };
    println!("{}", json!({"code":code,"status":resumed,"deny_frames":true,"name":name,"resumed":resumed}));
    Ok(())
}
