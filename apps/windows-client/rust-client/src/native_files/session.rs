use super::directory::{Kind, TemporaryArchive};
use super::protocol::{encode_payload_header, Authorization, BindRequest};
use super::receiver::{FileReceiver, ReceiverWorker};
use super::transport::{
    check_cancelled, configure_socket, listen_receiver, open_selected_file, send_file_detailed,
    SendItemError, TransferTiming, ACK_CANCELLED_MESSAGE, CANCELLED_MESSAGE,
};
use super::{
    AUTHORIZATION_TIMEOUT, DESKTOP_PORT, GAMESTREAM_PORT, HANDSHAKE_TIMEOUT, STANDARD_PORT,
    TRANSFER_IDLE, TRANSFER_LIMIT, TRANSFER_MODE,
};
use crate::native_session::PairedHost;
use rustls::StreamOwned;
use sha2::{Digest, Sha256};
use std::{
    env,
    fmt::Write as _,
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc, Mutex},
    thread,
    time::Instant,
};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
pub(crate) struct FileRoute {
    pub port: u16,
    pub can_receive: bool,
}

pub(crate) struct FileSession {
    pub(super) host: PairedHost,
    pub(super) device_id: Arc<str>,
    tunnel: Option<FileRoute>,
    prepare: Mutex<()>,
}

pub(crate) struct FileSendProgress {
    pub number: usize,
    pub total_files: usize,
    pub name: String,
    pub is_directory: bool,
    pub bytes_sent: u64,
    pub size: u64,
    pub saved: bool,
}

impl FileSession {
    pub(crate) fn open(
        endpoint: &str,
        tunnel: Option<FileRoute>,
        cancelled: &AtomicBool,
    ) -> Result<Self, String> {
        let host = PairedHost::discover_cancellable(endpoint, Some(cancelled))?;
        Self::from_paired(host, tunnel)
    }

    fn companion_port(&self) -> u16 {
        if self.tunnel.is_some() {
            crate::native_session::COMPANION_PORT
        } else {
            self.host.companion_port()
        }
    }

    pub(crate) fn from_paired(host: PairedHost, tunnel: Option<FileRoute>) -> Result<Self, String> {
        let loopback = host
            .host()
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
        match (loopback, tunnel) {
            (true, Some(route))
                if host.endpoint_port() == GAMESTREAM_PORT
                    && route.port >= 1024
                    && !matches!(route.port, STANDARD_PORT | DESKTOP_PORT) => {}
            (false, None) => {}
            _ => {
                return Err(
                    "当前 P2P 通道未提供文件接口，请重新打开邀请或使用主机的局域网地址。".into(),
                )
            }
        }
        let fingerprint = Sha256::digest(host.client_cert());
        let mut device_id = String::with_capacity(72);
        device_id.push_str("windows-");
        for byte in fingerprint {
            write!(device_id, "{byte:02X}").expect("writing to String cannot fail");
        }
        Ok(Self {
            host,
            device_id: device_id.into(),
            tunnel,
            prepare: Mutex::new(()),
        })
    }

    fn bind(
        &self,
        companion_port: u16,
        receiver_port: Option<u16>,
        cancelled: &AtomicBool,
    ) -> Result<Authorization, String> {
        check_cancelled(cancelled)?;
        let machine_name = env::var("COMPUTERNAME").unwrap_or_else(|_| "PiuLink Windows".into());
        let payload = serde_json::to_vec(&BindRequest {
            device_id: &self.device_id,
            device_name: &machine_name,
            refresh_only: true,
            transport: TRANSFER_MODE,
            receiver_port,
            directory_v1: receiver_port.map(|_| true),
        })
        .map_err(|error| error.to_string())?;
        let response = self.host.request_cancellable(
            companion_port,
            "POST",
            "/v1/transfer/pair",
            &[("Content-Type", "application/json")],
            &payload,
            8192,
            Instant::now() + AUTHORIZATION_TIMEOUT,
            Some(cancelled),
        );
        check_cancelled(cancelled)?;
        let response = response?;
        let body = Zeroizing::new(response.body);
        match response.status {
            200..=299 => Authorization::from_reply(&body),
            403 => Err("主机拒绝文件传输，请确认此电脑的串流配对仍有效。".into()),
            status => Err(format!("主机文件传输服务不可用（HTTP {status}）。")),
        }
    }

    pub(crate) fn send(
        &self,
        paths: &[PathBuf],
        cancelled: &AtomicBool,
        progress: impl FnMut(FileSendProgress),
    ) -> Result<(), String> {
        self.send_via(self.companion_port(), paths, cancelled, progress)
    }

    pub(super) fn send_via(
        &self,
        companion_port: u16,
        paths: &[PathBuf],
        cancelled: &AtomicBool,
        mut progress: impl FnMut(FileSendProgress),
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Ok(());
        }
        let _preparing = self.prepare.lock().map_err(|_| "文件传输会话已关闭。")?;
        check_cancelled(cancelled)?;
        let peer = self.bind(companion_port, None, cancelled)?;
        let port = match self.tunnel {
            Some(route) if peer.port == STANDARD_PORT => route.port,
            Some(_) => return Err("主机的文件传输端口与当前邀请通道不兼容。".into()),
            None => peer.port,
        };
        let kinds = paths
            .iter()
            .map(|path| {
                Kind::selected(path).map_err(|error| format!("无法读取所选项目（{error}）。"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !peer.directory_v1 && kinds.contains(&Kind::Directory) {
            return Err("此主机尚不支持整目录传输。可更新主机，或将文件夹压缩后再发送。".into());
        }
        let total = paths.len();
        let mut confirmed: Vec<String> = Vec::new();
        for (index, (path, kind)) in paths.iter().zip(kinds).enumerate() {
            if check_cancelled(cancelled).is_err() {
                return Err(format_batch_cancel(&confirmed, total, None));
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("文件名无效。")?;
            let is_directory = kind == Kind::Directory;
            let archive = if is_directory {
                progress(FileSendProgress {
                    number: index + 1,
                    total_files: total,
                    name: name.to_owned(),
                    is_directory,
                    bytes_sent: 0,
                    size: 0,
                    saved: false,
                });
                match TemporaryArchive::pack(path, cancelled) {
                    Ok(archive) => Some(archive),
                    Err(err) => {
                        return Err(if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                            format_batch_cancel(&confirmed, total, Some(name))
                        } else {
                            format_batch_error(&confirmed, total, name, err)
                        });
                    }
                }
            } else {
                None
            };
            let payload = archive
                .as_ref()
                .map_or(path.as_path(), |archive| &archive.path);
            let (mut input, size) = open_selected_file(payload)
                .map_err(|error| {
                    format_batch_error(&confirmed, total, name, format!("无法读取 {name}（{error}）。"))
                })?;
            let header = encode_payload_header(&self.device_id, &peer.token, name, size, kind)
                .map_err(|error| format_batch_error(&confirmed, total, name, error))?;
            let tls =
                self.host
                    .connect_tls(port, Instant::now() + HANDSHAKE_TIMEOUT, Some(cancelled));
            if check_cancelled(cancelled).is_err() {
                return Err(format_batch_cancel(&confirmed, total, Some(name)));
            }
            let tls = tls.map_err(|error| format_batch_error(&confirmed, total, name, error))?;
            let socket = tls.sock.into_inner();
            configure_socket(&socket)
                .map_err(|error| format_batch_error(&confirmed, total, name, error.to_string()))?;
            let timing = TransferTiming::new(cancelled, TRANSFER_IDLE, Some(TRANSFER_LIMIT));
            let tls = StreamOwned::new(tls.conn, timing.wrap(socket));
            match send_file_detailed(
                tls,
                &mut input,
                &header,
                size,
                &timing,
                |bytes_sent, saved| {
                    progress(FileSendProgress {
                        number: index + 1,
                        total_files: total,
                        name: name.to_owned(),
                        is_directory,
                        bytes_sent,
                        size,
                        saved,
                    });
                },
            ) {
                Ok(()) => confirmed.push(name.to_owned()),
                Err(SendItemError::CancelledBeforeComplete) => {
                    return Err(format_batch_cancel(&confirmed, total, Some(name)));
                }
                Err(SendItemError::CancelledAwaitingAck) => {
                    return Err(format_batch_ack_cancel(&confirmed, total, name));
                }
                Err(SendItemError::Other(err)) => {
                    return Err(format_batch_error(&confirmed, total, name, err));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn start_receiver(
        self,
        inbox: &Path,
        cancelled: &AtomicBool,
        saved: impl Fn(PathBuf) + Send + Sync + 'static,
    ) -> Result<FileReceiver, String> {
        if self.tunnel.is_some_and(|tunnel| !tunnel.can_receive) {
            return Err(
                "当前 P2P 通道支持向主机发送文件。要接收文件，请更新主机或使用局域网地址。".into(),
            );
        }
        check_cancelled(cancelled)?;
        fs::create_dir_all(inbox).map_err(|error| format!("无法创建接收文件夹（{error}）。"))?;
        let inbox =
            fs::canonicalize(inbox).map_err(|error| format!("无法打开接收文件夹（{error}）。"))?;
        let tls = self.host.server_config()?;
        let listener = listen_receiver(self.tunnel.is_some())
            .map_err(|error| format!("无法开启文件接收（{error}）。"))?;
        let port = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port();
        let companion_port = self.companion_port();
        let token = self.bind_receiver(companion_port, port, cancelled)?;
        check_cancelled(cancelled)?;
        let stopping = Arc::new(AtomicBool::new(false));
        let worker = ReceiverWorker {
            tls,
            stopping: Arc::clone(&stopping),
            inbox,
            session: self,
            companion_port,
            port,
            token: Mutex::new(token),
            saved,
        };
        let listener = thread::Builder::new()
            .name("piulink-file-listener".into())
            .spawn(move || worker.listen(listener))
            .map_err(|error| format!("无法开启文件接收（{error}）。"))?;
        Ok(FileReceiver {
            port,
            stopping,
            listener: Some(listener),
        })
    }

    pub(super) fn bind_receiver(
        &self,
        companion_port: u16,
        port: u16,
        cancelled: &AtomicBool,
    ) -> Result<Zeroizing<String>, String> {
        let peer = self.bind(companion_port, Some(port), cancelled)?;
        if self.tunnel.is_none() && peer.receiver_port.unwrap_or(STANDARD_PORT) != port {
            return Err(
                "标准接收端口正在使用，请更新对方的 PiuLink Host 以启用 Windows 文件接收。".into(),
            );
        }
        Ok(peer.token)
    }
}

fn summarize_confirmed_names(confirmed: &[String]) -> String {
    if confirmed.len() <= 3 {
        confirmed.join("、")
    } else {
        format!("{} 等", confirmed[..3].join("、"))
    }
}

fn format_batch_cancel(confirmed: &[String], total: usize, current: Option<&str>) -> String {
    if confirmed.is_empty() {
        return CANCELLED_MESSAGE.into();
    }
    let saved_names = summarize_confirmed_names(confirmed);
    match current {
        Some(name) => format!(
            "已确认保存 {}/{} 项（{saved_names}）；“{name}”及后续传输已取消。",
            confirmed.len(),
            total
        ),
        None => format!(
            "已确认保存 {}/{} 项（{saved_names}）；剩余传输已取消。",
            confirmed.len(),
            total
        ),
    }
}

fn format_batch_ack_cancel(confirmed: &[String], total: usize, current: &str) -> String {
    if total <= 1 {
        return ACK_CANCELLED_MESSAGE.into();
    }
    if confirmed.is_empty() {
        format!(
            "已确认保存 0/{total} 项；“{current}”数据已发送，但在等待远端确认时已取消，保存结果未知，请检查远端下载目录。"
        )
    } else {
        let saved_names = summarize_confirmed_names(confirmed);
        format!(
            "已确认保存 {}/{total} 项（{saved_names}）；“{current}”数据已发送，但在等待远端确认时已取消，保存结果未知，请检查远端下载目录。",
            confirmed.len()
        )
    }
}

fn format_batch_error(confirmed: &[String], total: usize, current: &str, err: String) -> String {
    if confirmed.is_empty() {
        return err;
    }
    let saved_names = summarize_confirmed_names(confirmed);
    format!(
        "已确认保存 {}/{total} 项（{saved_names}）；“{current}”失败：{err}",
        confirmed.len()
    )
}
