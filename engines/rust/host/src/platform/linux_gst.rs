//! Linux video subprocess with a private, full-duplex encoder control socket.
//! Keep live reconfiguration off the Annex B stdout pipe and never restart a
//! working encoder to satisfy an IDR or bitrate request.
use anyhow::{ensure, Context, Result};
use std::{
    ffi::{c_char, c_void, CString},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    time::Duration,
};

pub const MODE: &str = "--internal-gst-video";
const IDR: u32 = 0;
const QUERY: u32 = 1;

pub struct Encoder {
    socket: UnixStream,
    policy: piulink_stream_rate::Controller,
    ceiling: u32,
    rate: u32,
}

#[test]
fn live_rate_changes_require_readback_and_restore_ceiling_after_quiet_frames() {
    let (socket, mut peer) = UnixStream::pair().unwrap();
    let mut encoder = Encoder {
        socket,
        policy: piulink_stream_rate::Controller::new(4_000, 30),
        ceiling: 4_000,
        rate: 4_000,
    };
    let worker = std::thread::spawn(move || {
        let mut commands = Vec::new();
        while let Ok(command) = receive(&mut peer) {
            commands.push(command);
            let reply = match command {
                7_000 => 4_000, // driver rejected this request
                IDR => 1,
                rate => rate,
            };
            peer.write_all(&reply.to_le_bytes()).unwrap();
        }
        commands
    });
    assert_eq!(encoder.change(1, 150_001).unwrap(), 0);
    assert_eq!(encoder.change(1, 7_000).unwrap(), 0);
    assert_eq!(encoder.rate(), 4_000);
    assert_eq!(encoder.change(1, 8_000).unwrap(), 8_000);
    assert_eq!(encoder.change(3, 1).unwrap(), 2);
    encoder.frame(150, false, true).unwrap();
    for _ in 0..240 {
        encoder.frame(150, false, false).unwrap();
    }
    assert!(encoder.rate() < 8_000);
    assert_eq!(encoder.change(3, 0).unwrap(), 1);
    assert_eq!(encoder.rate(), 8_000);
    drop(encoder);
    let commands = worker.join().unwrap();
    assert_eq!(commands[..3], [7_000, 8_000, IDR]);
    assert_eq!(commands.last(), Some(&8_000));
}

fn receive(socket: &mut UnixStream) -> std::io::Result<u32> {
    let mut bytes = [0; 4];
    socket.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

impl Encoder {
    fn command(&mut self, value: u32) -> std::io::Result<u32> {
        self.socket.write_all(&value.to_le_bytes())?;
        receive(&mut self.socket)
    }

    pub fn change(&mut self, operation: u32, value: u32) -> std::io::Result<u32> {
        match (operation, value) {
            (1, 500..=150_000) => {
                let applied = self.command(value)?;
                if applied != value {
                    return Ok(0);
                }
                self.ceiling = applied;
                self.rate = applied;
                self.policy.set_ceiling(applied);
                Ok(applied)
            }
            (3, 0 | 1) => {
                if value == 0 && self.rate != self.ceiling {
                    let applied = self.command(self.ceiling)?;
                    if applied != self.ceiling {
                        return Ok(0);
                    }
                    self.rate = applied;
                    self.policy.applied(applied);
                }
                self.policy.enable(value == 1);
                Ok(1 + value)
            }
            _ => Ok(0),
        }
    }

    pub fn frame(&mut self, size: usize, idr: bool, force: bool) -> std::io::Result<()> {
        if force && !idr && self.command(IDR)? == 0 {
            eprintln!("GStreamer encoder did not accept the force-key-unit event");
        }
        if let Some(rate) = self.policy.observe(size as u64, 0, idr) {
            let rate = rate.max(500).min(self.ceiling);
            if self.command(rate)? == rate {
                self.rate = rate;
                self.policy.applied(rate);
            }
        }
        Ok(())
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }
}

pub fn spawn(
    args: &[String],
    fps: u32,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<(Child, Encoder)> {
    let exe = std::env::current_exe()?;
    ensure!(
        exe.file_name().is_some_and(|n| n == "piulink-stream-host"),
        "not a standalone host"
    );
    let (mut socket, peer) = UnixStream::pair()?;
    socket.set_read_timeout(Some(Duration::from_millis(1400)))?;
    socket.set_write_timeout(Some(Duration::from_millis(40)))?;
    let mut child = Command::new(exe)
        .arg(MODE)
        .args(args)
        .envs(env)
        .process_group(0)
        .stdin(Stdio::from(OwnedFd::from(peer)))
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let init = (|| -> Result<Encoder> {
        let rate = receive(&mut socket)?;
        ensure!((500..=500_000).contains(&rate), "invalid live encoder rate");
        socket.set_read_timeout(Some(Duration::from_millis(45)))?;
        Ok(Encoder {
            socket,
            policy: piulink_stream_rate::Controller::new(rate, fps),
            ceiling: rate,
            rate,
        })
    })();
    match init {
        Ok(control) => Ok((child, control)),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}

struct CropUpdate {
    element: *mut c_void,
    set: unsafe extern "C" fn(*mut c_void, *const c_char, ...),
    margins: [i32; 4],
    region: [u32; 6],
}

// GST_PAD_PROBE_TYPE_IDLE blocks the crop sink until all four properties have
// changed. A frame must never see half of the old monitor and half of the new.
unsafe extern "C" fn update_crop(_: *mut c_void, _: *mut c_void, data: *mut c_void) -> i32 {
    let update = unsafe { &*data.cast::<CropUpdate>() };
    let [left, top, right, bottom] = update.margins;
    unsafe {
        (update.set)(update.element, c"left".as_ptr(), left, c"top".as_ptr(), top,
            c"right".as_ptr(), right, c"bottom".as_ptr(), bottom, null::<c_char>());
    }
    if let Some(path) = std::env::var_os("PIULINK_X11_REGION") {
        let ack = std::path::PathBuf::from(path).with_extension("ack");
        if let Ok(bytes) = serde_json::to_vec(&update.region) {
            let tmp = ack.with_extension(format!("{}.tmp", std::process::id()));
            use std::os::unix::fs::OpenOptionsExt;
            if let Ok(mut file) = std::fs::OpenOptions::new().write(true).create_new(true)
                .mode(0o600).open(&tmp)
            {
                if file.write_all(&bytes).and_then(|_| std::fs::rename(&tmp, ack)).is_err() {
                    let _ = std::fs::remove_file(tmp);
                }
            }
        }
    }
    2 // GST_PAD_PROBE_REMOVE
}

unsafe extern "C" fn destroy_crop(data: *mut c_void) {
    drop(unsafe { Box::from_raw(data.cast::<CropUpdate>()) });
}

// Resolve the installed GStreamer runtime only in the short-lived helper.
// No development headers or process-wide library handles are required.
pub fn run(args: &[String]) -> Result<()> {
    use std::os::fd::BorrowedFd;
    let fd = unsafe { BorrowedFd::borrow_raw(0) }.try_clone_to_owned()?;
    let mut socket = UnixStream::from(fd);
    socket
        .peer_addr()
        .context("missing private GStreamer control socket")?;
    let mut pipeline = args
        .strip_prefix(&["-q".to_owned()])
        .unwrap_or(args)
        .to_vec();
    let pos = pipeline
        .iter()
        .position(|s| {
            matches!(
                s.as_str(),
                "x264enc" | "x265enc" | "vah264enc" | "vah265enc" | "nvh264enc" | "nvh265enc"
            )
        })
        .context("missing controllable video encoder")?;
    pipeline.insert(pos + 1, "name=piulink_live_encoder".into());
    let pipeline = CString::new(pipeline.join(" "))?;
    type P = *mut c_void;
    unsafe {
        let lib = libc::dlopen(
            c"libgstvideo-1.0.so.0".as_ptr(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        ensure!(!lib.is_null(), "GStreamer Video runtime unavailable");
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let address = libc::dlsym(lib, concat!($name, "\0").as_ptr().cast());
                ensure!(
                    !address.is_null(),
                    concat!("missing GStreamer symbol ", $name)
                );
                std::mem::transmute::<P, $ty>(address)
            }};
        }
        let init = symbol!("gst_init_check", unsafe extern "C" fn(P, P, P) -> i32);
        let parse = symbol!(
            "gst_parse_launch",
            unsafe extern "C" fn(*const c_char, *mut P) -> P
        );
        let find = symbol!(
            "gst_bin_get_by_name",
            unsafe extern "C" fn(P, *const c_char) -> P
        );
        let state = symbol!("gst_element_set_state", unsafe extern "C" fn(P, i32) -> i32);
        let get_state = symbol!(
            "gst_element_get_state",
            unsafe extern "C" fn(P, *mut i32, *mut i32, u64) -> i32
        );
        let get_bus = symbol!("gst_element_get_bus", unsafe extern "C" fn(P) -> P);
        let pop = symbol!(
            "gst_bus_timed_pop_filtered",
            unsafe extern "C" fn(P, u64, u32) -> P
        );
        let get = symbol!("g_object_get", unsafe extern "C" fn(P, *const c_char, ...));
        let set = symbol!("g_object_set", unsafe extern "C" fn(P, *const c_char, ...));
        let static_pad = symbol!("gst_element_get_static_pad", unsafe extern "C" fn(P, *const c_char) -> P);
        let probe = symbol!("gst_pad_add_probe", unsafe extern "C" fn(
            P, u32, unsafe extern "C" fn(P, P, P) -> i32, P, unsafe extern "C" fn(P)
        ) -> libc::c_ulong);
        let event = symbol!(
            "gst_video_event_new_downstream_force_key_unit",
            unsafe extern "C" fn(u64, u64, u64, i32, u32) -> P
        );
        let send = symbol!("gst_element_send_event", unsafe extern "C" fn(P, P) -> i32);
        ensure!(
            init(null_mut(), null_mut(), null_mut()) != 0,
            "GStreamer initialization failed"
        );
        let mut error = null_mut();
        let pipe = parse(pipeline.as_ptr(), &mut error);
        ensure!(
            !pipe.is_null() && error.is_null(),
            "GStreamer pipeline unavailable"
        );
        let enc = find(pipe, c"piulink_live_encoder".as_ptr());
        let crop = find(pipe, c"piulink_screen".as_ptr());
        let pad = if crop.is_null() { null_mut() } else { static_pad(crop, c"sink".as_ptr()) };
        // Hold only the lease prepared for this encoder. The supervisor
        // observes its own open descriptor, so a new inode cannot rebind it.
        let _capture_lock = if !pad.is_null() {
            std::env::var_os("PIULINK_X11_REGION")
                .and_then(|p| std::fs::File::open(std::path::PathBuf::from(p).with_extension("lock")).ok())
                .filter(|file| file.try_lock().is_ok())
        } else {
            None
        };
        let bus = get_bus(pipe);
        ensure!(
            !enc.is_null() && !bus.is_null(),
            "GStreamer pipeline lacks encoder or bus"
        );
        ensure!(state(pipe, 4) != 0, "GStreamer failed to start");
        // Some drivers accept a pipeline but asynchronously fail caps negotiation.
        // Confirm PLAYING before the parent commits to this helper.
        let mut current = 0;
        let result = get_state(pipe, &mut current, null_mut(), 950_000_000);
        ensure!(
            result != 0 && current == 4,
            "GStreamer did not enter PLAYING"
        );
        let rate = || {
            let mut kbps = 0u32;
            get(
                enc,
                c"bitrate".as_ptr(),
                &mut kbps as *mut u32,
                null::<c_char>(),
            );
            kbps
        };
        socket.write_all(&rate().to_le_bytes())?;
        let mut serial = 0u32;
        let mut applied = None;
        let mut check_at = std::time::Instant::now();
        loop {
            if !pad.is_null() && std::time::Instant::now() >= check_at {
                check_at = std::time::Instant::now() + Duration::from_millis(80);
                if let Some(region @ [x, y, w, h, width, height]) =
                    super::linux::x11_region().filter(|r| Some(*r) != applied)
                {
                    let change = Box::new(CropUpdate {
                        element: crop, set, region,
                        margins: [x, y, width - w - x, height - h - y].map(|v| v as i32),
                    });
                    probe(pad, 1, update_crop, Box::into_raw(change).cast(), destroy_crop);
                    applied = Some(region);
                    eprintln!("PiuLink X11 capture region {w}x{h}+{x}+{y}");
                }
            }
            // GST_MESSAGE_EOS | GST_MESSAGE_ERROR. Do not leave a failed
            // encoder holding the media stdout pipe open indefinitely.
            ensure!(pop(bus, 0, 3).is_null(), "GStreamer EOS or pipeline error");
            let mut fd = libc::pollfd {
                fd: socket.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if libc::poll(&mut fd, 1, 100) <= 0 {
                continue;
            }
            let Ok(command) = receive(&mut socket) else {
                break;
            };
            let reply = match command {
                IDR => {
                    serial = serial.wrapping_add(1);
                    let e = event(u64::MAX, u64::MAX, u64::MAX, 1, serial);
                    u32::from(!e.is_null() && send(enc, e) != 0)
                }
                QUERY => rate(),
                500..=500_000 => {
                    set(enc, c"bitrate".as_ptr(), command, null::<c_char>());
                    rate()
                }
                _ => 0,
            };
            socket.write_all(&reply.to_le_bytes())?;
        }
        state(pipe, 1);
    }
    Ok(())
}
