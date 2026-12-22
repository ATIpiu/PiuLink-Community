use piulink_assist::{Report, client::*};
fn main() -> Result<()> {
    let code = std::env::args()
        .nth(1)
        .ok_or("usage: assist-cli 12345678")?;
    if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid code".into());
    }
    let key = std::env::var("ASSIST_KEY")?;
    let mut s = open("join")?;
    s.send(format!("{key} {code}").into())?;
    let data = read(&mut s)?;
    match data.as_str() {
        "denied" | "unauthorized" | "invalid" => return Err(data.into()),
        _ => {}
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::from_str::<Report>(&data)?)?
    );
    Ok(())
}
