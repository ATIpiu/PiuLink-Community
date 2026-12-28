mod conn;
mod frame;
mod loop_runner;
mod rendezvous;
mod strategies;
#[cfg(test)]
mod tests;

pub(crate) use conn::PunchedConn;
pub use conn::{Path, RendezvousOutcome};
pub use frame::{MAGIC_BYTE, PUNCH_FRAME_LEN, PUNCH_MAGIC};
pub use rendezvous::{
    rendezvous_v3, rendezvous_v3_with_deps, rendezvous_v3_with_gateway, PunchOptions,
};
pub use strategies::stratified_random_ports;

use conn::{IncomingPacket, SocketPool};
use frame::{FrameKind, PunchCrypto, PunchFrame};
use loop_runner::run_punch_loop;
use rendezvous::{path_bonus, PunchTelemetry, WinResult, WonCandidate};
use strategies::{
    all_v4_srflx, birthday_params, compute_dual_predict_target_for_pools, compute_start_after,
    dual_predict_socket_count, has_plausible_lan, is_hard_birthday_side, is_plausible_lan_target,
    launch_birthday_side, launch_birthday_side_with_opts, launch_cone_predict_sweep,
    launch_dual_predict_side, launch_sym_easy_side, refresh_for_kind,
};
