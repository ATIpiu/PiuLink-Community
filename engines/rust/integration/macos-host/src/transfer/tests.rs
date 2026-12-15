use super::{
    protocol::{Header, PayloadKind, HANDSHAKE, MAX_BYTES},
    receiver::safe_name,
    sender::connect_peer,
    *,
};
use crate::identity::Identity;
use piulink_file_transfer::MAX_DIRECTORY_BYTES;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    net::SocketAddr,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

fn profile(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    fs::create_dir(&path).unwrap();
    let config = path.join("identity.cnf");
    fs::write(&config, "[req]\ndistinguished_name=name\nx509_extensions=peer\n[name]\n[peer]\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n").unwrap();
    let result = Command::new("/usr/bin/openssl")
        .args([
            "req", "-x509", "-nodes", "-newkey", "rsa:2048", "-days", "1", "-subj",
        ])
        .arg(format!("/CN={name}"))
        .arg("-config")
        .arg(config)
        .arg("-out")
        .arg(path.join("host.pem"))
        .arg("-keyout")
        .arg(path.join("host-key.pem"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(result.success());
    path
}

#[test]
fn header_codec_and_file_sanitization_preserve_the_windows_wire_contract() {
    let header = Header::from_lengths(PayloadKind::File, 8, 32, 1, MAX_BYTES)
        .unwrap()
        .encode();
    let expected = b"PIULINK1\0\x08\0\x20\0\x01\0\0\0\0\x80\0\0\0";
    assert_eq!(&header, expected);
    assert_eq!(Header::read(&mut &header[..]).unwrap().size, MAX_BYTES);
    let mut invalid = header;
    invalid[14] = 0xFF;
    assert!(Header::read(&mut &invalid[..]).is_err());
    assert!(Header::from_lengths(PayloadKind::File, 8, 31, 1, 1).is_err());
    let folder = Header::from_lengths(PayloadKind::Directory, 8, 32, 1, MAX_DIRECTORY_BYTES)
        .unwrap()
        .encode();
    assert_eq!(&folder[..8], b"PIUDIR01");
    assert_eq!(
        Header::read(&mut folder.as_slice()).unwrap().kind,
        PayloadKind::Directory
    );
    assert!(
        Header::from_lengths(PayloadKind::Directory, 8, 32, 1, MAX_DIRECTORY_BYTES + 1)
            .is_err()
    );
    assert_eq!(safe_name("../../folder\\name"), "_.._folder_name");
    assert_eq!(safe_name(".  "), "shared-file");
    let unicode = safe_name(&"界".repeat(200));
    assert!(unicode.len() <= 220 && unicode.chars().all(|value| value == '界'));
}

#[test]
fn folder_transfer_uses_paired_tls_and_checks_authorization_before_atomic_commit() {
    use std::sync::atomic::AtomicUsize;
    let fixture = tempfile::tempdir().unwrap();
    let host = profile(fixture.path(), "folder-sender");
    let peer = profile(fixture.path(), "folder-receiver");
    let identity = TransferIdentity::load(&host).unwrap();
    let receiver = Identity::open(&peer).unwrap();
    receiver
        .authorize_named(
            &fs::read_to_string(host.join("host.pem")).unwrap(),
            "Folder fixture",
        )
        .unwrap();
    let receiver_cert = crate::identity::certificate(&receiver.public_pem).unwrap();
    let sender_cert = identity.certificate.clone();
    let inbox = fixture.path().join("inbox");
    let folder = fixture.path().join("Shared folder");
    fs::create_dir_all(folder.join("Empty directory")).unwrap();
    fs::write(folder.join("notes.txt"), b"subtree transport").unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let block_commit = Arc::new(AtomicBool::new(true));
    let checked = attempts.clone();
    let block = block_commit.clone();
    let device = "paired-folder-device";
    let secret = "A".repeat(44);
    let accepted_secret = secret.clone();
    let listener = Receiver::start(
        "127.0.0.1:0".parse().unwrap(),
        inbox.clone(),
        move || receiver.tls(),
        move |cert, id, token| {
            let check = checked.fetch_add(1, Ordering::AcqRel);
            cert == sender_cert.as_ref()
                && id == device
                && token == accepted_secret
                && (check < 2 || !block.load(Ordering::Acquire))
        },
    )
    .unwrap();
    let endpoints = [SendEndpoint::lan(listener.local_addr())];
    let send = || {
        send_directory(
            &folder,
            SendTarget {
                endpoints: &endpoints,
                fingerprint: Sha256::digest(receiver_cert.as_ref()).into(),
                device_id: device,
                token: &secret,
            },
            &identity,
            |cert| cert == receiver_cert.as_ref(),
            &AtomicBool::new(false),
            |_, _| {},
        )
    };
    assert!(
        send().is_err(),
        "the receiver acknowledged a revoked folder"
    );
    assert!(attempts.load(Ordering::Acquire) >= 3);
    assert!(!inbox.join("Shared folder").exists());
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 0);

    block_commit.store(false, Ordering::Release);
    send().unwrap();
    send().unwrap();
    for name in ["Shared folder", "Shared folder (2)"] {
        assert_eq!(
            fs::read(inbox.join(name).join("notes.txt")).unwrap(),
            b"subtree transport"
        );
        assert!(inbox.join(name).join("Empty directory").is_dir());
    }
}

#[test]
fn pinned_mutual_tls_commits_without_overwriting_and_rejects_unpaired_or_partial_files() {
    pinned_transfer("127.0.0.1:0", "127.0.0.1");
}

#[test]
fn dual_stack_receiver_negotiates_pinned_mutual_tls_on_ipv6() {
    pinned_transfer("[::]:0", "::1");
}

fn pinned_transfer(bind: &str, client_target: &str) {
    let fixtures = tempfile::tempdir().unwrap();
    let root = fixtures.path();
    let receiver_profile = profile(root, "receiver");
    let sender_profile = profile(root, "sender");
    let identity = TransferIdentity::load(&sender_profile).unwrap();
    let receiver = Arc::new(Identity::open(&receiver_profile).unwrap());
    let sender_pem = fs::read_to_string(sender_profile.join("host.pem")).unwrap();
    receiver
        .authorize_named(&sender_pem, "Transfer fixture")
        .unwrap();
    let inbox = root.join("inbox");
    fs::create_dir(&inbox).unwrap();
    let file = root.join("notes.txt");
    let unrelated = root.join("keep.txt");
    fs::write(&unrelated, b"keep").unwrap();
    symlink(&unrelated, inbox.join("notes.txt")).unwrap();
    let peer = crate::identity::certificate(&receiver.public_pem).unwrap();
    let fingerprint = Sha256::digest(peer.as_ref()).into();
    let sender = identity.certificate.clone();
    let device_id = "device-fixture";
    let token = "T".repeat(44);
    let peer_token = token.clone();
    let valid = Arc::new(AtomicBool::new(true));
    let receiver_valid = valid.clone();
    let listener = Receiver::start(
        bind.parse().unwrap(),
        inbox.clone(),
        move || receiver.tls(),
        move |cert, id, secret| {
            receiver_valid.load(Ordering::Acquire)
                && cert == sender.as_ref()
                && id == device_id
                && secret == peer_token
        },
    )
    .unwrap();
    let address = SocketAddr::new(client_target.parse().unwrap(), listener.local_addr().port());
    let endpoints = [SendEndpoint::lan(address)];
    let stopped = AtomicBool::new(false);
    let send = |fingerprint, token: &str, canceled: &AtomicBool| {
        send_file(
            &file,
            SendTarget {
                endpoints: &endpoints,
                fingerprint,
                device_id,
                token,
            },
            &identity,
            |cert| cert == peer.as_ref(),
            canceled,
            |_, _| {},
        )
    };
    fs::write(&file, b"first").unwrap();
    assert!(send([0; 32], &token, &stopped).is_err());
    assert!(send(fingerprint, &"X".repeat(44), &stopped).is_err());
    let unpaired = TransferIdentity::load(&receiver_profile).unwrap();
    assert!(send_file(
        &file,
        SendTarget {
            endpoints: &endpoints,
            fingerprint,
            device_id,
            token: &token
        },
        &unpaired,
        |cert| cert == peer.as_ref(),
        &stopped,
        |_, _| {},
    )
    .is_err());
    send(fingerprint, &token, &stopped).unwrap();
    send(fingerprint, &token, &stopped).unwrap();
    assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
    assert_eq!(fs::read(inbox.join("notes (2).txt")).unwrap(), b"first");
    assert!(!inbox.join("notes (3).txt").exists());
    fs::write(&file, b"second").unwrap();
    send(fingerprint, &token, &stopped).unwrap();
    assert_eq!(fs::read(inbox.join("notes (3).txt")).unwrap(), b"second");
    let canceled = AtomicBool::new(true);
    assert!(send(fingerprint, &token, &canceled).is_err());

    let mut wire = connect_peer(
        &endpoints[0],
        identity.client_config(fingerprint).unwrap(),
        &stopped,
        Instant::now() + HANDSHAKE,
    )
    .unwrap();
    let partial = b"cut.txt";
    wire.write_all(
        &Header::from_lengths(
            PayloadKind::File,
            device_id.len(),
            token.len(),
            partial.len(),
            10,
        )
        .unwrap()
        .encode(),
    )
    .unwrap();
    wire.write_all(device_id.as_bytes()).unwrap();
    wire.write_all(token.as_bytes()).unwrap();
    wire.write_all(partial).unwrap();
    wire.write_all(b"one").unwrap();
    wire.conn.send_close_notify();
    wire.flush().unwrap();
    let mut ack = [1];
    wire.read_exact(&mut ack).unwrap();
    assert_eq!(ack, [0]);

    let mut wire = connect_peer(
        &endpoints[0],
        identity.client_config(fingerprint).unwrap(),
        &stopped,
        Instant::now() + HANDSHAKE,
    )
    .unwrap();
    let revoked = b"revoked.txt";
    wire.write_all(
        &Header::from_lengths(
            PayloadKind::File,
            device_id.len(),
            token.len(),
            revoked.len(),
            5,
        )
        .unwrap()
        .encode(),
    )
    .unwrap();
    wire.write_all(device_id.as_bytes()).unwrap();
    wire.write_all(token.as_bytes()).unwrap();
    wire.write_all(revoked).unwrap();
    wire.flush().unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    while !fs::read_dir(&inbox).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".piulink-")
    }) {
        assert!(Instant::now() < until, "file transfer was not admitted");
        thread::sleep(Duration::from_millis(5));
    }
    valid.store(false, Ordering::Release);
    wire.write_all(b"first").unwrap();
    wire.flush().unwrap();
    wire.read_exact(&mut ack).unwrap();
    assert_eq!(ack, [0]);
    assert!(send(fingerprint, &token, &stopped).is_err());
    drop(listener);
    assert!(!inbox.join("cut.txt").exists());
    assert!(!inbox.join("revoked.txt").exists());
    assert!(fs::read_dir(&inbox).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".piulink-")));
}
