mod actions;
mod ai_drawer;
mod app;
mod app_events;
mod home;
mod host_overview;
mod modals_connection;
mod modals_info;
mod modals_routes_auth;
mod modals_session;
mod settings_client;
mod settings_client_stream;
mod settings_host;
mod settings_host_tabs;
mod state;
mod types;
mod v66_css;
mod window;

#[cfg(test)]
mod tests_cockpit;
#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_helpers;

#[cfg(test)]
use actions::*;
#[cfg(test)]
use home::*;
#[cfg(test)]
use host_overview::*;
#[cfg(test)]
use modals_connection::*;
#[cfg(test)]
use modals_info::*;
#[cfg(test)]
use modals_session::*;
#[cfg(test)]
use settings_host::*;
#[cfg(test)]
use state::*;
#[cfg(test)]
use types::*;
#[cfg(test)]
use window::*;

#[cfg(test)]
use std::collections::BTreeSet;
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
#[cfg(test)]
use dioxus::prelude::*;
#[cfg(test)]
use tokio::sync::mpsc as tokio_mpsc;
#[cfg(test)]
use uuid::Uuid;
#[cfg(test)]
use zeroize::Zeroizing;
#[cfg(test)]
use crate::commands::{Application, Device, Display, Prompt, Reply, StreamSettings};
#[cfg(test)]
use crate::matte_theme::NavDirection;
#[cfg(test)]
use crate::settings::{self, AuthorizedDeviceSummary, LocalHostSummary};
#[cfg(test)]
use crate::stream::{ReconfigureControl, RecoveryPeer};

pub use window::run_matte_window;
