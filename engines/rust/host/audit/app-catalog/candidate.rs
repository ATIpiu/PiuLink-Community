mod app_catalog;
mod app_id;
mod engine_config;

// The catalog replay does not open Windows input devices.
mod input {
    pub struct Settings;

    impl Settings {
        pub fn read(_: &str) -> Self {
            Self
        }
    }
}

use anyhow::{Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn main() -> Result<()> {
    let file = PathBuf::from(std::env::args_os().nth(1).context("missing fixture")?);
    let root = file.parent().unwrap();
    let Ok(catalog) = app_catalog::Catalog::open(root, root.into(), false) else {
        println!("\"invalid-config\"");
        return Ok(());
    };
    let apps = catalog.applications();
    let rows: Vec<_> = apps.iter().map(|app| json!({
        "name": app.name, "id": app.id, "png": hex::encode(Sha256::digest(catalog.artwork(Some(app.id)))),
        "prep": app.plan.prep.iter().map(|step| [&step.run,&step.undo]).collect::<Vec<_>>()
    })).collect();
    println!(
        "{}",
        json!({"stream_audio":catalog.stream_audio,"management": catalog.management().unwrap_or(json!("invalid")), "apps": rows})
    );
    Ok(())
}
