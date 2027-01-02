use anyhow::{ensure, Context, Result};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{JobObjects::*, Threading::*},
    UI::{
        Shell::{AssocQueryStringW, ASSOCSTR_COMMAND},
        WindowsAndMessaging::*,
    },
};

fn checked(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn wide(s: impl AsRef<OsStr>) -> Result<Vec<u16>> {
    let mut v: Vec<_> = s.as_ref().encode_wide().collect();
    ensure!(!v.contains(&0), "embedded NUL in process configuration");
    v.push(0);
    Ok(v)
}

fn target_and_args(command: &str) -> Result<(&str, &str)> {
    let s = command.trim_start();
    ensure!(!s.is_empty(), "empty application command");
    if let Some(tail) = s.strip_prefix('"') {
        return tail.split_once('"').context("unterminated executable path");
    }
    let end = s.find([' ', '\t']).unwrap_or(s.len());
    Ok(s.split_at(end))
}

fn quote_win32_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

fn is_dangerous_assoc_scheme(scheme: &str) -> bool {
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "javascript"
            | "vbscript"
            | "data"
            | "file"
            | "ms-msdt"
            | "search-ms"
            | "mhtml"
            | "shell"
            | "hcp"
            | "cmd"
    )
}

fn is_shell_or_script_handler(handler_exe: &Path) -> bool {
    let name = handler_exe
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "cmd.exe"
            | "cmd"
            | "powershell.exe"
            | "powershell"
            | "pwsh.exe"
            | "pwsh"
            | "wscript.exe"
            | "wscript"
            | "cscript.exe"
            | "cscript"
            | "mshta.exe"
            | "mshta"
            | "rundll32.exe"
            | "rundll32"
    )
}

fn expand_assoc_template(template: &str, target: &str, args: &str) -> Result<String> {
    ensure!(
        !target.chars().any(|c| c.is_control() || c == '"'),
        "unsafe characters in association target"
    );
    ensure!(
        !args.chars().any(|c| c.is_control() || c == '"'),
        "unsafe characters in association arguments"
    );

    let (handler_raw, _) = target_and_args(template)?;
    ensure!(
        !is_shell_or_script_handler(Path::new(handler_raw)),
        "refusing shell/script interpreter association handler"
    );

    let mut resolved = String::new();
    let mut chars = template.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.peek() {
                Some('1' | 'l' | 'L') => {
                    chars.next();
                    if in_quotes {
                        let trailing_bs = target.chars().rev().take_while(|&ch| ch == '\\').count();
                        resolved.push_str(target);
                        for _ in 0..trailing_bs {
                            resolved.push('\\');
                        }
                    } else {
                        resolved.push_str(&quote_win32_arg(target));
                    }
                    continue;
                }
                Some('*') => {
                    chars.next();
                    let trimmed = args.trim();
                    if !trimmed.is_empty() {
                        if in_quotes {
                            let trailing_bs =
                                trimmed.chars().rev().take_while(|&ch| ch == '\\').count();
                            resolved.push_str(trimmed);
                            for _ in 0..trailing_bs {
                                resolved.push('\\');
                            }
                        } else {
                            for (idx, part) in trimmed.split_whitespace().enumerate() {
                                if idx > 0 {
                                    resolved.push(' ');
                                }
                                resolved.push_str(&quote_win32_arg(part));
                            }
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }
        if c == '"' {
            in_quotes = !in_quotes;
        }
        resolved.push(c);
    }
    Ok(resolved)
}

fn resolve(
    command: &str,
    directory: &Path,
    env: &BTreeMap<String, String>,
) -> Result<(PathBuf, String)> {
    let (target, args) = target_and_args(command)?;
    let path = Path::new(target);
    let scheme = target.split_once("://").map(|(scheme, _)| scheme);
    let extension = path.extension().and_then(OsStr::to_str);
    if scheme.is_some()
        || extension
            .is_some_and(|e| !e.eq_ignore_ascii_case("exe") && !e.eq_ignore_ascii_case("com"))
    {
        if let Some(s) = scheme {
            ensure!(
                !is_dangerous_assoc_scheme(s),
                "refusing dangerous URI scheme association: {s}"
            );
        }
        let association = scheme
            .map(str::to_owned)
            .unwrap_or_else(|| format!(".{}", extension.unwrap()));
        let key = wide(association)?;
        let verb = wide("open")?;
        let mut size = 0;
        unsafe {
            AssocQueryStringW(
                0,
                ASSOCSTR_COMMAND,
                key.as_ptr(),
                verb.as_ptr(),
                null_mut(),
                &mut size,
            )
        };
        ensure!(size > 0, "no registered application handler");
        let mut buffer = vec![0; size as usize];
        ensure!(
            unsafe {
                AssocQueryStringW(
                    0,
                    ASSOCSTR_COMMAND,
                    key.as_ptr(),
                    verb.as_ptr(),
                    buffer.as_mut_ptr(),
                    &mut size,
                )
            } == 0,
            "cannot resolve application handler"
        );
        let template = String::from_utf16(
            &buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len())],
        )?;
        let resolved = expand_assoc_template(&template, target, args)?;
        return executable(&resolved, directory, env);
    }
    executable(command, directory, env)
}

fn executable(
    command: &str,
    directory: &Path,
    env: &BTreeMap<String, String>,
) -> Result<(PathBuf, String)> {
    let (target, _) = target_and_args(command)?;
    let mut target = PathBuf::from(target);
    if target.extension().is_none() {
        target.set_extension("exe");
    }
    let search = env.get("PATH").map(String::as_str).unwrap_or("");
    let exe = std::iter::once(directory.to_owned())
        .chain(std::env::split_paths(search))
        .map(|d| d.join(&target))
        .find(|p| p.is_file())
        .context("configured application executable not found")?;
    Ok((std::path::absolute(exe)?, command.to_owned()))
}

struct Attributes(Vec<usize>);
impl Attributes {
    fn handles(handles: &[HANDLE]) -> io::Result<Self> {
        unsafe {
            let mut bytes = 0;
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes);
            let mut memory = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            let ptr = memory.as_mut_ptr().cast();
            checked(InitializeProcThreadAttributeList(ptr, 1, 0, &mut bytes))?;
            let this = Self(memory);
            checked(UpdateProcThreadAttribute(
                ptr,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null(),
            ))?;
            Ok(this)
        }
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) }
    }
}
fn inheritable(file: &File) -> io::Result<OwnedHandle> {
    unsafe {
        let mut handle = null_mut();
        checked(DuplicateHandle(
            GetCurrentProcess(),
            file.as_raw_handle(),
            GetCurrentProcess(),
            &mut handle,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        ))?;
        Ok(OwnedHandle::from_raw_handle(handle))
    }
}

fn build_windows_environment_block(env: &BTreeMap<String, String>) -> Result<Vec<u16>> {
    let mut sorted = BTreeMap::<String, (String, String)>::new();
    for (key, value) in env {
        // Windows may include per-drive current-directory entries such as =C:.
        if matches!(key.as_bytes(), [b'=', drive, b':'] if drive.is_ascii_alphabetic()) {
            continue;
        }
        ensure!(
            !key.is_empty() && !key.contains('='),
            "invalid environment variable name"
        );
        let upper = key.to_uppercase();
        let replace = sorted
            .get(&upper)
            .is_none_or(|(prev_key, _)| key == &upper || prev_key != &upper);
        if replace {
            sorted.insert(upper, (key.clone(), value.clone()));
        }
    }
    let mut environment = Vec::new();
    for (_, (key, value)) in sorted {
        environment.extend(wide(format!("{key}={value}"))?);
    }
    environment.push(0);
    Ok(environment)
}

const ELEVATION_REQUIRED: &str =
    "此应用需要管理员权限。请在被控电脑上确认权限并以管理员身份启动串流主机后重试。跨权限启动的进程无法随会话可靠关闭。";

pub(super) fn require_launch_privilege(requested: bool) -> Result<()> {
    if !requested {
        return Ok(());
    }
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    let mut raw = null_mut();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0;
    unsafe {
        checked(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw))
            .context("无法检查串流主机权限")?;
        let token = OwnedHandle::from_raw_handle(raw);
        checked(GetTokenInformation(
            token.as_raw_handle(), TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32, &mut returned,
        )).context("无法读取串流主机权限")?;
    }
    ensure!(elevation.TokenIsElevated != 0, ELEVATION_REQUIRED);
    Ok(())
}

fn launch_error(error: io::Error) -> anyhow::Error {
    if error.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED as i32) {
        return anyhow::Error::new(error).context(ELEVATION_REQUIRED);
    }
    error.into()
}

pub struct Process {
    handle: OwnedHandle,
    job: Option<OwnedHandle>,
}
impl Process {
    pub fn spawn(
        command: &str,
        cwd: &str,
        env: &BTreeMap<String, String>,
        log: Option<&File>,
        tracked: bool,
    ) -> Result<Self> {
        let (exe, command) = resolve(command, Path::new(cwd), env)?;
        let directory = if cwd.is_empty() {
            exe.parent().context("missing application directory")?
        } else {
            Path::new(cwd)
        };
        let (exe, mut line, directory) = (wide(exe.as_os_str())?, wide(command)?, wide(directory)?);
        let environment = build_windows_environment_block(env)?;
        let mut startup = STARTUPINFOEXW::default();
        let handles = log
            .map(|f| -> io::Result<_> { Ok([inheritable(&File::open("NUL")?)?, inheritable(f)?]) })
            .transpose()?;
        let raw = handles
            .as_ref()
            .map(|h| [h[0].as_raw_handle(), h[1].as_raw_handle()]);
        let mut attributes = raw.as_ref().map(|h| Attributes::handles(h)).transpose()?;
        if let (Some(raw), Some(a)) = (&raw, &mut attributes) {
            startup.lpAttributeList = a.0.as_mut_ptr().cast();
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = raw[0];
            startup.StartupInfo.hStdOutput = raw[1];
            startup.StartupInfo.hStdError = raw[1];
        }
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        unsafe {
            let job = if tracked {
                let handle = CreateJobObjectW(null(), null());
                if handle.is_null() {
                    return Err(io::Error::last_os_error().into());
                }
                let job = OwnedHandle::from_raw_handle(handle);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                checked(SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    size_of_val(&limits) as u32,
                ))?;
                Some(job)
            } else {
                None
            };
            let mut child = PROCESS_INFORMATION::default();
            checked(CreateProcessW(
                exe.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                i32::from(raw.is_some()),
                CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT
                    | if cfg!(test) { CREATE_NO_WINDOW } else { CREATE_NEW_CONSOLE },
                environment.as_ptr().cast(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut child,
            )).map_err(launch_error)?;
            let process = OwnedHandle::from_raw_handle(child.hProcess);
            let thread = OwnedHandle::from_raw_handle(child.hThread);
            let start = || -> io::Result<()> {
                if let Some(j) = &job {
                    checked(AssignProcessToJobObject(
                        j.as_raw_handle(),
                        process.as_raw_handle(),
                    ))?;
                }
                if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            };
            if let Err(e) = start() {
                TerminateProcess(process.as_raw_handle(), 1);
                return Err(e.into());
            }
            Ok(Self {
                handle: process,
                job,
            })
        }
    }
    pub fn exit_code(&self) -> io::Result<Option<u32>> {
        unsafe {
            match WaitForSingleObject(self.handle.as_raw_handle(), 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    checked(GetExitCodeProcess(self.handle.as_raw_handle(), &mut code))?;
                    Ok(Some(code))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }
    pub fn group_running(&self) -> io::Result<bool> {
        let Some(job) = &self.job else {
            return Ok(false);
        };
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        unsafe {
            checked(QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of_val(&info) as u32,
                null_mut(),
            ))?;
        }
        Ok(info.ActiveProcesses != 0)
    }
    pub fn release_descendants(&self) -> io::Result<()> {
        let Some(job) = &self.job else { return Ok(()) };
        let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        unsafe {
            checked(SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            ))
        }
    }
    pub fn close(&self, timeout: Duration) {
        let Some(job) = &self.job else { return };
        unsafe extern "system" fn close_window(window: HWND, data: LPARAM) -> i32 {
            unsafe {
                let (job, requested) = &mut *(data as *mut (HANDLE, bool));
                let mut id = 0;
                GetWindowThreadProcessId(window, &mut id);
                let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
                if !handle.is_null() {
                    let handle = OwnedHandle::from_raw_handle(handle);
                    let mut belongs = 0;
                    if IsProcessInJob(handle.as_raw_handle(), *job, &mut belongs) != 0
                        && belongs != 0
                    {
                        *requested |= SendNotifyMessageW(window, WM_CLOSE, 0, 0) != 0;
                    }
                }
                1
            }
        }
        if !timeout.is_zero() && self.group_running().unwrap_or(false) {
            let mut request = (job.as_raw_handle(), false);
            unsafe {
                EnumWindows(
                    Some(close_window),
                    (&mut request as *mut (HANDLE, bool)) as isize,
                );
            }
            let deadline = Instant::now() + timeout;
            while request.1 && Instant::now() < deadline && self.group_running().unwrap_or(false) {
                thread::sleep(Duration::from_millis(50));
            }
        }
        unsafe {
            TerminateJobObject(job.as_raw_handle(), 1);
        }
        // The active count can reach zero before the process handle signals.
        // Undo may need files or the working directory held by the application.
        let deadline = Instant::now() + Duration::from_secs(5);
        unsafe {
            WaitForSingleObject(self.handle.as_raw_handle(), 5000);
        }
        while Instant::now() < deadline && self.group_running().unwrap_or(false) {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_process_is_closed_with_its_windows_job() {
        let root = std::env::var("SystemRoot").unwrap();
        let command = format!(r#""{root}\System32\ping.exe" -n 30 127.0.0.1"#);
        let env = std::env::vars().collect();
        let process = Process::spawn(&command, &root, &env, None, true).unwrap();
        assert!(process.group_running().unwrap());
        process.close(Duration::ZERO);
        assert!(!process.group_running().unwrap());
        assert!(process.exit_code().unwrap().is_some());
    }

    #[test]
    fn explicit_elevation_and_manifest_errors_explain_the_local_boundary() {
        require_launch_privilege(false).unwrap();
        if let Err(err) = require_launch_privilege(true) {
            assert_eq!(err.to_string(), ELEVATION_REQUIRED);
        }
        let error = launch_error(io::Error::from_raw_os_error(740));
        assert_eq!(error.to_string(), ELEVATION_REQUIRED);
        assert_ne!(launch_error(io::Error::from_raw_os_error(2)).to_string(), ELEVATION_REQUIRED);
    }

    #[test]
    fn assoc_template_quotes_unquoted_target_and_blocks_shell_handlers() {
        let out = expand_assoc_template(r#"C:\Viewer\app.exe %1"#, r"C:\My Docs\a b.pdf", "").unwrap();
        assert_eq!(out, r#"C:\Viewer\app.exe "C:\My Docs\a b.pdf""#);

        let quoted =
            expand_assoc_template(r#""C:\Viewer\app.exe" "%1""#, r"C:\My Docs\a b.pdf", "").unwrap();
        assert_eq!(quoted, r#""C:\Viewer\app.exe" "C:\My Docs\a b.pdf""#);

        let wildcard_bs = expand_assoc_template(
            r#""C:\Viewer\app.exe" "%*""#,
            "",
            r#"C:\My Docs\"#,
        )
        .unwrap();
        assert_eq!(wildcard_bs, r#""C:\Viewer\app.exe" "C:\My Docs\\""#);

        assert!(expand_assoc_template(
            r#""C:\Viewer\app.exe" "%1""#,
            r#"foo.txt" --inject"#,
            ""
        )
        .is_err());
        assert!(expand_assoc_template(r#"cmd.exe /c "%1""#, "foo.bat", "").is_err());
        assert!(is_dangerous_assoc_scheme("ms-msdt"));
        assert!(!is_dangerous_assoc_scheme("steam"));
    }

    #[test]
    fn env_block_sorts_case_insensitively_and_dedups() {
        let mut env = BTreeMap::new();
        env.insert("=C:".to_string(), "C:\\Temp".to_string());
        env.insert("z_var".to_string(), "1".to_string());
        env.insert("A_VAR".to_string(), "2".to_string());
        env.insert("Path".to_string(), "old".to_string());
        env.insert("PATH".to_string(), "new".to_string());
        let block = build_windows_environment_block(&env).unwrap();
        let text = String::from_utf16_lossy(&block);
        let entries: Vec<&str> = text.split('\0').filter(|s| !s.is_empty()).collect();
        assert_eq!(entries, vec!["A_VAR=2", "PATH=new", "z_var=1"]);
    }
}
