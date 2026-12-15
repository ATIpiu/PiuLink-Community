mod platform_mux;
mod rendezvous;
mod signal;
mod stun_net;
#[cfg(test)]
mod tests;

pub use rendezvous::rendezvous;
pub use signal::{Path, DEFAULT_SERVICE};

#[cfg(windows)]
use platform_mux::{disable_udp_connreset, setup_windows_physical_mux};
use platform_mux::{first_physical_ipv4, usable};
use rendezvous::physical;
#[cfg(test)]
use rendezvous::{create_agent_slot, eligible, exchange_and_connect};
use signal::{
    generate_ice_token, ice_debug_log, summarize_candidate_line, summarize_candidates_by_kind,
    AgentSlot, Description, Exchange, SlotConfig, MAX_CANDIDATES, MAX_SIGNAL_BODY,
    STUN_PROBE_DELAYS_MS,
};
#[cfg(test)]
use stun_net::{parse_stun_binding_response, probe_stun_ipv4};
use stun_net::{
    ensure_bound_interface_net, marshal_srflx_candidate, probe_stun_ipv4_with_delays,
    resolve_ipv4_via_direct_dns, resolve_stun_ipv4, setup_bound_ipv4, setup_bound_ipv6,
    single_ip_net, ResilientUdpSocket,
};
