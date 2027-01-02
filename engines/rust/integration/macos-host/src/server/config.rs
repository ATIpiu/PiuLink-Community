use super::*;

#[derive(Debug)]
pub(crate) enum RequiredListener {
    GameStreamHttp,
    GameStreamTls,
    Companion,
}

impl RequiredListener {
    // Keep these startup statuses in sync with MacHostRuntime.DescribeExit.
    pub(crate) fn occupied_status(&self) -> u8 {
        match self {
            Self::GameStreamHttp => 80,
            Self::GameStreamTls => 81,
            Self::Companion => 82,
        }
    }

    pub(super) fn listen(self, bind: HostAddress, port: u16) -> Result<TcpListener> {
        let address = bind.with_port(port);
        network::listen(address, 128)
            .with_context(|| format!("binding {address}"))
            .context(self)
    }
}

impl std::fmt::Display for RequiredListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::GameStreamHttp => "GameStream HTTP",
            Self::GameStreamTls => "GameStream TLS",
            Self::Companion => "Host Companion TLS",
        })
    }
}

impl std::error::Error for RequiredListener {}

pub(super) struct Options {
    pub(super) profile: PathBuf,
    pub(super) capture: PathBuf,
    pub(super) bind: HostAddress,
    pub(super) port: u16,
    pub(super) companion_port: u16,
    pub(super) file_port: Option<u16>,
    pub(super) name: String,
    pub(super) display: Option<u32>,
    pub(super) clipboard: bool,
    pub(super) session_guardian_default: bool,
    pub(super) file_inbox: Option<PathBuf>,
    pub(super) microphone_device: Option<String>,
    pub(super) microphone_default_input: bool,
    pub(super) virtual_displays: bool,
    pub(super) super_screen_isolate: Option<bool>,
    pub(super) headless_capture: bool,
}

impl Options {
    pub(super) fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut args = args.into_iter();
        let mut profile = None;
        let mut capture = None;
        let mut bind = None;
        let mut explicit_port = None;
        let mut managed_ports = false;
        let mut name = String::from("PiuLink Mac");
        let mut display = None;
        let mut clipboard: Option<bool> = None;
        let mut session_guardian_default = false;
        let mut file_inbox = None;
        let mut microphone_device = None;
        let mut microphone_default_input = false;
        let mut virtual_displays = true;
        let mut super_screen_isolate = None;
        let mut headless_capture = false;
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--headless-capture" => {
                    headless_capture = true;
                    continue;
                }
                "--managed-ports" => {
                    managed_ports = true;
                    continue;
                }
                _ => {}
            }
            let value = args
                .next()
                .with_context(|| format!("missing value for {flag}"))?;
            match flag.as_str() {
                "--profile" => profile = Some(PathBuf::from(value)),
                "--capture" => capture = Some(PathBuf::from(value)),
                "--bind" => bind = Some(value.parse().context("Invalid Host bind address")?),
                "--port" => explicit_port = Some(value.parse()?),
                "--name" => name = value,
                "--microphone-device" => microphone_device = Some(value),
                "--microphone-default-input" => microphone_default_input = value.parse()?,
                "--virtual-displays" => {
                    virtual_displays = value
                        .parse()
                        .context("Virtual displays must be true or false")?
                }
                "--super-screen-isolate" => {
                    super_screen_isolate = Some(
                        value
                            .parse()
                            .context("Super screen isolate must be true or false")?,
                    );
                }
                "--file-inbox" => {
                    let inbox = PathBuf::from(value);
                    ensure!(inbox.is_absolute(), "File inbox must be an absolute path");
                    file_inbox = Some(inbox);
                }
                "--clipboard" => {
                    clipboard = Some(value.parse().context("Clipboard must be true or false")?)
                }
                "--session-guardian-default" => {
                    session_guardian_default =
                        value.parse().context("Session guardian must be true or false")?
                }
                "--display-id" => {
                    let id = value.parse::<u32>().context("Invalid display ID")?;
                    ensure!(id != 0, "Invalid display ID");
                    display = Some(id);
                }
                _ => bail!("unknown option {flag}\n{HELP}"),
            }
        }
        let profile = profile.context(HELP)?;
        let clipboard = clipboard.unwrap_or(!headless_capture);
        // Explicit standalone ports retain the offsets used by development and loopback clients.
        managed_ports |= explicit_port.is_none();
        let port = explicit_port.unwrap_or_else(|| configured_port(&profile));
        let (companion_port, file_port) = if managed_ports {
            ensure!(
                valid_managed_port(port),
                "invalid or overlapping managed base port"
            );
            (COMPANION_PORT, file_inbox.as_ref().map(|_| transfer::PORT))
        } else {
            let offset = if file_inbox.is_some() {
                TRANSFER_OFFSET
            } else {
                COMPANION_OFFSET
            };
            ensure!((6..=u16::MAX - offset).contains(&port), "invalid base port");
            (
                port + COMPANION_OFFSET,
                file_inbox.as_ref().map(|_| port + TRANSFER_OFFSET),
            )
        };
        ensure!(
            !name.is_empty() && name.len() <= 63 && !name.chars().any(char::is_control),
            "invalid host name"
        );
        let capture = capture
            .context(HELP)?
            .canonicalize()
            .context("capture helper not found")?;
        ensure!(capture.is_file(), "capture helper is not a regular file");
        ensure!(
            !microphone_default_input
                || microphone_device
                    .as_deref()
                    .is_some_and(microphone::valid_uid),
            "Default input routing requires a valid selected virtual microphone"
        );
        if headless_capture {
            ensure!(
                bind.is_some_and(|address: HostAddress| {
                    address == network::loopback_v4()
                        || address.with_port(0)
                            == SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0))
                }) && !managed_ports
                    && ![DEFAULT_GAMESTREAM_PORT, LEGACY_GAMESTREAM_PORT].contains(&port),
                "Headless capture requires --bind 127.0.0.1 or ::1 and a nondefault Host port"
            );
            ensure!(
                display.is_none_or(|id| id == crate::session::HEADLESS_DISPLAY)
                    && !clipboard
                    && file_inbox.is_none()
                    && microphone_device.is_none(),
                "Headless capture requires the fixture display and disabled desktop integrations"
            );
            ensure_private_fixture_profile(&profile)?;
        }
        Ok(Self {
            profile,
            capture,
            bind: bind.unwrap_or_else(network::loopback_v4),
            port,
            companion_port,
            file_port,
            name,
            display,
            clipboard,
            session_guardian_default,
            file_inbox,
            microphone_device,
            microphone_default_input,
            virtual_displays,
            super_screen_isolate,
            headless_capture,
        })
    }
}

pub(super) fn valid_managed_port(port: u16) -> bool {
    (1024..=u16::MAX - RTSP_OFFSET).contains(&port)
        && [port, port - 5, port + RTSP_OFFSET]
            .into_iter()
            .all(|listener| !(COMPANION_PORT..=PRIVATE_COMPANION_PORT).contains(&listener))
}

pub(super) fn configured_port(profile: &Path) -> u16 {
    fs::read_to_string(profile.join("host.conf"))
        .ok()
        .and_then(|config| parse_configured_port(&config))
        .unwrap_or(DEFAULT_GAMESTREAM_PORT)
}

pub(super) fn parse_configured_port(config: &str) -> Option<u16> {
    config
        .trim_start_matches('\u{feff}')
        .lines()
        .rev()
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            key.trim()
                .eq_ignore_ascii_case("port")
                .then(|| value.trim())
                .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))?
                .parse()
                .ok()
                .filter(|port| valid_managed_port(*port))
        })
}

pub(super) fn ensure_private_fixture_profile(profile: &Path) -> Result<()> {
    let parent = profile
        .parent()
        .context("Missing temporary fixture directory")?
        .canonicalize()?;
    let temp = env::temp_dir().canonicalize()?;
    let metadata = fs::symlink_metadata(&parent)?;
    ensure!(
        profile.is_absolute()
            && profile.file_name().is_some()
            && parent != temp
            && parent.starts_with(&temp)
            && metadata.is_dir()
            && metadata.permissions().mode() & 0o077 == 0
            && metadata.uid() == unsafe { libc::geteuid() },
        "Headless capture requires a profile in a private temporary directory"
    );
    ensure!(
        matches!(fs::symlink_metadata(profile), Err(error) if error.kind() == io::ErrorKind::NotFound),
        "Headless capture requires a fresh fixture profile"
    );
    Ok(())
}

pub(super) static SIGNAL_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_termination_signal(_sig: libc::c_int) {
    SIGNAL_STOP.store(true, Ordering::Release);
}

pub(super) fn install_termination_signals() {
    SIGNAL_STOP.store(false, Ordering::Release);
    unsafe {
        libc::signal(
            libc::SIGTERM,
            handle_termination_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            handle_termination_signal as *const () as libc::sighandler_t,
        );
    }
}

pub(super) fn probe_codecs(capture: &Path) -> CodecSupport {
    let Ok(mut child) = Command::new(capture)
        .arg("--encoder-capabilities")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return CodecSupport::AVC_ONLY;
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return child
                    .wait_with_output()
                    .map_or(CodecSupport::AVC_ONLY, |output| {
                        codec_support(&output.stdout)
                    });
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    CodecSupport::AVC_ONLY
}

pub(super) fn codec_support(output: &[u8]) -> CodecSupport {
    let supports = |name: &[u8]| {
        output
            .split(u8::is_ascii_whitespace)
            .any(|value| value == name)
    };
    if !supports(b"h264") {
        return CodecSupport::AVC_ONLY;
    }
    let hevc = supports(b"hevc");
    CodecSupport {
        hevc: if !hevc {
            1
        } else if supports(b"hevc-main10") {
            3
        } else {
            2
        },
        // macOS has no AV1 hardware encoder; advertising SVT-AV1 software encoding causes
        // auto-negotiation to pick 84%-CPU SW AV1 over 2.6%-CPU VideoToolbox HW HEVC.
        av1: if supports(b"av1")
            && std::env::var("PIULINK_MACOS_ENABLE_SW_AV1").as_deref() == Ok("1")
        {
            2
        } else {
            1
        },
        yuv444: [false, hevc && supports(b"hevc-444"), false],
        yuv444_10: [false, hevc && supports(b"hevc-444-main10"), false],
        ..CodecSupport::AVC_ONLY
    }
}

pub(super) fn non_empty_file(path: &Path) -> Result<bool> {
    match fs::metadata(path) {
        Ok(meta) => Ok(meta.is_file() && meta.len() > 0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn prepare_profile(directory: &Path) -> Result<Identity> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let meta = fs::symlink_metadata(directory)?;
    ensure!(
        meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
        "Host profile must be a private directory (mode 0700)"
    );
    let init = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(directory.join("initialize.lock"))?;
    init.try_lock_exclusive()
        .context("Host profile initialization in progress")?;
    let cert = directory.join("host.pem");
    let key = directory.join("host-key.pem");
    let state_exists = directory.join("state.json").try_exists()?;
    let cert_ready = non_empty_file(&cert)?;
    let key_ready = non_empty_file(&key)?;
    if !cert_ready || !key_ready {
        if state_exists {
            bail!("Host certificate and private key must both exist");
        }
        for path in [&cert, &key] {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let staging = tempfile::tempdir_in(directory)?;
        let new_cert = staging.path().join("host.pem");
        let new_key = staging.path().join("host-key.pem");
        let config = staging.path().join("certificate.cnf");
        fs::write(
            &config,
            "[req]\ndistinguished_name = name\nx509_extensions = host\n[name]\n[host]\nbasicConstraints = critical,CA:FALSE\nkeyUsage = critical,digitalSignature,keyEncipherment\nextendedKeyUsage = serverAuth\n",
        )?;
        let status = Command::new("/usr/bin/openssl")
            .args([
                "req",
                "-new",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-sha256",
                "-nodes",
                "-days",
                "3650",
                "-subj",
                "/CN=PiuLink Host",
                "-config",
            ])
            .arg(config)
            .arg("-keyout")
            .arg(&new_key)
            .arg("-out")
            .arg(&new_cert)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        ensure!(status.success(), "could not create the Host TLS identity");
        fs::set_permissions(&new_key, fs::Permissions::from_mode(0o600))?;
        fs::rename(&new_key, &key)?;
        if let Err(error) = fs::rename(&new_cert, &cert) {
            let _ = fs::remove_file(&key);
            return Err(error.into());
        }
    }
    Identity::open(directory)
}
