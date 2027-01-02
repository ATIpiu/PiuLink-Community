use std::{
    cell::UnsafeCell,
    ffi::c_void,
    io, mem,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    ptr,
    sync::{mpsc, Arc, OnceLock},
    thread,
    time::{Duration, Instant},
};
use windows_sys::core::PWSTR;
use windows_sys::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, FreeLibrary, DNS_REQUEST_PENDING},
    NetworkManagement::{
        Dns::{
            DNS_QUERY_REQUEST_VERSION1, DNS_SERVICE_CANCEL, DNS_SERVICE_INSTANCE,
            DNS_SERVICE_REGISTER_REQUEST, IP6_ADDRESS,
        },
        IpHelper::{
            GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
            GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IF_TYPE_SOFTWARE_LOOPBACK,
            IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
        },
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{GetHostNameW, AF_INET, AF_INET6, SOCKADDR_IN, SOCKET_ERROR},
    System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

const SERVICE: &str = "_nvstream._tcp.local";
const REGISTRATION_TIMEOUT: Duration = Duration::from_secs(2);
const DEREGISTRATION_TIMEOUT: Duration = Duration::from_millis(500);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(650);

fn instance_label(name: &str) -> String {
    let mut label = String::new();
    for byte in name.bytes().take(63) {
        match byte {
            b' ' => label.push('-'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' => label.push(char::from(byte)),
            _ => break,
        }
    }
    if label.is_empty() {
        return "PiuLink".into();
    }
    label
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn machine_dns_name() -> String {
    let mut hostname = [0; 256];
    // Startup binds the HTTP listener before starting the DNS-SD worker.
    if unsafe { GetHostNameW(hostname.as_mut_ptr(), hostname.len() as i32) } == SOCKET_ERROR {
        return "PiuLink".into();
    }
    let len = hostname
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(hostname.len());
    String::from_utf16_lossy(&hostname[..len])
}

fn socket_ip(addr: SocketAddr) -> IpAddr {
    match addr.ip() {
        IpAddr::V6(ip) => ip.to_ipv4_mapped().map_or(ip.into(), Into::into),
        ip => ip,
    }
}

/// A wildcard enables all-interface discovery. A concrete bind
/// advertises only the configured address and its Windows interface.
fn publication_address(addr: SocketAddr) -> io::Result<(Option<IpAddr>, u32)> {
    let ip = socket_ip(addr);
    if ip.is_unspecified() {
        return Ok((None, 0));
    }
    let family = if ip.is_ipv4() { AF_INET } else { AF_INET6 };
    let scope = match addr {
        SocketAddr::V6(addr) if ip.is_ipv6() => addr.scope_id(),
        _ => 0,
    };
    let mut indexes = Vec::new();
    for row in crate::windows_addresses::unicast_rows(family)? {
        let row_ip: IpAddr = unsafe {
            match row.Address.si_family {
                AF_INET => {
                    std::net::Ipv4Addr::from(row.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes())
                        .into()
                }
                AF_INET6 => std::net::Ipv6Addr::from(row.Address.Ipv6.sin6_addr.u.Byte).into(),
                _ => continue,
            }
        };
        if row_ip == ip
            && row.InterfaceIndex != 0
            && (scope == 0 || row.InterfaceIndex == scope)
            && !indexes.contains(&row.InterfaceIndex)
        {
            indexes.push(row.InterfaceIndex);
        }
    }
    match indexes.as_slice() {
        [index] => Ok((Some(ip), *index)),
        _ => Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "no unique mDNS interface for the bind address",
        )),
    }
}

fn is_rfc1918_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

fn has_word_token(haystack_lower: &str, token: &str) -> bool {
    haystack_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == token)
}

pub(crate) fn is_virtual_or_vpn_adapter(
    if_type: u32,
    friendly_name: &str,
    description: &str,
    ipv4: Ipv4Addr,
) -> bool {
    if if_type == IF_TYPE_SOFTWARE_LOOPBACK || if_type == IF_TYPE_TUNNEL {
        return true;
    }
    let octets = ipv4.octets();
    if ipv4.is_loopback()
        || ipv4.is_unspecified()
        || ipv4.is_broadcast()
        || ipv4.is_link_local()
        || ipv4.is_multicast()
        // RFC 6598 CGNAT / Tailscale (100.64.0.0/10)
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        // RFC 2544 benchmark / Clash Meta TUN fake-IP subnet (198.18.0.0/15)
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
    {
        return true;
    }

    let combined = format!("{friendly_name} {description}").to_ascii_lowercase();
    if has_word_token(&combined, "tun")
        || has_word_token(&combined, "tap")
        || has_word_token(&combined, "meta")
        || has_word_token(&combined, "wsl")
    {
        return true;
    }
    const VIRTUAL_SUBSTRINGS: &[&str] = &[
        "clash",
        "mihomo",
        "sing-box",
        "nekobox",
        "v2ray",
        "xray",
        "wintun",
        "wireguard",
        "tailscale",
        "zerotier",
        "starvpn",
        "openvpn",
        "anyconnect",
        "fortinet",
        "vpn",
        "tunnel",
        "tap-windows",
        "vethernet",
        "hyper-v",
        "vmware",
        "virtualbox",
        "vbox",
        "virtual adapter",
        "virtual ethernet",
        "virtual network",
        "docker",
        "loopback",
        "radmin",
        "hamachi",
        "npcap",
        "bluetooth",
    ];
    VIRTUAL_SUBSTRINGS.iter().any(|kw| combined.contains(kw))
}

unsafe fn pwstr_to_string(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let len = (0..).find(|&i| unsafe { *ptr.add(i) } == 0).unwrap_or(0);
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// Enumerates active physical LAN IPv4 `(IpAddr, if_index)` publication targets so a wildcard
/// listener (`[::]:48989` / `0.0.0.0:48989`) registers directly on real LAN NICs instead of
/// timing out inside Windows `DnsServiceRegister(InterfaceIndex=0)` across TUN/VPN/WSL virtual NICs.
fn enumerate_physical_lan_targets() -> Vec<(IpAddr, u32)> {
    physical_lan_targets(false, |_, _| true).into_iter().take(4).collect()
}

/// UPnP needs a gateway and must skip non-source aliases *before* deduplication.
pub(crate) fn physical_lan_targets(
    require_gateway: bool,
    eligible: impl Fn(Ipv4Addr, u32) -> bool,
) -> Vec<(IpAddr, u32)> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 32 * 1024;
    let mut buffer: Vec<u8> = vec![0u8; size as usize];
    loop {
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                ptr::null(),
                buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &mut size,
            )
        };
        if rc == ERROR_BUFFER_OVERFLOW {
            if size > 2 * 1024 * 1024 {
                return Vec::new();
            }
            buffer.resize(size as usize, 0);
            continue;
        }
        if rc != ERROR_SUCCESS {
            return Vec::new();
        }
        break;
    }

    #[derive(Clone)]
    struct Candidate {
        ip: Ipv4Addr,
        if_index: u32,
        has_gateway: bool,
        rfc1918: bool,
    }

    let mut candidates = Vec::new();
    let mut cur = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !cur.is_null() {
        let adapter = unsafe { &*cur };
        if adapter.OperStatus == IfOperStatusUp {
            let if_index = unsafe { adapter.Anonymous1.Anonymous.IfIndex };
            if if_index != 0 {
                let friendly = unsafe { pwstr_to_string(adapter.FriendlyName) };
                let desc = unsafe { pwstr_to_string(adapter.Description) };
                let has_gateway = !adapter.FirstGatewayAddress.is_null();
                let mut unicast = adapter.FirstUnicastAddress;
                while !unicast.is_null() {
                    let ua = unsafe { &*unicast };
                    let sa = ua.Address.lpSockaddr;
                    if !sa.is_null() && unsafe { (*sa).sa_family } == AF_INET {
                        let sin = unsafe { &*sa.cast::<SOCKADDR_IN>() };
                        let ipv4 = Ipv4Addr::from(unsafe { sin.sin_addr.S_un.S_addr }.to_ne_bytes());
                        if (!require_gateway || has_gateway)
                            && eligible(ipv4, if_index)
                            && !is_virtual_or_vpn_adapter(adapter.IfType, &friendly, &desc, ipv4)
                            && !candidates.iter().any(|c: &Candidate| c.if_index == if_index)
                        {
                            candidates.push(Candidate {
                                ip: ipv4,
                                if_index,
                                has_gateway,
                                rfc1918: is_rfc1918_ipv4(ipv4),
                            });
                            break;
                        }
                    }
                    unicast = ua.Next;
                }
            }
        }
        cur = adapter.Next;
    }

    candidates.sort_by_key(|c| (!c.has_gateway, !c.rfc1918, c.if_index));
    candidates
        .into_iter()
        .map(|c| (IpAddr::V4(c.ip), c.if_index))
        .collect()
}

fn publication_targets(addr: SocketAddr) -> io::Result<Vec<(Option<IpAddr>, u32)>> {
    if !socket_ip(addr).is_unspecified() {
        return Ok(vec![publication_address(addr)?]);
    }
    let physical = enumerate_physical_lan_targets();
    if physical.is_empty() {
        Ok(vec![publication_address(addr)?])
    } else {
        Ok(physical
            .into_iter()
            .map(|(ip, idx)| (Some(ip), idx))
            .collect())
    }
}

type Submit =
    unsafe extern "system" fn(*const DNS_SERVICE_REGISTER_REQUEST, *mut DNS_SERVICE_CANCEL) -> u32;
type Cancel = unsafe extern "system" fn(*const DNS_SERVICE_CANCEL) -> u32;
type Free = unsafe extern "system" fn(*const DNS_SERVICE_INSTANCE);

#[derive(Clone, Copy)]
struct Api {
    register: Submit,
    deregister: Submit,
    cancel: Cancel,
    free: Free,
}

fn system_api() -> io::Result<Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let library = LoadLibraryExW(
            windows_sys::w!("dnsapi.dll"),
            ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if library.is_null() {
            return None;
        }
        let symbols = (
            GetProcAddress(library, windows_sys::s!("DnsServiceRegister")),
            GetProcAddress(library, windows_sys::s!("DnsServiceDeRegister")),
            GetProcAddress(library, windows_sys::s!("DnsServiceRegisterCancel")),
            GetProcAddress(library, windows_sys::s!("DnsServiceFreeInstance")),
        );
        match symbols {
            (Some(register), Some(deregister), Some(cancel), Some(free)) => {
                // Keep the system library loaded while an async callback can run.
                Some(Api {
                    register: mem::transmute::<_, Submit>(register),
                    deregister: mem::transmute::<_, Submit>(deregister),
                    cancel: mem::transmute::<_, Cancel>(cancel),
                    free: mem::transmute::<_, Free>(free),
                })
            }
            _ => {
                FreeLibrary(library);
                None
            }
        }
    })
    .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "Windows DNS-SD API unavailable"))
}

struct Description {
    raw: DNS_SERVICE_INSTANCE,
    name: Vec<u16>,
    host: Vec<u16>,
    keys: [PWSTR; 1],
    values: [PWSTR; 1],
    v4: u32,
    v6: IP6_ADDRESS,
}

struct OwnedDescription(*mut Description);

unsafe impl Send for OwnedDescription {}

impl Drop for OwnedDescription {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { drop(Box::from_raw(self.0)) };
        }
    }
}

impl Description {
    fn new(name: &str, hostname: &str, port: u16, ip: Option<IpAddr>) -> OwnedDescription {
        let raw_box = Box::into_raw(Box::new(Self {
            raw: DNS_SERVICE_INSTANCE::default(),
            name: wide(&format!("{}.{SERVICE}", instance_label(name))),
            host: wide(&format!("{hostname}.local")),
            keys: [ptr::null_mut()],
            values: [ptr::null_mut()],
            v4: 0,
            v6: IP6_ADDRESS::default(),
        }));
        unsafe {
            let (ip4, ip6) = match ip {
                Some(IpAddr::V4(ip)) => {
                    (*raw_box).v4 = u32::from_ne_bytes(ip.octets());
                    (ptr::addr_of_mut!((*raw_box).v4), ptr::null_mut())
                }
                Some(IpAddr::V6(ip)) => {
                    (*raw_box).v6 = IP6_ADDRESS {
                        IP6Byte: ip.octets(),
                    };
                    (ptr::null_mut(), ptr::addr_of_mut!((*raw_box).v6))
                }
                None => (ptr::null_mut(), ptr::null_mut()),
            };
            (*raw_box).raw = DNS_SERVICE_INSTANCE {
                pszInstanceName: (*raw_box).name.as_mut_ptr(),
                pszHostName: (*raw_box).host.as_mut_ptr(),
                ip4Address: ip4,
                ip6Address: ip6,
                wPort: port,
                // A single empty string makes the Windows TXT record valid on Apple resolvers.
                dwPropertyCount: 1,
                keys: (*raw_box).keys.as_mut_ptr(),
                values: (*raw_box).values.as_mut_ptr(),
                ..Default::default()
            };
        }
        OwnedDescription(raw_box)
    }
}

struct Registered {
    raw: *mut DNS_SERVICE_INSTANCE,
    free: Free,
}

// The SDK transfers ownership of the instance to the completion callback.
// Only the receiver can use it again, or free it.
unsafe impl Send for Registered {}

impl Drop for Registered {
    fn drop(&mut self) {
        unsafe { (self.free)(self.raw) };
    }
}

enum Input {
    New(OwnedDescription),
    Existing(Registered),
}

impl Input {
    fn pointer(&mut self) -> *mut DNS_SERVICE_INSTANCE {
        match self {
            Self::New(description) => unsafe { ptr::addr_of_mut!((*description.0).raw) },
            Self::Existing(instance) => instance.raw,
        }
    }
}

struct Completion {
    status: u32,
    instance: Option<Registered>,
    returned: bool,
}

struct Request {
    _input: Input,
    raw: DNS_SERVICE_REGISTER_REQUEST,
    cancel: UnsafeCell<DNS_SERVICE_CANCEL>,
    completion: mpsc::Sender<Completion>,
    free: Free,
}

// The callback only reads raw.pServiceInstance and sends Completion. The worker
// and Windows may use the cancel handle, which is separate from these fields.
// Heap backing for the request and inputs survives until both parties release it.
unsafe impl Send for Request {}
unsafe impl Sync for Request {}

unsafe extern "system" fn registered(
    status: u32,
    context: *const c_void,
    instance: *const DNS_SERVICE_INSTANCE,
) {
    // A pending API call transfers one strong reference to its one-shot callback.
    let request = unsafe { Arc::from_raw(context.cast::<Request>()) };
    let instance = instance.cast_mut();
    let owned =
        (!instance.is_null() && instance != request.raw.pServiceInstance).then(|| Registered {
            raw: instance,
            free: request.free,
        });
    let _ = request.completion.send(Completion {
        status,
        instance: owned,
        returned: !instance.is_null(),
    });
}

struct Pending {
    request: Arc<Request>,
    completion: mpsc::Receiver<Completion>,
}

fn submit(api: Api, mut input: Input, index: u32) -> io::Result<Pending> {
    let registration = matches!(input, Input::New(_));
    let (sender, completion) = mpsc::channel();
    let instance = input.pointer();
    let request = Arc::new_cyclic(|context| Request {
        _input: input,
        raw: DNS_SERVICE_REGISTER_REQUEST {
            Version: DNS_QUERY_REQUEST_VERSION1,
            InterfaceIndex: index,
            pServiceInstance: instance,
            pRegisterCompletionCallback: Some(registered),
            pQueryContext: (context.as_ptr() as *mut Request).cast(),
            ..Default::default()
        },
        cancel: UnsafeCell::new(DNS_SERVICE_CANCEL::default()),
        completion: sender,
        free: api.free,
    });
    let token = Arc::into_raw(request.clone());
    let status = unsafe {
        if registration {
            (api.register)(&request.raw, request.cancel.get())
        } else {
            (api.deregister)(&request.raw, ptr::null_mut())
        }
    };
    if status != DNS_REQUEST_PENDING as u32 {
        // A synchronous error has no callback. Recover the reference supplied to it.
        unsafe { drop(Arc::from_raw(token)) };
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok(Pending {
        request,
        completion,
    })
}

#[cfg(test)]
fn wait_registration(
    api: Api,
    pending: Pending,
    stop: &mpsc::Receiver<()>,
) -> io::Result<Option<Registered>> {
    let deadline = Instant::now() + REGISTRATION_TIMEOUT;
    loop {
        match pending.completion.recv_timeout(Duration::from_millis(20)) {
            Ok(completion) => {
                if completion.status != 0 {
                    return Err(io::Error::from_raw_os_error(completion.status as i32));
                }
                return completion
                    .instance
                    .map(Some)
                    .ok_or_else(|| io::Error::other("DNS-SD returned no registered instance"));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other(
                    "DNS-SD registration completion was disconnected",
                ));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let stopping = !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty));
        if stopping || Instant::now() >= deadline {
            unsafe { (api.cancel)(pending.request.cancel.get()) };
            // A late callback still owns its reference. If Windows never
            // delivers it, this one request lives until the Host process exits.
            if stopping {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "DNS-SD registration timed out",
            ));
        }
    }
}

fn remove(api: Api, instance: Registered, index: u32) -> io::Result<()> {
    let pending = submit(api, Input::Existing(instance), index)?;
    let completion = pending
        .completion
        .recv_timeout(DEREGISTRATION_TIMEOUT)
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "DNS-SD deregistration timed out"))?;
    if completion.status != 0 {
        return Err(io::Error::from_raw_os_error(completion.status as i32));
    }
    if !completion.returned {
        return Err(io::Error::other("DNS-SD returned no deregistered instance"));
    }
    Ok(())
}

fn wait_registrations(
    api: Api,
    mut pendings: Vec<(Pending, u32)>,
    stop: &mpsc::Receiver<()>,
) -> io::Result<Vec<(Registered, u32)>> {
    let deadline = Instant::now() + REGISTRATION_TIMEOUT;
    let mut registered = Vec::with_capacity(pendings.len());
    let mut last_err: Option<io::Error> = None;

    while !pendings.is_empty() {
        let mut idx = 0;
        while idx < pendings.len() {
            match pendings[idx].0.completion.try_recv() {
                Ok(completion) => {
                    let (_, if_index) = pendings.swap_remove(idx);
                    if completion.status != 0 {
                        last_err = Some(io::Error::from_raw_os_error(completion.status as i32));
                    } else if let Some(inst) = completion.instance {
                        registered.push((inst, if_index));
                    } else {
                        last_err = Some(io::Error::other("DNS-SD returned no registered instance"));
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    pendings.swap_remove(idx);
                    last_err = Some(io::Error::other(
                        "DNS-SD registration completion was disconnected",
                    ));
                }
                Err(mpsc::TryRecvError::Empty) => {
                    idx += 1;
                }
            }
        }
        if pendings.is_empty() {
            break;
        }
        let stopping = !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty));
        if stopping || Instant::now() >= deadline {
            for (pending, _) in pendings {
                unsafe { (api.cancel)(pending.request.cancel.get()) };
            }
            if stopping {
                for (inst, if_index) in registered {
                    let _ = remove(api, inst, if_index);
                }
                return Ok(Vec::new());
            }
            if registered.is_empty() {
                return Err(last_err.unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::TimedOut, "DNS-SD registration timed out")
                }));
            }
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }

    if registered.is_empty() {
        if let Some(err) = last_err {
            return Err(err);
        }
    }
    Ok(registered)
}

pub struct Publisher {
    stop: mpsc::Sender<()>,
    done: mpsc::Receiver<()>,
}

impl Publisher {
    pub fn request_stop(&self) {
        let _ = self.stop.send(());
    }

    pub fn start(name: String, local: SocketAddr) -> io::Result<Option<Self>> {
        if socket_ip(local).is_loopback() {
            return Ok(None);
        }
        let (stop, stopped) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        thread::Builder::new()
            .name("piulink-mdns".into())
            .spawn(move || {
                let result = (|| -> io::Result<()> {
                    let api = system_api()?;
                    let hostname = machine_dns_name();
                    let targets = publication_targets(local)?;
                    let mut pendings = Vec::with_capacity(targets.len());
                    let mut submit_err: Option<io::Error> = None;
                    for (ip, index) in targets {
                        let description = Description::new(&name, &hostname, local.port(), ip);
                        match submit(api, Input::New(description), index) {
                            Ok(pending) => pendings.push((pending, index)),
                            Err(err) => submit_err = Some(err),
                        }
                    }
                    if pendings.is_empty() {
                        return Err(submit_err.unwrap_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::AddrNotAvailable,
                                "no eligible mDNS interface",
                            )
                        }));
                    }
                    let instances = wait_registrations(api, pendings, &stopped)?;
                    if !instances.is_empty() {
                        let _ = stopped.recv();
                        let mut dereg_err: Option<io::Error> = None;
                        for (instance, index) in instances {
                            if let Err(err) = remove(api, instance, index) {
                                dereg_err.get_or_insert(err);
                            }
                        }
                        if let Some(err) = dereg_err {
                            return Err(err);
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    eprintln!("Windows mDNS discovery: {error}");
                }
                let _ = finished.send(());
            })?;
        Ok(Some(Self { stop, done }))
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        // Cancels an in-flight registration or removes a completed one.
        self.request_stop();
        let _ = self.done.recv_timeout(SHUTDOWN_TIMEOUT);
    }
}

#[cfg(test)]
#[path = "tests/mdns_wire.rs"]
mod tests;
