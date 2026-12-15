use anyhow::{ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{Read, Write};
use zeroize::{Zeroize, Zeroizing};

const MAX_FRAME: usize = 4096;
const MAX_DEPTH: usize = 4;

#[derive(Serialize)]
pub(crate) struct ChallengeResponse<'a> {
    pub nonce: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Proof {
    pub(super) key: Option<String>,
    pub(super) signature: Option<String>,
    pub(super) name: Option<String>,
    pub(super) password: Option<String>,
    pub(super) invitation: Option<String>,
    #[serde(default, deserialize_with = "crate::displays::deserialize_null_default")]
    pub(super) request_approval: bool,
    #[serde(default, deserialize_with = "crate::displays::deserialize_null_default")]
    pub(super) direct_address: bool,
}

impl Drop for Proof {
    fn drop(&mut self) {
        self.password.zeroize();
        self.invitation.zeroize();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reply {
    pub status: &'static str,
    pub launch_permit: Option<String>,
    pub method: Option<&'static str>,
}

impl Reply {
    pub fn new(status: &'static str) -> Self {
        Self {
            status,
            launch_permit: None,
            method: None,
        }
    }
}

pub(crate) fn read_frame<T: DeserializeOwned>(stream: &mut impl Read) -> Result<T> {
    let mut header = [0; 4];
    stream
        .read_exact(&mut header)
        .context("read device access frame length")?;
    let length = u32::from_be_bytes(header) as usize;
    ensure!(
        (1..=MAX_FRAME).contains(&length),
        "invalid device access frame length"
    );
    let mut payload = Zeroizing::new(vec![0; length]);
    stream
        .read_exact(&mut payload)
        .context("read device access frame")?;
    ensure!(
        bounded_json(&payload),
        "device access frame is too deeply nested"
    );
    // Do not include JSON parser errors in logs. They may include untrusted values.
    serde_json::from_slice(&payload).map_err(|_| anyhow::anyhow!("invalid device access frame"))
}

pub(crate) fn write_frame<T: Serialize>(stream: &mut impl Write, frame: &T) -> Result<()> {
    let payload = Zeroizing::new(serde_json::to_vec(frame)?);
    ensure!(
        (1..=MAX_FRAME).contains(&payload.len()),
        "invalid device access frame length"
    );
    stream.write_all(&(payload.len() as u32).to_be_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()?;
    Ok(())
}

fn bounded_json(bytes: &[u8]) -> bool {
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for &byte in bytes {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else {
            match byte {
                b'"' => in_string = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return false;
                    }
                }
                b'}' | b']' => {
                    let Some(next) = depth.checked_sub(1) else {
                        return false;
                    };
                    depth = next;
                }
                _ => {}
            }
        }
    }
    !in_string && depth == 0
}
