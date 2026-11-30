#[path = "app_catalog/artwork.rs"]
#[allow(dead_code)]
mod artwork;

use std::path::Path;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [catalog, index] = &args[..] else {
        std::process::exit(1);
    };
    let path = Path::new(catalog);
    let data = std::fs::read(path).unwrap();
    let work = path.parent().unwrap();
    let (status, bytes) =
        match artwork::cover(&data, index, &work.join("profile"), &work.join("engine")) {
            Ok(Some(bytes)) => (200, bytes),
            Ok(None) => (404, Default::default()),
            Err(_) => (400, Default::default()),
        };
    let checksum = bytes.iter().fold(0xcbf29ce484222325u64, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    });
    println!("{status} {} {checksum}", bytes.len());
}
