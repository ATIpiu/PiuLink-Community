#![recursion_limit = "256"]

pub mod actions;
pub mod c_abi;
pub mod cli;
#[cfg(target_os = "macos")]
pub mod client_companion;
#[cfg(target_os = "macos")]
pub mod mac_runtime;
pub mod mcp;
#[cfg(target_os = "macos")]
pub mod p2p_rendezvous;
#[cfg(feature = "markup")]
pub mod markup;
pub mod qr;
pub mod remembered_passwords;
pub mod state;

pub use actions::{AppleAppController, DispatchResult};
pub use state::AppleAppState;
