use super::directory::Kind;
use super::{DESKTOP_PORT, STANDARD_PORT, TRANSFER_MODE};
use piulink_file_transfer::{DropExtensionV2, Header, HEADER_BYTES, MAXIMUM_BYTES};
use serde::{Deserialize, Serialize};
use std::io::{self, Read};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BindRequest<'a> {
    pub(super) device_id: &'a str,
    pub(super) device_name: &'a str,
    pub(super) refresh_only: bool,
    pub(super) transport: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) receiver_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) directory_v1: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BindReply {
    token: String,
    port: u16,
    transport: String,
    receiver_port: Option<u16>,
    #[serde(default)]
    directory_v1: bool,
}

pub(super) struct Authorization {
    pub(super) token: Zeroizing<String>,
    pub(super) port: u16,
    pub(super) receiver_port: Option<u16>,
    pub(super) directory_v1: bool,
}

impl Authorization {
    pub(super) fn from_reply(bytes: &[u8]) -> Result<Self, String> {
        let invalid = || "主机未返回有效的加密文件传输授权。".to_owned();
        let reply: BindReply = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let token = Zeroizing::new(reply.token);
        if reply.transport != TRANSFER_MODE
            || reply.port == 0
            || !(32..=128).contains(&token.len())
            || !matches!(
                reply.receiver_port,
                None | Some(STANDARD_PORT | DESKTOP_PORT)
            )
        {
            return Err(invalid());
        }
        Ok(Self {
            token,
            port: reply.port,
            receiver_port: reply.receiver_port,
            directory_v1: reply.directory_v1,
        })
    }
}

#[cfg(test)]
pub(super) fn encode_header(
    device: &str,
    token: &str,
    name: &str,
    size: u64,
) -> Result<Zeroizing<Vec<u8>>, String> {
    encode_payload_header(device, token, name, size, Kind::File)
}

pub(super) fn encode_payload_header(
    device: &str,
    token: &str,
    name: &str,
    size: u64,
    kind: Kind,
) -> Result<Zeroizing<Vec<u8>>, String> {
    if kind == Kind::File && size > MAXIMUM_BYTES {
        return Err("每个文件最大为 2 GiB。".into());
    }
    let invalid = || "文件名或传输授权无效。".to_owned();
    let mut fixed = [0; HEADER_BYTES];
    let header = Header {
        device: device.len().try_into().map_err(|_| invalid())?,
        token: token.len().try_into().map_err(|_| invalid())?,
        name: name.len().try_into().map_err(|_| invalid())?,
        size,
    };
    if !kind.write_header(header, &mut fixed) {
        return Err(invalid());
    }
    let mut encoded = Zeroizing::new(Vec::with_capacity(
        fixed.len() + device.len() + token.len() + name.len(),
    ));
    encoded.extend_from_slice(&fixed);
    encoded.extend_from_slice(device.as_bytes());
    encoded.extend_from_slice(token.as_bytes());
    encoded.extend_from_slice(name.as_bytes());
    Ok(encoded)
}

pub(super) fn encode_payload_header_v2(
    device: &str,
    token: &str,
    name: &str,
    size: u64,
    kind: Kind,
    ext: &DropExtensionV2,
) -> Result<Zeroizing<Vec<u8>>, String> {
    if kind == Kind::File && size > MAXIMUM_BYTES {
        return Err("每个文件最大为 2 GiB。".into());
    }
    let invalid = || "文件名或传输授权无效。".to_owned();
    let mut fixed = [0; HEADER_BYTES];
    let header = Header {
        device: device.len().try_into().map_err(|_| invalid())?,
        token: token.len().try_into().map_err(|_| invalid())?,
        name: name.len().try_into().map_err(|_| invalid())?,
        size,
    };
    if !header.encode_v2(kind == Kind::Directory, &mut fixed) {
        return Err(invalid());
    }
    let ext_bytes = ext.encode();
    let mut encoded = Zeroizing::new(Vec::with_capacity(
        fixed.len() + device.len() + token.len() + name.len() + ext_bytes.len(),
    ));
    encoded.extend_from_slice(&fixed);
    encoded.extend_from_slice(device.as_bytes());
    encoded.extend_from_slice(token.as_bytes());
    encoded.extend_from_slice(name.as_bytes());
    encoded.extend_from_slice(&ext_bytes);
    Ok(encoded)
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DropTransferAckV2 {
    #[serde(default)]
    pub resolved_dir: String,
    #[serde(default)]
    pub target_kind: String,
    #[serde(default)]
    pub file_name: String,
}

pub(super) fn read_header(
    input: &mut impl Read,
    device: &str,
    authenticate: impl FnOnce(&[u8]) -> io::Result<()>,
) -> io::Result<(String, u64, Kind)> {
    let mut fixed = [0; HEADER_BYTES];
    input.read_exact(&mut fixed)?;
    let (kind, header) = Kind::read_header(fixed).ok_or(io::ErrorKind::InvalidData)?;
    let device_end = usize::from(header.device);
    let token_end = device_end + usize::from(header.token);
    let mut fields = Zeroizing::new(vec![0; token_end + usize::from(header.name)]);
    input.read_exact(&mut fields)?;
    if &fields[..device_end] != device.as_bytes() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let name = std::str::from_utf8(&fields[token_end..]).map_err(|_| io::ErrorKind::InvalidData)?;
    authenticate(&fields[device_end..token_end])?;
    Ok((name.to_owned(), header.size, kind))
}

pub(super) fn require_token(wire: &[u8], authorized: &str) -> io::Result<()> {
    if bool::from(wire.ct_eq(authorized.as_bytes())) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteRootEntry {
    pub label: String,
    pub path: String,
    pub kind: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteDirectoryListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<RemoteFileEntry>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RemoteRootsReply {
    pub(super) roots: Vec<RemoteRootEntry>,
}

#[derive(Serialize)]
pub(super) struct RemotePathRequest<'a> {
    pub(super) path: &'a str,
}
