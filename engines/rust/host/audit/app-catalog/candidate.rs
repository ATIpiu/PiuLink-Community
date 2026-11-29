mod app_catalog;
mod app_id;

use anyhow::{Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn main() -> Result<()> {
    let file = PathBuf::from(std::env::args_os().nth(1).context("missing fixture")?);
    let root = file.parent().unwrap();
    let catalog = app_catalog::Catalog::open(root, root.into(), false)?;
    let apps = catalog.applications();
    let rows: Vec<_> = apps.iter().map(|app| json!({
        "name": app.name, "id": app.id, "png": hex::encode(Sha256::digest(catalog.artwork(Some(app.id))))
    })).collect();
    println!(
        "{}",
        json!({"management": catalog.management().unwrap_or(json!("invalid")), "apps": rows})
    );
    Ok(())
}
