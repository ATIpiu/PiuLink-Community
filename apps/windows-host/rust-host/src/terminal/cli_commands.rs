//! `piulink-host terminal-helper` and `piulink-host terminal-attach` CLI subcommands.

use crate::terminal::conpty::ConPtyProcess;
use crate::terminal::manager::resolve_shell;
use crate::terminal::pipe::{NamedPipeHandle, PipeIo};
use crate::terminal::protocol::{
    decode_resize_payload, encode_exit_payload, encode_pid_payload, encode_resize_payload,
    read_frame, write_frame, FRAME_EXIT, FRAME_INPUT, FRAME_OUTPUT, FRAME_PING, FRAME_PONG,
    FRAME_RESIZE, MAX_FRAME_PAYLOAD_BYTES, PIPE_FRAME_AUTH, PIPE_FRAME_PID,
};
use anyhow::Result;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn get_option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    for i in 0..args.len().saturating_sub(1) {
        if args[i].eq_ignore_ascii_case(name) {
            return Some(args[i + 1].as_str());
        }
    }
    None
}

/// Run elevated ConPTY helper: `piulink-host terminal-helper --pipe <name> --token <hex> [--shell <name>] [--cols N] [--rows M]`.
pub fn run_terminal_helper(args: &[String]) -> Result<u8> {
    let Some(pipe_name) = get_option(args, "--pipe").filter(|s| !s.trim().is_empty()) else {
        eprintln!("terminal-helper requires --pipe and --token.");
        return Ok(64);
    };
    let Some(token) = get_option(args, "--token").filter(|s| !s.trim().is_empty()) else {
        eprintln!("terminal-helper requires --pipe and --token.");
        return Ok(64);
    };
    let shell = get_option(args, "--shell");
    let cols = get_option(args, "--cols")
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(120)
        .clamp(20, 500);
    let rows = get_option(args, "--rows")
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(32)
        .clamp(6, 500);

    let pipe = Arc::new(NamedPipeHandle::connect_client(
        pipe_name,
        Duration::from_secs(10),
    )?);

    {
        let mut io = PipeIo {
            pipe: &pipe,
            read_timeout: None,
        };
        write_frame(&mut io, PIPE_FRAME_AUTH, token.as_bytes())?;
    }

    let (_, command_line) = resolve_shell(shell).map_err(|e| anyhow::anyhow!(e))?;
    let mut conpty = ConPtyProcess::start(&command_line, cols, rows, None)?;
    let pid = conpty.pid();
    let (mut input_writer, mut output_reader) = conpty.take_io();
    let conpty = Arc::new(conpty);

    {
        let mut io = PipeIo {
            pipe: &pipe,
            read_timeout: None,
        };
        write_frame(&mut io, PIPE_FRAME_PID, &encode_pid_payload(pid))?;
    }

    let stop = Arc::new(AtomicBool::new(false));
    let out_pipe = pipe.clone();
    let out_conpty = conpty.clone();
    let out_stop = stop.clone();

    let output_thread = std::thread::Builder::new()
        .name("term-helper-out".to_string())
        .spawn(move || {
            let mut io = PipeIo {
                pipe: &out_pipe,
                read_timeout: None,
            };
            if let Some(mut reader) = output_reader.take() {
                let mut buf = [0u8; 8192];
                while !out_stop.load(Ordering::Acquire) {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if write_frame(&mut io, FRAME_OUTPUT, &buf[..n]).is_err() {
                                break;
                            }
                        }
                    }
                }
            }
            let exit_code = out_conpty
                .wait_exit_timeout(Duration::from_secs(3))
                .unwrap_or(-1);
            let _ = write_frame(&mut io, FRAME_EXIT, &encode_exit_payload(exit_code));
            out_stop.store(true, Ordering::Release);
            out_pipe.close();
        })?;

    let mut in_io = PipeIo {
        pipe: &pipe,
        read_timeout: None,
    };
    while !stop.load(Ordering::Acquire) {
        match read_frame(&mut in_io, MAX_FRAME_PAYLOAD_BYTES) {
            Ok(Some(frame)) => match frame.frame_type {
                FRAME_INPUT => {
                    if !frame.payload.is_empty() {
                        if let Some(writer) = input_writer.as_mut() {
                            if writer.write_all(&frame.payload).is_err() || writer.flush().is_err()
                            {
                                break;
                            }
                        }
                    }
                }
                FRAME_RESIZE => {
                    if let Some((c, r)) = decode_resize_payload(&frame.payload) {
                        conpty.resize(c, r);
                    }
                }
                FRAME_PING => {
                    let _ = write_frame(&mut in_io, FRAME_PONG, &[]);
                }
                _ => {}
            },
            Ok(None) | Err(_) => break,
        }
    }

    stop.store(true, Ordering::Release);
    conpty.terminate();
    let _ = output_thread.join();
    Ok(0)
}

#[cfg(windows)]
mod console_attach {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, SetConsoleMode,
        CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };

    struct ConsoleModeGuard {
        h_in: HANDLE,
        orig_in: Option<u32>,
        h_out: HANDLE,
        orig_out: Option<u32>,
    }

    impl Drop for ConsoleModeGuard {
        fn drop(&mut self) {
            if let Some(mode) = self.orig_in {
                unsafe {
                    let _ = SetConsoleMode(self.h_in, mode);
                }
            }
            if let Some(mode) = self.orig_out {
                unsafe {
                    let _ = SetConsoleMode(self.h_out, mode);
                }
            }
        }
    }

    fn query_console_size(h_out: HANDLE) -> Option<(u16, u16)> {
        if h_out.is_null() || h_out == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        if unsafe { GetConsoleScreenBufferInfo(h_out, &mut info) } == 0 {
            return None;
        }
        let cols = (info.srWindow.Right - info.srWindow.Left + 1).max(0) as u16;
        let rows = (info.srWindow.Bottom - info.srWindow.Top + 1).max(0) as u16;
        if cols > 0 && rows > 0 {
            Some((cols, rows))
        } else {
            None
        }
    }

    /// Run local viewer attach: `piulink-host terminal-attach <id> --pipe <name> --token <hex>`.
    pub fn run_terminal_attach(args: &[String]) -> Result<u8> {
        let Some(pipe_name) = get_option(args, "--pipe").filter(|s| !s.trim().is_empty()) else {
            eprintln!("terminal-attach requires --pipe and --token.");
            return Ok(64);
        };
        let Some(token) = get_option(args, "--token").filter(|s| !s.trim().is_empty()) else {
            eprintln!("terminal-attach requires --pipe and --token.");
            return Ok(64);
        };

        let h_in = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let h_out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };

        let mut orig_in_mode = 0u32;
        let has_in = !h_in.is_null()
            && h_in != INVALID_HANDLE_VALUE
            && unsafe { GetConsoleMode(h_in, &mut orig_in_mode) } != 0;
        let mut orig_out_mode = 0u32;
        let has_out = !h_out.is_null()
            && h_out != INVALID_HANDLE_VALUE
            && unsafe { GetConsoleMode(h_out, &mut orig_out_mode) } != 0;

        let _mode_guard = ConsoleModeGuard {
            h_in,
            orig_in: has_in.then_some(orig_in_mode),
            h_out,
            orig_out: has_out.then_some(orig_out_mode),
        };

        if has_out {
            unsafe {
                let _ = SetConsoleMode(
                    h_out,
                    orig_out_mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
                );
            }
        }
        if has_in {
            let raw_in = (orig_in_mode
                & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT))
                | ENABLE_VIRTUAL_TERMINAL_INPUT;
            unsafe {
                let _ = SetConsoleMode(h_in, raw_in);
            }
        }

        let pipe = Arc::new(NamedPipeHandle::connect_client(
            pipe_name,
            Duration::from_secs(10),
        )?);
        {
            let mut io = PipeIo {
                pipe: &pipe,
                read_timeout: None,
            };
            write_frame(&mut io, PIPE_FRAME_AUTH, token.as_bytes())?;
            if let Some((cols, rows)) = query_console_size(h_out) {
                let _ = write_frame(&mut io, FRAME_RESIZE, &encode_resize_payload(cols, rows));
            }
        }

        let stop = Arc::new(AtomicBool::new(false));

        // Resize watcher thread (250ms poll).
        let resize_pipe = pipe.clone();
        let resize_stop = stop.clone();
        let initial_size = query_console_size(h_out).unwrap_or((0, 0));
        let h_out_raw = h_out as usize;
        let _resize_thread = std::thread::Builder::new()
            .name("term-attach-resize".to_string())
            .spawn(move || {
                let mut last = initial_size;
                let mut io = PipeIo {
                    pipe: &resize_pipe,
                    read_timeout: None,
                };
                while !resize_stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(250));
                    if resize_stop.load(Ordering::Acquire) {
                        break;
                    }
                    if let Some(cur) = query_console_size(h_out_raw as HANDLE) {
                        if cur != last {
                            last = cur;
                            if write_frame(
                                &mut io,
                                FRAME_RESIZE,
                                &encode_resize_payload(cur.0, cur.1),
                            )
                            .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            });

        // Stdin reader thread (blocking ReadFile; exits with process when pipe closes).
        let stdin_pipe = pipe.clone();
        let stdin_stop = stop.clone();
        let h_in_raw = h_in as usize;
        let _stdin_thread = std::thread::Builder::new()
            .name("term-attach-stdin".to_string())
            .spawn(move || {
                let mut buf = [0u8; 1024];
                let mut io = PipeIo {
                    pipe: &stdin_pipe,
                    read_timeout: None,
                };
                while !stdin_stop.load(Ordering::Acquire) {
                    let mut read = 0u32;
                    let ok = unsafe {
                        ReadFile(
                            h_in_raw as HANDLE,
                            buf.as_mut_ptr(),
                            buf.len() as u32,
                            &mut read,
                            null_mut(),
                        )
                    };
                    if ok == 0 || read == 0 {
                        break;
                    }
                    if write_frame(&mut io, FRAME_INPUT, &buf[..read as usize]).is_err() {
                        break;
                    }
                }
                stdin_stop.store(true, Ordering::Release);
                stdin_pipe.close();
            });

        // Main thread: read frames from pipe and write to stdout.
        let mut stdout = std::io::stdout();
        let mut read_io = PipeIo {
            pipe: &pipe,
            read_timeout: None,
        };
        while !stop.load(Ordering::Acquire) {
            match read_frame(&mut read_io, MAX_FRAME_PAYLOAD_BYTES) {
                Ok(Some(frame)) => match frame.frame_type {
                    FRAME_OUTPUT => {
                        if !frame.payload.is_empty() {
                            if stdout.write_all(&frame.payload).is_err() || stdout.flush().is_err()
                            {
                                break;
                            }
                        }
                    }
                    FRAME_PING => {
                        let _ = write_frame(&mut read_io, FRAME_PONG, &[]);
                    }
                    FRAME_EXIT => break,
                    _ => {}
                },
                Ok(None) | Err(_) => break,
            }
        }

        stop.store(true, Ordering::Release);
        pipe.close();
        Ok(0)
    }
}

#[cfg(windows)]
pub use console_attach::run_terminal_attach;

#[cfg(not(windows))]
pub fn run_terminal_attach(_args: &[String]) -> Result<u8> {
    bail!("terminal-attach is only supported on Windows.")
}
