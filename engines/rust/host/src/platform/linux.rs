use std::{
    env,
    io::Write,
    process::{Child, ChildStdin, Command, Stdio},
};

use anyhow::{Context, Result};

use super::{DisplayInfo, HostPlatformBackend, InputSink, VideoCaptureRequest, VideoCodec};

#[derive(Default)]
pub struct LinuxHostBackend;

struct LinuxX11Input {
    display: String,
    worker: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl LinuxX11Input {
    fn new(display: String) -> Self {
        let mut this = Self {
            display,
            worker: None,
            stdin: None,
        };
        this.ensure_worker();
        this
    }

    fn ensure_worker(&mut self) {
        if self.stdin.is_some() {
            return;
        }
        if let Ok(mut child) = Command::new("xdotool")
            .env("DISPLAY", &self.display)
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            self.stdin = child.stdin.take();
            self.worker = Some(child);
        }
    }

    fn send_cmd(&mut self, line: &str, fallback_args: &[&str]) {
        self.ensure_worker();
        if let Some(stdin) = &mut self.stdin {
            if stdin
                .write_all(line.as_bytes())
                .and_then(|()| stdin.write_all(b"\n"))
                .and_then(|()| stdin.flush())
                .is_ok()
            {
                return;
            }
        }
        self.stdin = None;
        if let Some(mut old) = self.worker.take() {
            let _ = old.kill();
            let _ = old.wait();
        }
        let _ = Command::new("xdotool")
            .env("DISPLAY", &self.display)
            .args(fallback_args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

impl Drop for LinuxX11Input {
    fn drop(&mut self) {
        self.stdin = None;
        if let Some(mut child) = self.worker.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl InputSink for LinuxX11Input {
    fn mouse_move_rel(&mut self, dx: i16, dy: i16) {
        let xs = dx.to_string();
        let ys = dy.to_string();
        self.send_cmd(
            &format!("mousemove_relative -- {xs} {ys}"),
            &["mousemove_relative", "--", &xs, &ys],
        );
    }

    fn mouse_move_abs(&mut self, x: i16, y: i16, _ref_w: i16, _ref_h: i16) {
        let xs = x.max(0).to_string();
        let ys = y.max(0).to_string();
        self.send_cmd(&format!("mousemove {xs} {ys}"), &["mousemove", &xs, &ys]);
    }

    fn mouse_button(&mut self, down: bool, button: u8) {
        let xbtn = match button {
            1 => "1",
            2 => "2",
            3 => "3",
            4 => "8",
            5 => "9",
            _ => "1",
        };
        let action = if down { "mousedown" } else { "mouseup" };
        self.send_cmd(&format!("{action} {xbtn}"), &[action, xbtn]);
    }

    fn mouse_scroll(&mut self, clicks: i16) {
        let btn = if clicks >= 0 { "4" } else { "5" };
        self.send_cmd(&format!("click {btn}"), &["click", btn]);
    }

    fn key_event(&mut self, vk_code: u16, down: bool) {
        let action = if down { "keydown" } else { "keyup" };
        let Some(keysym) = super::linux_keysym::vk_to_x11_keysym(vk_code) else {
            return;
        };
        self.send_cmd(&format!("{action} {keysym}"), &[action, keysym]);
    }
}

impl HostPlatformBackend for LinuxHostBackend {
    fn os_name(&self) -> &'static str {
        "linux"
    }

    fn enumerate_displays(&self) -> Vec<DisplayInfo> {
        let display_env = env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
        if let Ok(out) = Command::new("xrandr")
            .env("DISPLAY", &display_env)
            .arg("--query")
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut list = Vec::new();
                for line in text.lines() {
                    if let Some((name, rest)) = line.split_once(" connected") {
                        let mut width = 1920u32;
                        let mut height = 1080u32;
                        for tok in rest.split_whitespace() {
                            if let Some((wh, _)) = tok.split_once('+') {
                                if let Some((w, h)) = wh.split_once('x') {
                                    if let (Ok(pw), Ok(ph)) = (w.parse(), h.parse()) {
                                        width = pw;
                                        height = ph;
                                        break;
                                    }
                                }
                            }
                        }
                        list.push(DisplayInfo {
                            id: name.trim().to_owned(),
                            name: name.trim().to_owned(),
                            width,
                            height,
                            refresh_hz: 60,
                        });
                    }
                }
                if !list.is_empty() {
                    return list;
                }
            }
        }
        vec![DisplayInfo {
            id: display_env,
            name: "Linux X11/Wayland Display".into(),
            width: 1920,
            height: 1080,
            refresh_hz: 60,
        }]
    }

    fn spawn_ffmpeg_annexb(&self, req: &VideoCaptureRequest) -> Result<Child> {
        let ffmpeg = env::var("PIULINK_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let display = env::var("DISPLAY").unwrap_or_else(|_| ":0.0".into());
        let preferred_enc = env::var("PIULINK_ENCODER").unwrap_or_default();
        let (encoder, muxer) = match req.codec {
            VideoCodec::Hevc => {
                let enc = if !preferred_enc.is_empty() {
                    preferred_enc.as_str()
                } else {
                    "libx265"
                };
                (enc.to_owned(), "hevc")
            }
            VideoCodec::H264 => {
                let enc = if !preferred_enc.is_empty() {
                    preferred_enc.as_str()
                } else {
                    "libx264"
                };
                (enc.to_owned(), "h264")
            }
        };

        let draw_mouse = match env::var("PIULINK_DRAW_MOUSE").as_deref() {
            Ok("1") => "1",
            _ => "0",
        };
        let mut cmd = Command::new(ffmpeg);
        cmd.args([
            "-loglevel",
            "error",
            "-fflags",
            "nobuffer",
            "-flags",
            "low_delay",
            "-f",
            "x11grab",
            "-draw_mouse",
            draw_mouse,
            "-framerate",
            &req.fps.max(1).to_string(),
            "-video_size",
            &format!("{}x{}", req.width, req.height),
            "-i",
            &display,
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            &encoder,
            "-b:v",
            &format!("{}k", req.bitrate_kbps.max(500)),
            "-maxrate",
            &format!("{}k", req.bitrate_kbps.max(500)),
            "-bufsize",
            &format!("{}k", (req.bitrate_kbps / 2).max(250)),
            "-g",
            &(req.fps.max(30) * 2).to_string(),
        ]);
        if encoder.ends_with("_nvenc") {
            cmd.args([
                "-preset",
                "p2",
                "-tune",
                "ull",
                "-bf",
                "0",
                "-delay",
                "0",
                "-zerolatency",
                "1",
                "-rc",
                "cbr",
                "-multipass",
                "qres",
                "-refs",
                "1",
            ]);
            if matches!(req.codec, VideoCodec::H264 | VideoCodec::Hevc) {
                cmd.args(["-aud", "1"]);
            }
        } else if encoder.ends_with("_vaapi") {
            cmd.args(["-bf", "0", "-rc_mode", "CBR"]);
            if matches!(req.codec, VideoCodec::H264 | VideoCodec::Hevc) {
                cmd.args(["-aud", "1"]);
            }
        } else if encoder.ends_with("_qsv") {
            cmd.args([
                "-preset",
                "medium",
                "-async_depth",
                "1",
                "-forced_idr",
                "1",
                "-low_delay_brc",
                "1",
                "-bf",
                "0",
            ]);
        } else if encoder == "libx264" {
            cmd.args([
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-x264-params",
                "aud=1:repeat-headers=1:scenecut=0",
            ]);
        } else if encoder == "libx265" {
            cmd.args([
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-x265-params",
                "info=0:aud=1:repeat-headers=1:scenecut=0:open-gop=0",
            ]);
        }
        cmd.args(["-f", muxer, "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        cmd.spawn().context("failed to spawn Linux FFmpeg capture/encoder")
    }

    fn open_input_sink(&self) -> Box<dyn InputSink> {
        let display = env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
        Box::new(LinuxX11Input::new(display))
    }

    fn is_screen_locked(&self) -> bool {
        super::linux_unlock::is_screen_locked()
    }

    fn trigger_auto_unlock(&self, credential: zeroize::Zeroizing<String>) -> &'static str {
        super::linux_unlock::trigger(credential)
    }

    fn wake_mac(&self, local_ip: std::net::IpAddr) -> Option<String> {
        if local_ip.is_loopback() || local_ip.is_unspecified() {
            return None;
        }
        let target = local_ip.to_string();
        let out = Command::new("ip")
            .args(["-o", "addr", "show"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let _idx = parts.next()?;
            let iface = parts.next()?;
            if iface == "lo" {
                continue;
            }
            if parts.any(|tok| {
                tok.split('/').next() == Some(target.as_str())
            }) {
                let path = format!("/sys/class/net/{iface}/address");
                if let Ok(raw) = std::fs::read_to_string(path) {
                    if let Some(mac) = super::parse_valid_unicast_mac(&raw) {
                        return Some(mac);
                    }
                }
            }
        }
        None
    }
}
