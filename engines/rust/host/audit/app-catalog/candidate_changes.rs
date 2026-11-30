mod changes;

use anyhow::{Context, Result};
use serde_json::{json, Value};

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .context("missing input fixture")?;
    let mut input: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let change = match input.get_mut("save") {
        Some(body) => changes::Change::Save(body.take()),
        None => changes::Change::Delete(
            input["delete"]
                .as_u64()
                .context("invalid fixture index")?
                .try_into()?,
        ),
    };
    let catalog = input["catalog"]
        .as_str()
        .context("invalid fixture catalog")?;
    let result = match change.apply(catalog.as_bytes()) {
        Ok(bytes) => json!({"catalog":serde_json::from_slice::<Value>(&bytes)?,"status":true}),
        Err(_) => json!({"status":false}),
    };
    println!("{result}");
    Ok(())
}
