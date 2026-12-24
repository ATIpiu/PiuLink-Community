use super::*;

pub(super) type ServiceRef = *mut c_void;

unsafe extern "C" {
    pub(super) fn DNSServiceRegister(
        service: *mut ServiceRef,
        flags: u32,
        interface: u32,
        name: *const c_char,
        service_type: *const c_char,
        domain: *const c_char,
        host: *const c_char,
        port: u16,
        txt_length: u16,
        txt: *const c_void,
        callback: Option<
            unsafe extern "C" fn(
                ServiceRef,
                u32,
                i32,
                *const c_char,
                *const c_char,
                *const c_char,
                *mut c_void,
            ),
        >,
        context: *mut c_void,
    ) -> i32;
    pub(super) fn DNSServiceRefSockFD(service: ServiceRef) -> i32;
    pub(super) fn DNSServiceProcessResult(service: ServiceRef) -> i32;
    pub(super) fn DNSServiceRefDeallocate(service: ServiceRef);
}

pub(super) struct Advertisement(ServiceRef);

impl Advertisement {
    pub(super) fn poll_healthy(&self) -> bool {
        let fd = unsafe { DNSServiceRefSockFD(self.0) };
        if fd < 0 {
            return false;
        }
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, 0) };
        if rc < 0 {
            return io::Error::last_os_error().kind() == io::ErrorKind::Interrupted;
        }
        if rc == 0 {
            return true;
        }
        if (pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0 {
            return false;
        }
        if (pfd.revents & libc::POLLIN) != 0 {
            return unsafe { DNSServiceProcessResult(self.0) } == 0;
        }
        true
    }
}

impl Drop for Advertisement {
    fn drop(&mut self) {
        unsafe { DNSServiceRefDeallocate(self.0) }
    }
}

pub(super) fn advertise(bind: HostAddress, name: &str, port: u16) -> Option<Advertisement> {
    // Bonjour advertises on all interfaces. A specific address offers manual
    // connections so discovery cannot advertise a listener on the wrong interface.
    if !bind.ip().is_unspecified() {
        let ip = bind.ip();
        eprintln!(
            "Bonjour/mDNS discovery disabled because host is bound to specific address {ip}."
        );
        return None;
    }
    let mut service = ptr::null_mut();
    let name = CString::new(name).ok()?;
    // No callback is required and the registration belongs to our foreground
    // process, so stopping the Host also closes the mDNS registration.
    let result = unsafe {
        DNSServiceRegister(
            &mut service,
            0,
            0,
            name.as_ptr(),
            c"_nvstream._tcp".as_ptr(),
            c"local.".as_ptr(),
            ptr::null(),
            port.to_be(),
            0,
            ptr::null(),
            None,
            ptr::null_mut(),
        )
    };
    if result != 0 {
        eprintln!("Unable to register local discovery ({result}).");
        return None;
    }
    (!service.is_null()).then_some(Advertisement(service))
}
