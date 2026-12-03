use piulink_tunnel::updates::{self, Release};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

struct HashedFile {
    file: File,
    hash: Sha256,
    length: u64,
}

impl Read for HashedFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        self.hash.update(&buffer[..count]);
        self.length += count as u64;
        Ok(count)
    }
}

fn run(installer: &Path, map_dir: &Path, version: &str, tag: &str) -> io::Result<()> {
    let name = installer
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid installer file name")
        })?;
    let mut source = HashedFile {
        file: File::open(installer)?,
        hash: Sha256::new(),
        length: 0,
    };
    let blocks = updates::map_reader(&mut source)?;
    let release = Release {
        version: version.into(),
        tag: tag.into(),
        name: name.into(),
        bytes: source.length,
        sha256: format!("{:x}", source.hash.finalize()),
        map_sha256: updates::write_compressed_map(&blocks, map_dir)?,
        cdn_url: String::new(),
    };
    serde_json::to_writer(io::stdout().lock(), &release)?;
    println!();
    Ok(())
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [installer, map_dir, version, tag] = args.as_slice() else {
        eprintln!("usage: piulink-update-map INSTALLER MAP_DIR VERSION RELEASE_TAG");
        std::process::exit(2);
    };
    if let Err(error) = run(Path::new(installer), Path::new(map_dir), version, tag) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
