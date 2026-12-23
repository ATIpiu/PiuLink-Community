use crate::Role;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use tokio::sync::oneshot;
use webrtc_ice::{
    agent::Agent,
    candidate::{candidate_base::unmarshal_candidate, Candidate, CandidateType},
    network_type::NetworkType,
    udp_mux::UDPMuxDefault,
    udp_network::UDPNetwork,
    url::Url,
};
use webrtc_util::{vnet::net::Net, Conn};
use zeroize::Zeroize;

pub(super) const MAX_CANDIDATES: usize = 24;
pub(super) const MAX_SIGNAL_BODY: u64 = 8192;
pub const DEFAULT_SERVICE: &str = "https://47.93.41.226:8443/piulink/";
pub(super) const STUN_PROBE_DELAYS_MS: &[u64] = &[350, 500, 700, 900];

fn ice_debug_enabled() -> bool {
    std::env::var_os("PIULINK_ICE_DEBUG").is_some_and(|v| v != "0" && !v.is_empty())
}

fn is_ice_warning_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("fail")
        || lower.contains("error")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("unable")
        || lower.contains("invalid")
        || lower.contains("missing")
}

pub(super) fn ice_debug_log(msg: &str) {
    let is_warn = is_ice_warning_message(msg);
    if !is_warn && !ice_debug_enabled() {
        return;
    }
    #[cfg(target_os = "android")]
    {
        use std::ffi::{c_char, c_int, CString};
        type LogWriteFn = unsafe extern "C" fn(c_int, *const c_char, *const c_char) -> c_int;
        static LOG_FN: std::sync::OnceLock<Option<LogWriteFn>> = std::sync::OnceLock::new();
        let func = *LOG_FN.get_or_init(|| unsafe {
            let mut sym = libc::dlsym(libc::RTLD_DEFAULT, c"__android_log_write".as_ptr());
            if sym.is_null() {
                let handle =
                    libc::dlopen(c"liblog.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
                if !handle.is_null() {
                    sym = libc::dlsym(handle, c"__android_log_write".as_ptr());
                }
            }
            if sym.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut libc::c_void, LogWriteFn>(sym))
            }
        });
        let priority: c_int = if is_warn { 5 } else { 4 };
        if let (Some(f), Ok(c_msg)) = (func, CString::new(msg)) {
            unsafe {
                let _ = f(priority, c"PiuLinkICE".as_ptr(), c_msg.as_ptr());
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        if is_warn && !msg.starts_with("[ICE_") {
            eprintln!("[ICE_WARN] {msg}");
        } else {
            eprintln!("{msg}");
        }
    }
}

pub(super) fn summarize_candidate_line(line: &str) -> String {
    match unmarshal_candidate(line) {
        Ok(c) => format!(
            "{} {}:{} ({})",
            c.candidate_type(),
            c.address(),
            c.port(),
            c.network_type()
        ),
        Err(_) => "<invalid-candidate>".to_owned(),
    }
}

pub(super) fn summarize_candidates_by_kind(lines: &[String]) -> String {
    let mut counts: BTreeMap<(&'static str, &'static str), usize> = BTreeMap::new();
    for line in lines {
        if let Ok(c) = unmarshal_candidate(line) {
            let net = match c.network_type() {
                NetworkType::Udp4 => "v4",
                NetworkType::Udp6 => "v6",
                _ => "other",
            };
            let kind = match c.candidate_type() {
                CandidateType::Host => "host",
                CandidateType::ServerReflexive => "srflx",
                CandidateType::PeerReflexive => "prflx",
                CandidateType::Relay => "relay",
                CandidateType::Unspecified => "other",
            };
            *counts.entry((net, kind)).or_insert(0) += 1;
        }
    }
    let parts: Vec<String> = counts
        .into_iter()
        .map(|((net, kind), n)| format!("{net}-{kind}:{n}"))
        .collect();
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(",")
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Description {
    pub(super) user: String,
    pub(super) password: String,
    pub(super) candidates: Vec<String>,
    pub(super) fingerprint: String,
    pub(super) proof: String,
}

impl Drop for Description {
    fn drop(&mut self) {
        self.password.zeroize();
        self.proof.zeroize();
    }
}

impl Description {
    pub(super) fn tag(&self, key: &[u8], id: &str, role: &str) -> Vec<u8> {
        let mut body = serde_json::to_vec(&DescriptionBody {
            user: &self.user,
            password: &self.password,
            candidates: &self.candidates,
            fingerprint: &self.fingerprint,
            proof: "",
        })
        .expect("serialized description has only strings and arrays");
        let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
        mac.update(b"piulink-ice-v2|");
        mac.update(id.as_bytes());
        mac.update(b"|");
        mac.update(role.as_bytes());
        mac.update(b"|");
        mac.update(&body);
        body.zeroize();
        mac.finalize().into_bytes().to_vec()
    }

    pub(super) fn validate(&self, key: &[u8], id: &str, peer_role: Role, allow_loopback: bool) -> bool {
        use subtle::ConstantTimeEq;
        let plain_ascii = |s: &str| {
            s.bytes()
                .all(|c| c.is_ascii_graphic() && !matches!(c, b'<' | b'>' | b'&' | b'"' | b'\\'))
        };
        let fp_ok = match peer_role {
            Role::Host => {
                self.fingerprint.len() == 64
                    && self
                        .fingerprint
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            }
            Role::Source => self.fingerprint.is_empty(),
        };
        let min_ufrag = if allow_loopback { 1 } else { 4 };
        let min_pwd = if allow_loopback { 4 } else { 22 };
        if !(min_ufrag..=128).contains(&self.user.len())
            || !(min_pwd..=128).contains(&self.password.len())
            || !plain_ascii(&self.user)
            || !plain_ascii(&self.password)
            || !(1..=MAX_CANDIDATES).contains(&self.candidates.len())
            || self
                .candidates
                .iter()
                .any(|line| line.len() > 240 || !line.split(' ').all(plain_ascii))
            || !fp_ok
        {
            return false;
        }
        let expected = self.tag(key, id, peer_role.as_str());
        URL_SAFE_NO_PAD
            .decode(&self.proof)
            .ok()
            .is_some_and(|actual| bool::from(actual.ct_eq(&expected)))
    }
}

#[derive(Serialize)]
pub(super) struct DescriptionBody<'a> {
    pub(super) user: &'a str,
    pub(super) password: &'a str,
    pub(super) candidates: &'a [String],
    pub(super) fingerprint: &'a str,
    pub(super) proof: &'a str,
}

#[derive(Serialize)]
pub(super) struct Exchange<'a> {
    pub(super) id: &'a str,
    pub(super) info: &'a Description,
}

pub struct Path {
    pub agent: Arc<Agent>,
    pub connection: Arc<dyn Conn + Send + Sync>,
    pub local: SocketAddr,
    pub peer: SocketAddr,
    pub fingerprint: String,
    pub _udp_mux: Option<Arc<UDPMuxDefault>>,
}

pub(super) struct AgentSlot {
    pub(super) agent: Arc<Agent>,
    pub(super) mux: Option<Arc<UDPMuxDefault>>,
    pub(super) gathered: oneshot::Receiver<()>,
    pub(super) expected_v6: Option<bool>,
    pub(super) remote_count: usize,
}

impl AgentSlot {
    pub(super) async fn close(self) {
        if let Some(mux) = self.mux {
            let _ = webrtc_ice::udp_mux::UDPMux::close(mux.as_ref()).await;
        }
        let _ = self.agent.close().await;
    }
}

pub(super) struct SlotConfig {
    pub(super) udp_network: UDPNetwork,
    pub(super) mux: Option<Arc<UDPMuxDefault>>,
    pub(super) urls: Vec<Url>,
    pub(super) network_types: Vec<NetworkType>,
    pub(super) interface_filter: Arc<Option<Box<dyn Fn(&str) -> bool + Send + Sync>>>,
    pub(super) ip_filter: Arc<Option<Box<dyn Fn(IpAddr) -> bool + Send + Sync>>>,
    pub(super) custom_net: Option<Arc<Net>>,
    pub(super) expected_v6: Option<bool>,
}

pub(super) fn generate_ice_token(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut out = String::with_capacity(len);
    let mut rng = rand::thread_rng();
    for _ in 0..len {
        let idx = (rng.next_u32() as usize) % ALPHABET.len();
        out.push(ALPHABET[idx] as char);
    }
    out
}

