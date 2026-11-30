mod display_persistence;

use std::{fs, os::windows::fs::OpenOptionsExt, path::Path};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

fn main() {
    let args: Vec<_> = std::env::args()
        .skip(1)
        .map(|arg| arg.parse::<bool>().unwrap())
        .collect();
    let [present, locked, authenticated, csrf] = args.as_slice() else {
        panic!("expected four fixture flags");
    };
    let route = Path::new("candidate-profile");
    fs::create_dir(route).unwrap();
    let path = route.join("display_device.state");
    let fixture = b"synthetic legacy persistence";
    if *present {
        fs::write(&path, fixture).unwrap();
    }
    let lock = locked.then(|| {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap()
    });
    let (code, ok) = if !authenticated {
        (401, false)
    } else if !csrf {
        (400, false)
    } else {
        (200, display_persistence::reset(route).is_ok())
    };
    let remaining = path.exists();
    let archives: Vec<_> = fs::read_dir(route)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|entry| entry != &path)
        .collect();
    assert_eq!(archives.len(), usize::from(*present && ok));
    for archived in archives {
        assert_eq!(fs::read(archived).unwrap(), fixture);
    }
    println!("{code} {} {}", u8::from(ok), u8::from(remaining));
    drop(lock);
    fs::remove_dir_all(route).unwrap();
}
