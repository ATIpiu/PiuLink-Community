use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{collections::HashSet, env, fs};

mod paired_clients;

fn main() -> Result<()> {
    let path = env::args_os().nth(1).context("missing fixture")?;
    let mut state: Value = serde_json::from_slice(&fs::read(path)?)?;
    let original_ids: HashSet<String> = state["root"]["named_devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d["uuid"].as_str().map(str::to_owned))
        .collect();
    let migrated = paired_clients::migrate_legacy(&mut state)?;
    let mut result = paired_clients::list(&state)?;
    // Verify persisted IDs, including on a second load with the input serialized to disk format.
    let mut reloaded: Value = serde_json::from_slice(&serde_json::to_vec(&state)?)?;
    ensure!(!paired_clients::migrate_legacy(&mut reloaded)? && reloaded == state);
    let mut generated = HashSet::new();
    for row in result["named_certs"].as_array_mut().unwrap() {
        let id = row["uuid"].as_str().unwrap();
        if !original_ids.contains(id) {
            ensure!(migrated && uuid::Uuid::parse_str(id)?.get_version_num() == 4);
            ensure!(generated.insert(id.to_owned()));
            row["uuid"] = format!("imported-{}", generated.len() - 1).into();
        }
    }
    println!("{}", result);
    Ok(())
}
