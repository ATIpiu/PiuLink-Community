#[cfg(not(target_os = "macos"))]
pub(crate) type Query = std::collections::HashMap<String, String>;

#[cfg(not(target_os = "macos"))]
pub(crate) struct DeadlineStream {
    inner: std::net::TcpStream,
    deadline: std::time::Instant,
    max_idle: Option<std::time::Duration>,
}

#[cfg(not(target_os = "macos"))]
impl DeadlineStream {
    pub(crate) fn new(
        inner: std::net::TcpStream,
        deadline: std::time::Instant,
        max_idle: Option<std::time::Duration>,
    ) -> Self {
        Self {
            inner,
            deadline,
            max_idle,
        }
    }

    pub(crate) fn set_deadline(&mut self, deadline: std::time::Instant) {
        self.deadline = deadline;
    }

    pub(crate) fn get_ref(&self) -> &std::net::TcpStream {
        &self.inner
    }

    pub(crate) fn get_mut(&mut self) -> &mut std::net::TcpStream {
        &mut self.inner
    }
}

#[cfg(not(target_os = "macos"))]
impl std::io::Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "connection deadline exceeded",
            ));
        }
        let timeout = match self.max_idle {
            Some(idle) => remaining.min(idle),
            None => remaining,
        };
        self.inner.set_read_timeout(Some(timeout))?;
        self.inner.read(buf)
    }
}

#[cfg(not(target_os = "macos"))]
impl std::io::Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) struct ConnectionGuard {
    active: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(not(target_os = "macos"))]
impl ConnectionGuard {
    pub(crate) fn try_acquire(
        active: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
        max: usize,
    ) -> Option<Self> {
        let mut curr = active.load(std::sync::atomic::Ordering::Acquire);
        loop {
            if curr >= max {
                return None;
            }
            match active.compare_exchange_weak(
                curr,
                curr + 1,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self { active: active.clone() }),
                Err(next) => curr = next,
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn parse_http_content_length(
    headers: &[httparse::Header<'_>],
) -> std::result::Result<Option<usize>, &'static str> {
    let mut content_length: Option<usize> = None;
    for h in headers {
        if h.name.eq_ignore_ascii_case("transfer-encoding") {
            return Err("transfer_encoding_not_supported");
        }
        if h.name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err("duplicate_content_length");
            }
            let val = std::str::from_utf8(h.value)
                .map_err(|_| "invalid_content_length")?
                .trim();
            if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
                return Err("invalid_content_length");
            }
            let parsed = val.parse::<usize>().map_err(|_| "invalid_content_length")?;
            content_length = Some(parsed);
        }
    }
    Ok(content_length)
}
