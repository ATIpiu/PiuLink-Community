use crate::{
    auth_dialog::{authorize, confirm_connection, field_text, Choice},
    commands::{
        Action, Answer, Application, Backend, Device, Display, Prompt, Reply, StreamSettings,
    },
    native_files::FileReceiver,
    settings::{self, Appearance, Layout as SettingsLayout, LocalHostSummary},
    window_style::{self as style, Bounds, Brushes, Fonts, FrameClock, Spring},
};
use std::{
    cell::RefCell,
    ffi::c_void,
    path::PathBuf,
    ptr::{null, null_mut},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM,
    },
    Graphics::Gdi::*,
    System::{
        DataExchange::GetClipboardSequenceNumber,
        LibraryLoader::GetModuleHandleW,
        SystemServices::{SS_CENTERIMAGE, SS_ENDELLIPSIS, SS_LEFTNOWORDWRAP},
        Threading::CreateMutexW,
    },
    UI::{
        Controls::{DRAWITEMSTRUCT, EM_SETLIMITTEXT},
        HiDpi::{
            GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        },
        WindowsAndMessaging::*,
    },
};

mod connection_history;
pub(crate) mod files;
mod history;
mod presentation;
pub(crate) mod qr_import;
mod reconfigure;
mod commands;
mod controls;
mod layout;
mod lifecycle;
mod session;

use controls::*;
use layout::*;
#[cfg(test)]
use lifecycle::complete_worker;
pub(super) use controls::wide;
pub use lifecycle::run;
use connection_history::{HistoryRequest, OPEN_CONNECTION_HISTORY};
use history::{AppView, RECENT_DEVICE_COUNT};
use reconfigure::{ActiveStream, PendingReconfigure, StreamDestination, STREAM_SETTINGS_TIMER};
use uuid::Uuid;

const COMPLETE: u32 = WM_APP + 1;
const DEVICES: u16 = 100;
const APPLICATIONS: u16 = 101;
const LOAD: u16 = 102;
const DISCOVER: u16 = 103;
const SAVE: u16 = 104;
const REMOVE: u16 = 105;
const LOAD_APPS: u16 = 107;
const LOAD_DISPLAYS: u16 = 108;
const WAKE: u16 = 109;
const QUIT_REMOTE: u16 = 110;
const STREAM: u16 = 111;
const CANCEL: u16 = 112;
const COMPATIBILITY: u16 = 113;
const FILE_TRANSFER: u16 = 114;
const SAVE_SETTINGS: u16 = 115;
const KEY_MAPPINGS: u16 = 116;
const HOME: u16 = 117;
const SETTINGS: u16 = 118;
const ADD: u16 = 119;
const HOST: u16 = 120;
const SELECTED_APP: u16 = 121;
const EDIT_DEVICE: u16 = 122;
const TITLE: u16 = 124;
const SUBTITLE: u16 = 125;
const STATUS: u16 = 126;
const DEVICES_LABEL: u16 = 127;
const SELECTED_DEVICE: u16 = 128;
const SELECTED_DETAIL: u16 = 129;
const ADVANCED_PROFILE: u16 = 130;
const RESOLUTION_PRESET: u16 = 131;
const FPS_PRESET: u16 = 135;
const RESOLUTION_FIELD: u16 = 139;
const FPS_FIELD: u16 = 140;
const DEVICE_ROUTES: u16 = 141;
const DEVICE_SSH: u16 = 142;
const IMPORT_QR: u16 = 143;
const RECENT_DEVICES_LABEL: u16 = 144;
const RECENT_DEVICE_FIRST: u16 = 145;
const APPS_ALL: u16 = 148;
const APPS_RECENT: u16 = 149;
const CONNECTION_HISTORY: u16 = 150;
const CONNECTION_STATUS: u16 = 151;
const APPS_FAVORITES: u16 = 152;
const APPS_SEARCH: u16 = 153;
const APP_FAVORITE: u16 = 154;
const CONNECTION_HEADING: u16 = 155;
const COPY_LOCAL_INVITE: u16 = 156;
const SHOW_LOCAL_QR: u16 = 157;
const MORE_RESOLUTIONS: u16 = 158;
const FPS_PRESET_EXT: u16 = 160;

const UI_ANIM_TIMER: usize = 2;
const LOCAL_HOST_TIMER: usize = 3;
const COPY_FEEDBACK_TIMER: usize = 4;

const RESOLUTION_PRESETS: [(&str, &str); 4] = [
    ("1080p", "1920x1080"),
    ("2K", "2560x1440"),
    ("2.5K", "2560x1600"),
    ("4K", "3840x2160"),
];
const ALL_RESOLUTION_SPECS: [(&str, &str); 18] = [
    ("1280 × 720  ·  720p (16:9)", "1280x720"),
    ("1366 × 768  ·  WXGA (16:9)", "1366x768"),
    ("1600 × 900  ·  900p (16:9)", "1600x900"),
    ("1920 × 1080  ·  1080p (16:9)", "1920x1080"),
    ("1920 × 1200  ·  WUXGA (16:10)", "1920x1200"),
    ("2048 × 1536  ·  Retina (4:3)", "2048x1536"),
    ("2160 × 1440  ·  2K 平板 (3:2)", "2160x1440"),
    ("2388 × 1668  ·  11\" 平板 (10:7)", "2388x1668"),
    ("2400 × 1080  ·  手机全屏 (20:9)", "2400x1080"),
    ("2560 × 1080  ·  带鱼屏 (21:9)", "2560x1080"),
    ("2560 × 1440  ·  2K QHD (16:9)", "2560x1440"),
    ("2560 × 1600  ·  2.5K (16:10)", "2560x1600"),
    ("2732 × 2048  ·  13\" 平板 (4:3)", "2732x2048"),
    ("2880 × 1800  ·  2.8K (16:10)", "2880x1800"),
    ("3000 × 2000  ·  3K 平板 (3:2)", "3000x2000"),
    ("3408 × 2272  ·  3.4K 平板 (3:2)", "3408x2272"),
    ("3440 × 1440  ·  超宽带鱼屏 (21:9)", "3440x1440"),
    ("3840 × 2160  ·  4K UHD (16:9)", "3840x2160"),
];
const FPS_PRESETS: [&str; 5] = ["60", "90", "120", "144", "165"];
pub(super) const ACTIVATE: u32 = WM_APP + 2;
const OPEN_LOCAL_ACCESS: u32 = WM_APP + 3;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Home,
    Settings,
    Add,
}

fn page_rail_y(page: Page) -> f32 {
    match page {
        Page::Home | Page::Add => 78.0,
        Page::Settings => 121.0,
    }
}

struct Window {
    root: HWND,
    executable: PathBuf,
    computer_name: String,
    controls: Controls,
    fonts: Fonts,
    brushes: Rc<RefCell<Brushes>>,
    appearance: Appearance,
    page: Page,
    rail_pill_y: Spring,
    rail_pill_alpha: Spring,
    anim_clock: FrameClock,
    local_host: LocalHostSummary,
    local_host_polling: bool,
    local_invite_busy: bool,
    copied_feedback: bool,
    editing_device: Option<String>,
    file_receiver: Option<ActiveFileReceiver>,
    saved: Vec<Device>,
    discovered: Vec<Device>,
    visible: Vec<Device>,
    recent_targets: Vec<String>,
    apps: Option<Vec<Application>>,
    app_catalog_host: Option<String>,
    app_rows: Vec<Application>,
    app_view: AppView,
    displays: Vec<Display>,
    display_choice: Option<String>,
    profile_extras: crate::profile_settings::StreamExtras,
    sender: mpsc::Sender<WorkerMessage>,
    receiver: mpsc::Receiver<WorkerMessage>,
    cancel: Option<Arc<AtomicBool>>,
    stream: Option<ActiveStream>,
    connection_banner: bool,
    connection_tick: u8,
    animate_connection: bool,
    reconfigure: Option<PendingReconfigure>,
    history_request: Option<HistoryRequest>,
    history_open: bool,
    closing: bool,
    prompt_open: bool,
}

enum WorkerMessage {
    Completed(Result<Reply, String>),
    DeviceActivity(Device),
    ReconfigureSaved(Result<Reply, String>),
    NeedsInput(Prompt, mpsc::Sender<Answer>),
    Status(String),
    FileStatus(String),
    FileFinished(Result<FileOutcome, String>),
    QrImported(Result<qr_import::Import, &'static str>),
    LocalHostState(crate::settings::LocalHostPoll),
    LocalInviteAction {
        show_qr: bool,
        result: Result<LocalHostSummary, String>,
    },
    LocalApproved(Result<LocalHostSummary, String>),
}

enum FileOutcome {
    Sent,
    Listening(ActiveFileReceiver),
    Cancelled,
}

struct ActiveFileReceiver {
    listener: FileReceiver,
    _route: Option<crate::invite::Route>,
}
