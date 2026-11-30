mod engine_config;

use anyhow::{Context, Result};
use serde_json::{json, Value};

fn main() -> Result<()> {
    let path = std::env::args_os().nth(1).context("missing fixture")?;
    let fixture: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let result = match fixture["config"].as_str() {
        Some(config) => json!(engine_config::options(config)),
        None => json!(engine_config::serialize(&fixture["document"])?),
    };
    println!("{result}");
    Ok(())
}
