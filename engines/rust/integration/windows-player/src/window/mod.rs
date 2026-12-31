use crate::{
    chrome::{self, Chrome},
    frame_pacing::FramePacer,
    mappings,
    pads::Pads,
    virtual_pad::VirtualPad,
};
use piulink_windows_player::{
    play, AutoBitratePreference, BitrateController, Input, VideoColor, VideoSurface,
};
use std::{
    io,
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
    sync::{atomic::Ordering, mpsc, Arc},
    thread,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::UpdateWindow,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        WindowsAndMessaging::*,
    },
};

mod config;
mod drop_target;
mod hooks;
mod input;
mod layout;
mod local_clipboard;
mod menu;
mod render;
mod state;
mod wndproc;

#[cfg(test)]
use config::{parse_key_map_from_args, Config};
#[cfg(test)]
use input::physical_virtual_key;
#[cfg(test)]
use piulink_client_app::key_mapping::KeyMappingTable;
#[cfg(test)]
use state::{new_state, Picture, PictureFormat, State};
#[cfg(test)]
use std::sync::OnceLock;
#[cfg(test)]
use crate::compact::CompactWindow;
#[cfg(test)]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_CONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL, VK_RSHIFT, VK_SHIFT,
};

use config::Config as PlayerConfig;
use hooks::Hooks;
use layout::{initial_size, letterbox};
use state::{new_state as create_state, Controls, FrameSlot, GpuSlot, Picture as FramePicture};
use wndproc::wndproc;

const NEW_FRAME: u32 = WM_APP + 1;
const SESSION_ENDED: u32 = WM_APP + 2;
const STARTUP_PHASE: u32 = WM_APP + 3;
const DROP_EVENT: u32 = WM_APP + 5;
const SPINNER: usize = 1;
const FINISH_FOR_RECONNECT: usize = 2;
const GUIDE_HIDE: usize = 3;
const AUTO_FIT_DEBOUNCE: usize = 4;
const TOAST_EXPIRE: usize = 5;
const AUTO_FIT_DEBOUNCE_MS: u32 = 300;
const GUIDE_DURATION_MS: u32 = 9000;
const MOUSE_LEAVE: u32 = 0x02a3;

#[link(name = "imm32")]
extern "system" {
    fn ImmAssociateContext(hwnd: HWND, himc: isize) -> isize;
}

fn show_picture(
    window: usize,
    frames: &FrameSlot,
    gpu_surface: &GpuSlot,
    controls: &Arc<Controls>,
    picture: Arc<FramePicture>,
) -> io::Result<()> {
    let size_changed = {
        let mut slot = frames
            .lock()
            .map_err(|_| io::Error::other("Player frame queue unavailable"))?;
        let changed = slot
            .as_ref()
            .is_some_and(|prev| (prev.width, prev.height) != (picture.width, picture.height));
        *slot = Some(picture.clone());
        changed
    };
    let gpu_ready = gpu_surface
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .filter(|handle| !handle.is_failed());
    if let Some(handle) = gpu_ready {
        if size_changed {
            // Defer submission to the UI thread's NEW_FRAME handler so the
            // child-window target size, draw_viewport, and new frame are
            // updated atomically without a transient frame/viewport mismatch.
            unsafe {
                PostMessageW(window as HWND, NEW_FRAME, 0, 0);
            }
        } else {
            let source = (picture.width, picture.height);
            let serial = picture.serial;
            if let Some(gpu) = picture.gpu_frame.clone() {
                handle.submit_gpu_frame(gpu, picture, source, serial);
            } else {
                handle.submit_frame(picture, source, serial);
            }
            if !controls.first_presented.load(Ordering::Acquire) {
                unsafe {
                    PostMessageW(window as HWND, NEW_FRAME, 0, 0);
                }
            }
        }
    } else {
        unsafe {
            PostMessageW(window as HWND, NEW_FRAME, 0, 0);
        }
    }
    Ok(())
}

fn stage_error(stage: &'static str, detail: &str, error: io::Error) -> io::Error {
    let kind = error.kind();
    let os_suffix = error
        .raw_os_error()
        .map(|code| format!(" os_err=0x{:08x}", code as u32))
        .unwrap_or_default();
    if detail.is_empty() {
        io::Error::new(kind, format!("[stage={stage}{os_suffix}] {error}"))
    } else {
        io::Error::new(kind, format!("[stage={stage} {detail}{os_suffix}] {error}"))
    }
}

pub fn run() -> io::Result<()> {
    let mut config = PlayerConfig::read()
        .map_err(|err| stage_error("config_read", "", err))?;
    let name = std::env::var("PIULINK_ENGINE_PIPE").ok().filter(|name| {
        (10..=160).contains(&name.len())
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    });
    let (sender, inbox) = mpsc::channel();
    let cli_key_map = config::parse_key_map_from_args(std::env::args().skip(1));
    let env_key_map = std::env::var("PIULINK_KEY_MAP").ok();
    let key_mapping = match config.resolve_key_map_spec(
        cli_key_map.as_deref(),
        env_key_map.as_deref(),
    ) {
        Some(spec) if spec.eq_ignore_ascii_case("none") => {
            piulink_client_app::key_mapping::KeyMappingTable::new()
        }
        Some(spec) => piulink_client_app::key_mapping::KeyMappingTable::from_spec(&spec),
        None => mappings::load_rules()
            .map(|rules| piulink_client_app::key_mapping::KeyMappingTable::from_rules(&rules))
            .unwrap_or_default(),
    };
    let state = create_state(&config, sender, key_mapping, name.is_some());
    let controls = state.controls.clone();
    let ceiling = controls.bitrate_ceiling as u32;
    let _ole_guard = drop_target::OleGuard::initialize();
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let class_name = wide("PiuLinkRustPlayer");
        let branded_icon = std::env::current_exe()
            .ok()
            .map(|path| {
                let file = path.with_file_name("PiuLink.ico");
                let icon_path: Vec<_> = file.as_os_str().encode_wide().chain([0]).collect();
                LoadImageW(
                    null_mut(),
                    icon_path.as_ptr(),
                    IMAGE_ICON,
                    0,
                    0,
                    LR_LOADFROMFILE | LR_DEFAULTSIZE,
                ) as HICON
            })
            .filter(|icon| !icon.is_null());
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hIcon: branded_icon.unwrap_or_else(|| LoadIconW(null_mut(), IDI_APPLICATION)),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class_name.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(stage_error(
                "register_window_class",
                "",
                io::Error::last_os_error(),
            ));
        }
        let (width, height) = initial_size(config.width, config.height);
        let window_title = config
            .host_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| format!("PiuLink · {name}"))
            .unwrap_or_else(|| "PiuLink 串流".to_string());
        let window = CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name.as_ptr(),
            wide(&window_title).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            return Err(stage_error(
                "create_window",
                &format!("width={width} height={height}"),
                io::Error::last_os_error(),
            ));
        }
        ImmAssociateContext(window, 0);
        let gamepad_input = if config.show_virtual_gamepad {
            VirtualPad::create(window, false).ok().map(|pad| {
                let input = pad.input();
                state.virtual_pad.replace(Some(pad));
                input
            })
        } else {
            None
        };
        state.chrome.replace(Some(std::rc::Rc::new(
            Chrome::new(window).with_host_name(state.host_name.clone()),
        )));
        SetWindowLongPtrW(window, GWLP_USERDATA, (&*state as *const state::State) as isize);
        if let Some(drop_rx) =
            drop_target::register_drop_target(window, DROP_EVENT, state.controls.virtual_file_drag)
        {
            state.drop_receiver.replace(Some(drop_rx));
        }
        Chrome::apply(window);
        start_wait_animation(window);
        ShowWindow(window, SW_SHOWNORMAL);
        UpdateWindow(window);
        state
            .controls
            .focused
            .store(GetForegroundWindow() == window, Ordering::Relaxed);
        let hdr_ready = if config.hdr {
            let frame = letterbox(
                state.viewport(window),
                config.width.clamp(1, 8192) as i32,
                config.height.clamp(1, 8192) as i32,
            );
            let color = if config.enable_yuv444 {
                VideoColor::Hdr10444
            } else {
                VideoColor::Hdr10
            };
            match VideoSurface::new(window, frame, color) {
                Ok(surface) => {
                    surface.set_target_fps(config.fps);
                    state.bind_gpu_surface(window, &surface);
                    state.surface.replace(Some(surface));
                    true
                }
                Err(hdr_err) => {
                    eprintln!(
                        "PiuLink player: HDR surface init failed, falling back to SDR [stage=hdr_surface_init rect={}x{} color={color:?}]: {hdr_err}",
                        frame.right - frame.left,
                        frame.bottom - frame.top
                    );
                    config.hdr = false;
                    let sdr_color = match (config.enable_yuv444, state.full_color_range) {
                        (true, true) => VideoColor::Bt709Full444,
                        (true, false) => VideoColor::Bt709Limited444,
                        (false, true) => VideoColor::Bt709Full,
                        (false, false) => VideoColor::Bt709Limited,
                    };
                    match VideoSurface::new(window, frame, sdr_color) {
                        Ok(sdr_surface) => {
                            sdr_surface.set_target_fps(config.fps);
                            state.bind_gpu_surface(window, &sdr_surface);
                            state.surface.replace(Some(sdr_surface));
                        }
                        Err(sdr_err) => {
                            eprintln!(
                                "PiuLink player: SDR fallback surface init failed [stage=sdr_fallback_surface_init rect={}x{} color={sdr_color:?}]: {sdr_err}",
                                frame.right - frame.left,
                                frame.bottom - frame.top
                            );
                        }
                    }
                    crate::stream_bar::push_hot_apply_toast(
                        "当前显示器未开启 HDR，已自动平滑切换为 SDR 串流",
                    );
                    false
                }
            }
        } else {
            false
        };
        let stop = state.stop.clone();
        let pacer = if config.frame_pacing {
            let frames = state.picture.clone();
            let gpu = state.gpu_surface.clone();
            let pacer_controls = controls.clone();
            let window = window as usize;
            FramePacer::start(config.fps, move |picture| {
                let _ = show_picture(window, &frames, &gpu, &pacer_controls, picture);
            })
            .ok()
        } else {
            None
        };
        let mut hooks = Hooks {
            window: window as usize,
            frames: state.picture.clone(),
            gpu_surface: state.gpu_surface.clone(),
            pacer,
            input: inbox,
            telemetry: None,
            telemetry_name: name,
            telemetry_reconnect: Default::default(),
            first_reported: false,
            last_startup_notice: Instant::now(),
            measured: Instant::now(),
            frame_count: 0,
            controls,
            pads: Pads::new(
                config.multi_controller,
                config.swap_gamepad_face_buttons,
                config.gamepad_deadzone_percent,
            ),
            virtual_pad: gamepad_input,
            background_gamepad: config.background_gamepad,
            mute_on_focus_loss: config.mute_on_focus_loss,
            hdr_ready,
            sequence: 0,
            rate: BitrateController::new_with_preference(
                config.auto_bitrate,
                config.bitrate_kbps,
                ceiling,
                u32::from(config.fps),
                config.hold_quality_on_loss,
                AutoBitratePreference::from_str_loose(&config.auto_bitrate_preference),
            ),
            rate_started: Instant::now(),
            rate_sampled: Instant::now(),
            pending_cursor_hide_resend: false,
        };
        let _ = state.input.send(Input::Extension {
            operation: 0,
            value: 0,
        });
        if state.controls.host_screen_off.load(Ordering::Acquire) {
            let _ = state.input.send(Input::Extension {
                operation: 6,
                value: 1,
            });
        }
        if state.controls.lock_on_disconnect.load(Ordering::Acquire) {
            let _ = state.input.send(Input::Extension {
                operation: 7,
                value: 1,
            });
        }
        state.sync_remote_cursor();
        let worker = thread::spawn(move || {
            let stream_ctx = format!(
                "width={} height={} fps={} hdr={} yuv444={}",
                config.width, config.height, config.fps, config.hdr, config.enable_yuv444
            );
            let result = config
                .setup()
                .map_err(|err| stage_error("stream_setup", &stream_ctx, err))
                .and_then(|request| {
                    play(&request, &stop, &mut hooks)
                        .map_err(|err| stage_error("playback", &stream_ctx, err))
                });
            let detail = match result.as_ref() {
                Ok(()) => 0,
                Err(error) if retryable_error(error) => 1,
                Err(error) if error.kind() == io::ErrorKind::Unsupported && config.enable_yuv444 => {
                    4
                }
                Err(error) if error.kind() == io::ErrorKind::Unsupported => 2,
                Err(_) => 3,
            };
            PostMessageW(hooks.window as HWND, SESSION_ENDED, detail, 0);
            result
        });
        let mut message = MSG::default();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            if !(state.playing.get() && matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN)) {
                TranslateMessage(&message);
            }
            DispatchMessageW(&message);
        }
        state.stop.store(true, Ordering::Release);
        let result = worker
            .join()
            .map_err(|_| io::Error::other("Player worker ended unexpectedly"))?;
        if state.user_closed.get() {
            return Ok(());
        }
        result
    }
}

pub fn retryable(kind: io::ErrorKind) -> bool {
    use io::ErrorKind::*;
    matches!(
        kind,
        TimedOut
            | WouldBlock
            | Interrupted
            | BrokenPipe
            | ConnectionReset
            | ConnectionAborted
            | ConnectionRefused
            | UnexpectedEof
            | NotConnected
            | NetworkDown
            | NetworkUnreachable
            | HostUnreachable
            | AddrNotAvailable
    )
}

pub fn retryable_error(error: &io::Error) -> bool {
    retryable(error.kind())
        || matches!(
            error.raw_os_error(),
            Some(996 | 997 | 10035 | 10036 | 10037)
        )
}

unsafe fn start_wait_animation(window: HWND) {
    if chrome::animations_enabled() {
        SetTimer(window, SPINNER, 100, None);
    }
}

unsafe fn client_area(window: HWND) -> RECT {
    let mut area = RECT::default();
    GetClientRect(window, &mut area);
    area
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod shortcut_tests;
