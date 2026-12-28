use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn normalize_key(host_key: &str) -> Option<String> {
    let trimmed = host_key.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn valid_password(password: &str) -> bool {
    let trimmed = password.trim();
    let count = trimmed.chars().count();
    count > 0 && count <= 128 && !trimmed.chars().any(|c| c.is_control())
}

fn store_path(base_dir: &Path) -> PathBuf {
    base_dir.join("remembered_passwords.json")
}

fn load_map(path: &Path) -> BTreeMap<String, String> {
    let Ok(text) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    serde_json::from_str::<BTreeMap<String, String>>(&text).unwrap_or_default()
}

fn save_map(path: &Path, map: &BTreeMap<String, String>) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(map)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(body.as_bytes())?;
    file.sync_all()?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_password(base_dir: &Path, host_key: &str) -> Option<String> {
    let key = normalize_key(host_key)?;
    let map = load_map(&store_path(base_dir));
    map.get(&key).filter(|p| valid_password(p)).cloned()
}

pub fn save_password(base_dir: &Path, host_key: &str, password: &str) -> std::io::Result<()> {
    let Some(key) = normalize_key(host_key) else {
        return Ok(());
    };
    let trimmed = password.trim();
    if !valid_password(trimmed) {
        return Ok(());
    }
    let path = store_path(base_dir);
    let mut map = load_map(&path);
    map.insert(key, trimmed.to_string());
    save_map(&path, &map)
}

pub fn remove_password(base_dir: &Path, host_key: &str) {
    let Some(key) = normalize_key(host_key) else {
        return;
    };
    let path = store_path(base_dir);
    let mut map = load_map(&path);
    if map.remove(&key).is_some() {
        let _ = save_map(&path, &map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_remove() {
        let dir = std::env::temp_dir().join(format!("piulink-linux-pwd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(load_password(&dir, "host-1").is_none());
        save_password(&dir, "Host-1", "Secret123!").unwrap();
        assert_eq!(load_password(&dir, "host-1").as_deref(), Some("Secret123!"));
        remove_password(&dir, "host-1");
        assert!(load_password(&dir, "host-1").is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
