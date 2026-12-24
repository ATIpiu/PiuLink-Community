use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use piulink_tunnel::updates::{self, Release};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    process,
};

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
    bytes: u64,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
            self.bytes = self
                .bytes
                .checked_add(n as u64)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "installer too large"))?;
        }
        Ok(n)
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("keygen") => {
            if args.len() != 3 {
                eprintln!("usage: piulink-update-map keygen KEY_OUT_PATH");
                process::exit(2);
            }
            run_keygen(&args[2])
        }
        Some("sign") => {
            if args.len() != 4 && args.len() != 5 {
                eprintln!("usage: piulink-update-map sign CATALOG_PATH KEY_PATH_OR_DASH [SIG_OUT_PATH]");
                process::exit(2);
            }
            let out = args
                .get(4)
                .cloned()
                .unwrap_or_else(|| format!("{}.sig", args[2]));
            run_sign(&args[2], &args[3], &out)
        }
        Some("verify") => {
            if args.len() != 3 && args.len() != 4 {
                eprintln!("usage: piulink-update-map verify CATALOG_PATH [SIG_PATH]");
                process::exit(2);
            }
            let sig = args
                .get(3)
                .cloned()
                .unwrap_or_else(|| format!("{}.sig", args[2]));
            run_verify(&args[2], &sig)
        }
        _ => {
            if args.len() != 5 {
                eprintln!(
                    "usage:\n  piulink-update-map INSTALLER MAP_DIR VERSION RELEASE_TAG\n  piulink-update-map keygen KEY_OUT_PATH\n  piulink-update-map sign CATALOG_PATH KEY_PATH_OR_DASH [SIG_OUT_PATH]\n  piulink-update-map verify CATALOG_PATH [SIG_PATH]"
                );
                process::exit(2);
            }
            run(&args[1], &args[2], &args[3], &args[4])
        }
    };
    if let Err(err) = result {
        eprintln!("{err}");
        process::exit(1);
    }
}

fn run_keygen(out_path: &str) -> Result<(), String> {
    let path = Path::new(out_path);
    if path.exists() {
        return Err(format!(
            "refusing to overwrite existing key file: {}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let (pkcs8, pub_key) = updates::generate_signing_keypair()?;
    let encoded = format!("{}\n", BASE64_STANDARD.encode(&pkcs8));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    file.write_all(encoded.as_bytes())
        .map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    println!("{}", hex_lower(&pub_key));
    Ok(())
}

fn run_sign(catalog_path: &str, key_source: &str, sig_out_path: &str) -> Result<(), String> {
    let catalog = fs::read(catalog_path).map_err(|e| format!("read catalog: {e}"))?;
    let key_bytes = if key_source == "-" {
        env::var("PIULINK_UPDATE_SIGNING_KEY")
            .map_err(|_| "PIULINK_UPDATE_SIGNING_KEY is not set".to_string())?
            .into_bytes()
    } else {
        fs::read(key_source).map_err(|e| format!("read signing key: {e}"))?
    };
    let sig_hex = updates::sign_catalog_bytes(&catalog, &key_bytes)?;
    let sig_path = Path::new(sig_out_path);
    let tmp = sig_path.with_extension("sig.tmp");
    fs::write(&tmp, format!("{sig_hex}\n")).map_err(|e| e.to_string())?;
    fs::rename(&tmp, sig_path).map_err(|e| e.to_string())?;
    Ok(())
}

fn run_verify(catalog_path: &str, sig_path: &str) -> Result<(), String> {
    let catalog = fs::read(catalog_path).map_err(|e| format!("read catalog: {e}"))?;
    let sig = fs::read(sig_path).map_err(|e| format!("read signature: {e}"))?;
    updates::verify_catalog_signature(&catalog, &sig)?;
    println!("OK");
    Ok(())
}

fn run(installer: &str, map_dir: &str, version: &str, tag: &str) -> Result<(), String> {
    if updates::parse_version(version).is_none() {
        return Err("invalid release version".into());
    }
    if !updates::safe_name(tag) {
        return Err("invalid release tag".into());
    }
    let path = Path::new(installer);
    let file = File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("installer must be a regular file".into());
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| updates::safe_name(n))
        .ok_or_else(|| "invalid installer filename".to_string())?
        .to_owned();
    let mut reader = HashingReader {
        inner: file,
        hasher: Sha256::new(),
        bytes: 0,
    };
    let blocks = updates::map_reader(&mut reader).map_err(|e| e.to_string())?;
    if reader.bytes == 0 || reader.bytes > (1 << 30) {
        return Err("installer size out of supported range".into());
    }
    if reader.bytes != meta.len() {
        return Err("installer size changed while hashing".into());
    }
    let sha256 = hex_lower(&reader.hasher.finalize());
    let map_sha256 =
        updates::write_compressed_map(&blocks, Path::new(map_dir)).map_err(|e| e.to_string())?;
    let release = Release {
        version: version.to_owned(),
        tag: tag.to_owned(),
        name,
        bytes: reader.bytes,
        sha256,
        map_sha256,
        cdn_url: String::new(),
        epoch: env::var("PIULINK_UPDATE_EPOCH")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0),
        min_compatible_protocol_version: env::var("PIULINK_MIN_COMPATIBLE_PROTOCOL_VERSION")
            .ok()
            .filter(|v| updates::parse_version(v.trim()).is_some())
            .map(|v| v.trim().to_owned())
            .unwrap_or_default(),
    };
    let mut out = serde_json::to_vec(&release).map_err(|e| e.to_string())?;
    out.push(b'\n');
    io::stdout().write_all(&out).map_err(|e| e.to_string())
}
