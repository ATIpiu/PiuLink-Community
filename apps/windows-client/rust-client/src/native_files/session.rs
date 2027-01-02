use super::directory::{Kind, TemporaryArchive};
use super::protocol::{
    encode_payload_header, encode_payload_header_v2, Authorization, BindRequest,
    DropTransferAckV2, RemoteDirectoryListing, RemotePathRequest, RemoteRootEntry,
    RemoteRootsReply,
};
use super::receiver::{FileReceiver, ReceiverWorker};
use super::transport::{
    check_cancelled, configure_socket, listen_receiver, open_selected_file, send_file_detailed,
    send_file_detailed_v2, SendItemError, TransferTiming, ACK_CANCELLED_MESSAGE,
    CANCELLED_MESSAGE,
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
        self.start_receiver_with_events(inbox, cancelled, saved, |_| {})
    }

    pub(crate) fn start_receiver_with_events(
        self,
        inbox: &Path,
        cancelled: &AtomicBool,
        saved: impl Fn(PathBuf) + Send + Sync + 'static,
        on_error: impl Fn(String) + Send + Sync + 'static,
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
        let slot_gate = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
        let worker = ReceiverWorker {
            tls,
            stopping: Arc::clone(&stopping),
            slot_gate: Arc::clone(&slot_gate),
            inbox,
            session: self,
            companion_port,
            port,
            token: Mutex::new(token),
            saved,
            on_error,
        };
        let listener = thread::Builder::new()
            .name("piulink-file-listener".into())
            .spawn(move || worker.listen(listener))
            .map_err(|error| format!("无法开启文件接收（{error}）。"))?;
        Ok(FileReceiver {
            port,
            stopping,
            slot_gate,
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

    #[allow(dead_code)]
    pub(crate) fn list_remote_roots(
        &self,
        cancelled: &AtomicBool,
    ) -> Result<Vec<RemoteRootEntry>, String> {
        list_remote_roots_on(&self.host, self.companion_port(), cancelled)
    }

    #[allow(dead_code)]
    pub(crate) fn list_remote_dir(
        &self,
        path: &str,
        cancelled: &AtomicBool,
    ) -> Result<RemoteDirectoryListing, String> {
        list_remote_dir_on(&self.host, self.companion_port(), path, cancelled)
    }

    #[allow(dead_code)]
    pub(crate) fn download_remote_file(
        &self,
        remote_path: &str,
        dest_dir: &Path,
        cancelled: &AtomicBool,
        progress: impl FnMut(u64, u64),
    ) -> Result<PathBuf, String> {
        download_remote_file_on(
            &self.host,
            self.companion_port(),
            remote_path,
            dest_dir,
            cancelled,
            progress,
        )
    }
}

pub(crate) fn send_dropped_files_on(
    host: &PairedHost,
    companion_port: u16,
    file_route: Option<FileRoute>,
    paths: &[PathBuf],
    drop_nx: f32,
    drop_ny: f32,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(FileSendProgress),
) -> Result<Vec<DropTransferAckV2>, String> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    check_cancelled(cancelled)?;
    let fingerprint = Sha256::digest(host.client_cert());
    let mut device_id = String::with_capacity(72);
    device_id.push_str("windows-");
    for byte in fingerprint {
        write!(device_id, "{byte:02X}").expect("writing to String cannot fail");
    }
    let machine_name = env::var("COMPUTERNAME").unwrap_or_else(|_| "PiuLink Windows".into());
    let payload = serde_json::to_vec(&BindRequest {
        device_id: &device_id,
        device_name: &machine_name,
        refresh_only: true,
        transport: TRANSFER_MODE,
        receiver_port: None,
        directory_v1: None,
    })
    .map_err(|error| error.to_string())?;
    let response = host.request_cancellable(
        companion_port,
        "POST",
        "/v1/transfer/pair",
        &[("Content-Type", "application/json")],
        &payload,
        8192,
        Instant::now() + AUTHORIZATION_TIMEOUT,
        Some(cancelled),
    )?;
    check_cancelled(cancelled)?;
    let body = Zeroizing::new(response.body);
    let peer = match response.status {
        200..=299 => Authorization::from_reply(&body)?,
        403 => return Err("主机拒绝文件传输，请确认此电脑的串流配对仍有效。".into()),
        status => return Err(format!("主机文件传输服务不可用（HTTP {status}）。")),
    };

    let kinds = paths
        .iter()
        .map(|path| Kind::selected(path).map_err(|error| format!("无法读取所选项目（{error}）。")))
        .collect::<Result<Vec<_>, _>>()?;
    if !peer.directory_v1 && kinds.contains(&Kind::Directory) {
        return Err("此主机尚不支持整目录传输。可更新主机，或将文件夹压缩后再发送。".into());
    }

    let total = paths.len();
    let mut acks = Vec::with_capacity(total);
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
        let payload_path = archive
            .as_ref()
            .map_or(path.as_path(), |archive| &archive.path);
        let (mut input, size) = open_selected_file(payload_path).map_err(|error| {
            format_batch_error(&confirmed, total, name, format!("无法读取 {name}（{error}）。"))
        })?;
        let transfer_id = *uuid::Uuid::new_v4().as_bytes();
        let ext = piulink_file_transfer::DropExtensionV2::for_drop(drop_nx, drop_ny, transfer_id);
        let header_v2 =
            encode_payload_header_v2(&device_id, &peer.token, name, size, kind, &ext)
                .map_err(|error| format_batch_error(&confirmed, total, name, error))?;
        let transfer_port = match file_route {
            Some(route) if peer.port == STANDARD_PORT && route.port >= 1024
                && !matches!(route.port, STANDARD_PORT | DESKTOP_PORT) => route.port,
            Some(_) => return Err("主机的文件传输端口与当前邀请通道不兼容。".into()),
            None if host.host().parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) =>
                return Err("当前邀请通道未提供文件传输端口。".into()),
            None => peer.port,
        };
        let tls = host
            .connect_tls(
                transfer_port,
                Instant::now() + HANDSHAKE_TIMEOUT,
                Some(cancelled),
            )
            .map_err(|error| format_batch_error(&confirmed, total, name, error))?;
        let socket = tls.sock.into_inner();
        configure_socket(&socket)
            .map_err(|error| format_batch_error(&confirmed, total, name, error.to_string()))?;
        let timing = TransferTiming::new(cancelled, TRANSFER_IDLE, Some(TRANSFER_LIMIT));
        let tls = StreamOwned::new(tls.conn, timing.wrap(socket));
        match send_file_detailed_v2(
            tls,
            &mut input,
            &header_v2,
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
            Ok(ack) => {
                confirmed.push(name.to_owned());
                acks.push(ack);
            }
            Err(SendItemError::CancelledBeforeComplete) => {
                return Err(format_batch_cancel(&confirmed, total, Some(name)));
            }
            Err(SendItemError::CancelledAwaitingAck) => {
                return Err(format_batch_ack_cancel(&confirmed, total, name));
            }
            Err(SendItemError::Other(v2_err)) => {
                // Only fall back to PIULINK1/PIUDIR01 when the peer rejects the V2 protocol header.
                let v2_unsupported = v2_err.contains("PIULINK2")
                    || v2_err.contains("PIUDIR02")
                    || v2_err.contains("unsupported")
                    || v2_err.contains("invalid_header")
                    || v2_err.contains("unknown protocol")
                    || v2_err.contains("拒绝");
                if !v2_unsupported {
                    return Err(format_batch_error(&confirmed, total, name, v2_err));
                }
                // Backward-compatible fallback to PIULINK1/PIUDIR01 for older hosts.
                let (mut input_v1, size_v1) =
                    open_selected_file(payload_path).map_err(|error| {
                        format_batch_error(
                            &confirmed,
                            total,
                            name,
                            format!("无法读取 {name}（{error}）。"),
                        )
                    })?;
                let header_v1 = encode_payload_header(&device_id, &peer.token, name, size_v1, kind)
                    .map_err(|error| format_batch_error(&confirmed, total, name, error))?;
                let tls_v1 = host
                    .connect_tls(
                        peer.port,
                        Instant::now() + HANDSHAKE_TIMEOUT,
                        Some(cancelled),
                    )
                    .map_err(|error| format_batch_error(&confirmed, total, name, error))?;
                let socket_v1 = tls_v1.sock.into_inner();
                configure_socket(&socket_v1).map_err(|error| {
                    format_batch_error(&confirmed, total, name, error.to_string())
                })?;
                let timing_v1 =
                    TransferTiming::new(cancelled, TRANSFER_IDLE, Some(TRANSFER_LIMIT));
                let tls_v1 = StreamOwned::new(tls_v1.conn, timing_v1.wrap(socket_v1));
                send_file_detailed(
                    tls_v1,
                    &mut input_v1,
                    &header_v1,
                    size_v1,
                    &timing_v1,
                    |bytes_sent, saved| {
                        progress(FileSendProgress {
                            number: index + 1,
                            total_files: total,
                            name: name.to_owned(),
                            is_directory,
                            bytes_sent,
                            size: size_v1,
                            saved,
                        });
                    },
                )
                .map_err(|err| match err {
                    SendItemError::CancelledBeforeComplete => {
                        format_batch_cancel(&confirmed, total, Some(name))
                    }
                    SendItemError::CancelledAwaitingAck => {
                        format_batch_ack_cancel(&confirmed, total, name)
                    }
                    SendItemError::Other(msg) => format_batch_error(&confirmed, total, name, msg),
                })?;
                confirmed.push(name.to_owned());
                acks.push(DropTransferAckV2 {
                    resolved_dir: String::new(),
                    target_kind: "inbox".into(),
                    file_name: name.to_owned(),
                });
            }
        }
    }
    Ok(acks)
}

fn remote_access_error(body: &[u8], fallback: &str) -> String {
    match serde_json::from_slice::<serde_json::Value>(body) {
        Ok(value) if value.get("error").and_then(|v| v.as_str()) == Some("permanent_trust_required") => {
            "请先在被控电脑上将此设备设为永久信任，再浏览或下载文件。".to_owned()
        }
        _ => fallback.to_owned(),
    }
}

pub(crate) fn list_remote_roots_on(
    host: &PairedHost,
    companion_port: u16,
    cancelled: &AtomicBool,
) -> Result<Vec<RemoteRootEntry>, String> {
    check_cancelled(cancelled)?;
    let response = host.request_cancellable(
        companion_port,
        "GET",
        "/v1/transfer/roots",
        &[],
        &[],
        64 * 1024,
        Instant::now() + AUTHORIZATION_TIMEOUT,
        Some(cancelled),
    )?;
    check_cancelled(cancelled)?;
    match response.status {
        200..=299 => {
            let reply: RemoteRootsReply = serde_json::from_slice(&response.body)
                .map_err(|_| "远端主机返回的目录列表格式无效。".to_owned())?;
            Ok(reply.roots)
        }
        403 => Err(remote_access_error(&response.body, "主机拒绝访问远程文件，请确认此电脑的串流配对仍有效。")),
        404 => Err("远端主机版本暂不支持远程浏览与下载，请更新对方 PiuLink。".into()),
        status => Err(format!("获取远程目录列表失败（HTTP {status}）。")),
    }
}

pub(crate) fn list_remote_dir_on(
    host: &PairedHost,
    companion_port: u16,
    path: &str,
    cancelled: &AtomicBool,
) -> Result<RemoteDirectoryListing, String> {
    check_cancelled(cancelled)?;
    let payload = serde_json::to_vec(&RemotePathRequest { path })
        .map_err(|error| error.to_string())?;
    let response = host.request_cancellable(
        companion_port,
        "POST",
        "/v1/transfer/list",
        &[("Content-Type", "application/json")],
        &payload,
        2 * 1024 * 1024,
        Instant::now() + AUTHORIZATION_TIMEOUT,
        Some(cancelled),
    )?;
    check_cancelled(cancelled)?;
    match response.status {
        200..=299 => serde_json::from_slice(&response.body)
            .map_err(|_| "远端主机返回的文件夹内容格式无效。".to_owned()),
        400 => Err("所选远程路径无效或不是文件夹。".into()),
        403 => Err(remote_access_error(&response.body, "无权访问该远程目录。")),
        404 => Err("远程目录不存在或主机版本暂不支持远程浏览。".into()),
        status => Err(format!("读取远程目录失败（HTTP {status}）。")),
    }
}

pub(crate) fn download_remote_file_on(
    host: &PairedHost,
    companion_port: u16,
    remote_path: &str,
    dest_dir: &Path,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    use std::io::{BufReader, Read, Write};
    check_cancelled(cancelled)?;
    fs::create_dir_all(dest_dir)
        .map_err(|error| format!("无法创建本地接收目录（{error}）。"))?;
    let payload = serde_json::to_vec(&RemotePathRequest { path: remote_path })
        .map_err(|error| error.to_string())?;
    let mut tls = host.connect_tls(
        companion_port,
        Instant::now() + HANDSHAKE_TIMEOUT,
        Some(cancelled),
    )?;
    check_cancelled(cancelled)?;
    tls.sock
        .set_deadline(Instant::now() + AUTHORIZATION_TIMEOUT);
    let mut peer = host.peer_addr();
    peer.set_port(companion_port);
    let request = format!(
        "POST /v1/transfer/download HTTP/1.1\r\nHost: {peer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    tls.write_all(request.as_bytes())
        .and_then(|()| tls.write_all(&payload))
        .and_then(|()| tls.flush())
        .map_err(|error| format!("发送下载请求失败（{error}）。"))?;

    let mut reader = BufReader::new(tls);
    let mut header_bytes = Vec::with_capacity(512);
    while header_bytes.len() < 32 * 1024 {
        let mut byte = [0u8; 1];
        reader
            .read_exact(&mut byte)
            .map_err(|error| format!("读取远端下载响应失败（{error}）。"))?;
        header_bytes.push(byte[0]);
        if header_bytes.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !header_bytes.ends_with(b"\r\n\r\n") {
        return Err("远端下载响应头过长或无效。".into());
    }
    let mut parsed_headers = [httparse::EMPTY_HEADER; 32];
    let mut response = httparse::Response::new(&mut parsed_headers);
    if !response
        .parse(&header_bytes)
        .map_err(|_| "远端下载响应无效。".to_owned())?
        .is_complete()
    {
        return Err("远端下载响应不完整。".into());
    }
    let status = response.code.unwrap_or(0);
    if status != 200 {
        return Err(match status {
            400 => "远程路径不是可下载文件或超出大小限制。".into(),
            403 => {
                let mut denial = Vec::new();
                // A fixed-size error body is sufficient. Never buffer a remote file as an error.
                if let Some(len) = response.headers.iter()
                    .find(|h| h.name.eq_ignore_ascii_case("content-length"))
                    .and_then(|h| std::str::from_utf8(h.value).ok()?.trim().parse::<usize>().ok())
                    .filter(|&len| len <= 4096)
                {
                    denial.resize(len, 0);
                    if reader.read_exact(&mut denial).is_err() {
                        denial.clear();
                    }
                }
                remote_access_error(&denial, "无权下载该远程文件。")
            },
            404 => "远程文件不存在或主机版本暂不支持下载。".into(),
            _ => format!("下载远程文件失败（HTTP {status}）。"),
        });
    }
    let mut content_length: Option<u64> = None;
    let mut header_name: Option<String> = None;
    let mut is_chunked = false;
    for h in response.headers.iter() {
        if h.name.eq_ignore_ascii_case("Content-Length") {
            if let Ok(text) = std::str::from_utf8(h.value) {
                content_length = text.trim().parse::<u64>().ok();
            }
        } else if h.name.eq_ignore_ascii_case("Transfer-Encoding") {
            if let Ok(text) = std::str::from_utf8(h.value) {
                if text
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
                {
                    is_chunked = true;
                }
            }
        } else if h.name.eq_ignore_ascii_case("X-File-Name") {
            if let Ok(text) = std::str::from_utf8(h.value) {
                header_name = Some(percent_decode_header(text.trim()));
            }
        }
    }
    let fallback_name = Path::new(remote_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download.bin");
    let raw_name = header_name.as_deref().unwrap_or(fallback_name);
    let safe_name = sanitize_download_filename(raw_name);
    let (mut out_file, dest_path) = create_unique_file(dest_dir, &safe_name)?;

    let total = if is_chunked { 0 } else { content_length.unwrap_or(0) };
    progress(0, total);
    let mut received = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    let copy_result: Result<(), String> = (|| {
        if is_chunked {
            copy_chunked_body(
                &mut reader,
                |r| {
                    check_cancelled(cancelled)?;
                    r.get_mut()
                        .sock
                        .set_deadline(Instant::now() + TRANSFER_IDLE);
                    Ok(())
                },
                &mut out_file,
                &mut received,
                &mut progress,
            )?;
        } else {
            loop {
                check_cancelled(cancelled)?;
                reader
                    .get_mut()
                    .sock
                    .set_deadline(Instant::now() + TRANSFER_IDLE);
                let to_read = if let Some(expected) = content_length {
                    let remaining = expected.saturating_sub(received);
                    if remaining == 0 {
                        break;
                    }
                    (remaining as usize).min(buf.len())
                } else {
                    buf.len()
                };
                let n = reader
                    .read(&mut buf[..to_read])
                    .map_err(|error| format!("下载文件数据时连接中断（{error}）。"))?;
                if n == 0 {
                    if let Some(expected) = content_length {
                        if received < expected {
                            return Err("远端提前断开，文件未下载完整。".into());
                        }
                    }
                    break;
                }
                let next_received = received.saturating_add(n as u64);
                if content_length.is_none() && next_received > MAX_UNKNOWN_LENGTH_DOWNLOAD_BYTES {
                    return Err("未提供文件大小且下载内容超过最大允许上限。".into());
                }
                out_file
                    .write_all(&buf[..n])
                    .map_err(|error| format!("写入本地文件失败（{error}）。"))?;
                received = next_received;
                progress(received, total);
            }
        }
        out_file
            .flush()
            .map_err(|error| format!("保存本地文件失败（{error}）。"))?;
        Ok(())
    })();

    if let Err(err) = copy_result {
        drop(out_file);
        if let Err(rm_err) = fs::remove_file(&dest_path) {
            if rm_err.kind() != std::io::ErrorKind::NotFound {
                return Err(format!(
                    "{err}（清理残留未完成文件失败：{}，请手动删除：{rm_err}）",
                    dest_path.display()
                ));
            }
        }
        return Err(err);
    }
    Ok(dest_path)
}

fn read_crlf_line<R: std::io::BufRead>(reader: &mut R, max_len: usize) -> Result<String, String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = reader
            .read(&mut byte)
            .map_err(|error| format!("下载分块传输头失败（{error}）。"))?;
        if n == 0 {
            return Err("远端分块传输连接提前断开。".into());
        }
        if byte[0] == b'\n' {
            break;
        }
        if line.len() >= max_len {
            return Err("远端分块传输头过长。".into());
        }
        line.push(byte[0]);
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8(line).map_err(|_| "远端分块传输编码格式无效。".to_owned())
}

pub(super) fn copy_chunked_body<R: std::io::BufRead>(
    reader: &mut R,
    mut before_read: impl FnMut(&mut R) -> Result<(), String>,
    out_file: &mut fs::File,
    received: &mut u64,
    progress: &mut impl FnMut(u64, u64),
) -> Result<(), String> {
    use std::io::Write;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        before_read(reader)?;
        let size_line = read_crlf_line(reader, 4096)?;
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        if hex_part.is_empty() {
            return Err("远端分块大小格式无效。".into());
        }
        let chunk_size = u64::from_str_radix(hex_part, 16)
            .map_err(|_| "远端分块大小解析失败。".to_owned())?;
        if chunk_size == 0 {
            loop {
                before_read(reader)?;
                let trailer = read_crlf_line(reader, 4096)?;
                if trailer.is_empty() {
                    break;
                }
            }
            return Ok(());
        }
        let mut remaining = chunk_size;
        while remaining > 0 {
            before_read(reader)?;
            let want = (remaining as usize).min(buf.len());
            let n = reader
                .read(&mut buf[..want])
                .map_err(|error| format!("下载分块数据时连接中断（{error}）。"))?;
            if n == 0 {
                return Err("远端分块数据未传输完整即断开连接。".into());
            }
            let next_received = received.saturating_add(n as u64);
            if next_received > MAX_UNKNOWN_LENGTH_DOWNLOAD_BYTES {
                return Err("分块下载内容超过最大允许上限。".into());
            }
            out_file
                .write_all(&buf[..n])
                .map_err(|error| format!("写入本地文件失败（{error}）。"))?;
            *received = next_received;
            remaining -= n as u64;
            progress(*received, 0);
        }
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .map_err(|error| format!("读取分块结尾分隔符失败（{error}）。"))?;
        if crlf != *b"\r\n" {
            return Err("远端分块结尾分隔符无效。".into());
        }
    }
}

pub(super) fn percent_decode_header(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8(out).unwrap_or_else(|_| input.to_owned());
    decoded.chars().filter(|c| !c.is_control()).collect()
}

const MAX_UNKNOWN_LENGTH_DOWNLOAD_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_DOWNLOAD_FILENAME_UTF16: usize = 200;

fn is_windows_reserved_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches(|c: char| c.is_whitespace());
    matches!(
        base.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn truncate_utf16_preserve_ext(name: &str, max_units: usize) -> String {
    if name.encode_utf16().count() <= max_units {
        return name.to_owned();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < name.len() => (&name[..idx], Some(&name[idx..])),
        _ => (name, None),
    };
    let ext_units = ext.map_or(0, |e| e.encode_utf16().count());
    let budget = if ext.is_some() && ext_units < max_units {
        max_units - ext_units
    } else {
        max_units
    };
    let mut out = String::new();
    let mut used = 0usize;
    for ch in stem.chars() {
        let len = ch.len_utf16();
        if used + len > budget {
            break;
        }
        out.push(ch);
        used += len;
    }
    let trimmed_stem = out.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if let Some(ext) = ext.filter(|_| ext_units < max_units) {
        format!("{trimmed_stem}{ext}")
    } else {
        trimmed_stem.to_owned()
    }
}

fn sanitize_download_filename(name: &str) -> String {
    let trimmed = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("download.bin")
        .trim();
    let cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if cleaned.is_empty() {
        return "download.bin".to_owned();
    }
    let capped = truncate_utf16_preserve_ext(cleaned, MAX_DOWNLOAD_FILENAME_UTF16);
    let capped = capped.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if capped.is_empty() {
        return "download.bin".to_owned();
    }
    if is_windows_reserved_name(capped) {
        format!("_{capped}")
    } else {
        capped.to_owned()
    }
}

fn create_unique_file(dir: &Path, name: &str) -> Result<(fs::File, PathBuf), String> {
    let base = Path::new(name);
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("download");
    let ext = base.extension().and_then(|e| e.to_str());
    for index in 0u32..1000 {
        let candidate_name = if index == 0 {
            name.to_owned()
        } else if let Some(ext) = ext {
            format!("{stem} ({index}).{ext}")
        } else {
            format!("{stem} ({index})")
        };
        let path = dir.join(&candidate_name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((file, path)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("无法创建本地文件 {candidate_name}（{err}）。")),
        }
    }
    Err("本地接收目录中存在过多同名文件，请清理后重试。".into())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permanent_trust_hint_requires_the_server_error_code() {
        let denied = br#"{"error":"permanent_trust_required"}"#;
        assert!(remote_access_error(denied, "fallback").contains("永久信任"));
        for other in [br#"{"error":"paired_tls_required"}"#.as_slice(), br#"{"message":"permanent_trust_required"}"#, b"invalid"] {
            assert_eq!(remote_access_error(other, "fallback"), "fallback");
        }
    }

    #[test]
    fn sanitize_download_filename_handles_reserved_trailing_and_utf16_cap() {
        assert_eq!(sanitize_download_filename("CON"), "_CON");
        assert_eq!(sanitize_download_filename("con.txt"), "_con.txt");
        assert_eq!(sanitize_download_filename("NUL.tar.gz"), "_NUL.tar.gz");
        assert_eq!(sanitize_download_filename("COM1.log"), "_COM1.log");
        assert_eq!(sanitize_download_filename("lpt9"), "_lpt9");
        assert_eq!(sanitize_download_filename("report. . ."), "report");
        assert_eq!(sanitize_download_filename("...  "), "download.bin");
        assert_eq!(sanitize_download_filename("..\\dir\\evil:name?.txt"), "evil_name_.txt");
        assert_eq!(sanitize_download_filename("CONSOLE.txt"), "CONSOLE.txt");

        let long_ascii = format!("{}.bin", "a".repeat(300));
        let sanitized_ascii = sanitize_download_filename(&long_ascii);
        assert!(sanitized_ascii.encode_utf16().count() <= MAX_DOWNLOAD_FILENAME_UTF16);
        assert!(sanitized_ascii.ends_with(".bin"));

        let long_emoji = format!("{}.zip", "😀".repeat(150));
        let sanitized_emoji = sanitize_download_filename(&long_emoji);
        assert!(sanitized_emoji.encode_utf16().count() <= MAX_DOWNLOAD_FILENAME_UTF16);
        assert!(sanitized_emoji.ends_with(".zip"));
    }
}
