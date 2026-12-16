//! Minimal POSIX `getifaddrs` shim for `webrtc-util` 0.17 on Unix/OHOS targets
//! where `nix` 0.26 does not support `target_env = "ohos"`.

#[cfg(unix)]
pub mod sys {
    pub mod socket {
        use std::net::Ipv6Addr;
        use std::ptr;

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum AddressFamily {
            Inet,
            Inet6,
            #[cfg(any(
                target_os = "android",
                target_os = "linux",
                target_os = "illumos",
                target_os = "fuchsia",
                target_os = "solaris"
            ))]
            Packet,
            #[cfg(any(
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "ios",
                target_os = "macos",
                target_os = "illumos",
                target_os = "netbsd",
                target_os = "openbsd"
            ))]
            Link,
            Other(i32),
        }

        pub trait SockaddrLike {
            fn family(&self) -> Option<AddressFamily>;
        }

        #[derive(Debug, Clone, Copy)]
        pub struct SockaddrIn(libc::sockaddr_in);

        impl SockaddrIn {
            pub fn ip(&self) -> u32 {
                u32::from_be(self.0.sin_addr.s_addr)
            }

            pub fn port(&self) -> u16 {
                u16::from_be(self.0.sin_port)
            }
        }

        #[derive(Debug, Clone, Copy)]
        pub struct SockaddrIn6(libc::sockaddr_in6);

        impl SockaddrIn6 {
            pub fn ip(&self) -> Ipv6Addr {
                Ipv6Addr::from(self.0.sin6_addr.s6_addr)
            }

            pub fn port(&self) -> u16 {
                u16::from_be(self.0.sin6_port)
            }

            pub fn flowinfo(&self) -> u32 {
                u32::from_be(self.0.sin6_flowinfo)
            }

            pub fn scope_id(&self) -> u32 {
                self.0.sin6_scope_id
            }
        }

        #[derive(Debug, Clone, Copy)]
        pub enum SockaddrStorage {
            V4(SockaddrIn),
            V6(SockaddrIn6),
            #[cfg(any(
                target_os = "android",
                target_os = "linux",
                target_os = "illumos",
                target_os = "fuchsia",
                target_os = "solaris"
            ))]
            Packet,
            #[cfg(any(
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "ios",
                target_os = "macos",
                target_os = "illumos",
                target_os = "netbsd",
                target_os = "openbsd"
            ))]
            Link,
            Other(i32),
        }

        impl SockaddrStorage {
            pub(crate) unsafe fn from_raw(sa: *const libc::sockaddr) -> Option<Self> {
                if sa.is_null() {
                    return None;
                }
                let family = (*sa).sa_family as i32;
                if family == libc::AF_INET {
                    let sin = ptr::read_unaligned(sa as *const libc::sockaddr_in);
                    return Some(SockaddrStorage::V4(SockaddrIn(sin)));
                }
                if family == libc::AF_INET6 {
                    let sin6 = ptr::read_unaligned(sa as *const libc::sockaddr_in6);
                    return Some(SockaddrStorage::V6(SockaddrIn6(sin6)));
                }
                #[cfg(any(
                    target_os = "android",
                    target_os = "linux",
                    target_os = "illumos",
                    target_os = "fuchsia",
                    target_os = "solaris"
                ))]
                if family == libc::AF_PACKET {
                    return Some(SockaddrStorage::Packet);
                }
                #[cfg(any(
                    target_os = "dragonfly",
                    target_os = "freebsd",
                    target_os = "ios",
                    target_os = "macos",
                    target_os = "illumos",
                    target_os = "netbsd",
                    target_os = "openbsd"
                ))]
                if family == libc::AF_LINK {
                    return Some(SockaddrStorage::Link);
                }
                Some(SockaddrStorage::Other(family))
            }

            pub fn as_sockaddr_in(&self) -> Option<&SockaddrIn> {
                match self {
                    SockaddrStorage::V4(v4) => Some(v4),
                    _ => None,
                }
            }

            pub fn as_sockaddr_in6(&self) -> Option<&SockaddrIn6> {
                match self {
                    SockaddrStorage::V6(v6) => Some(v6),
                    _ => None,
                }
            }
        }

        impl SockaddrLike for SockaddrStorage {
            fn family(&self) -> Option<AddressFamily> {
                match self {
                    SockaddrStorage::V4(_) => Some(AddressFamily::Inet),
                    SockaddrStorage::V6(_) => Some(AddressFamily::Inet6),
                    #[cfg(any(
                        target_os = "android",
                        target_os = "linux",
                        target_os = "illumos",
                        target_os = "fuchsia",
                        target_os = "solaris"
                    ))]
                    SockaddrStorage::Packet => Some(AddressFamily::Packet),
                    #[cfg(any(
                        target_os = "dragonfly",
                        target_os = "freebsd",
                        target_os = "ios",
                        target_os = "macos",
                        target_os = "illumos",
                        target_os = "netbsd",
                        target_os = "openbsd"
                    ))]
                    SockaddrStorage::Link => Some(AddressFamily::Link),
                    SockaddrStorage::Other(f) => Some(AddressFamily::Other(*f)),
                }
            }
        }
    }
}

#[cfg(unix)]
pub mod ifaddrs {
    use crate::sys::socket::SockaddrStorage;
    use std::ffi::CStr;
    use std::io;
    use std::ptr;

    #[derive(Debug, Clone)]
    pub struct InterfaceAddress {
        pub interface_name: String,
        pub address: Option<SockaddrStorage>,
        pub netmask: Option<SockaddrStorage>,
        pub broadcast: Option<SockaddrStorage>,
        pub destination: Option<SockaddrStorage>,
    }

    pub fn getifaddrs() -> io::Result<Vec<InterfaceAddress>> {
        let mut head: *mut libc::ifaddrs = ptr::null_mut();
        if unsafe { libc::getifaddrs(&mut head) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut out = Vec::new();
        let mut cur = head;
        while !cur.is_null() {
            let ifa = unsafe { &*cur };
            let interface_name = if ifa.ifa_name.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(ifa.ifa_name) }
                    .to_string_lossy()
                    .into_owned()
            };
            let address = unsafe { SockaddrStorage::from_raw(ifa.ifa_addr) };
            let netmask = unsafe { SockaddrStorage::from_raw(ifa.ifa_netmask) };

            #[cfg(any(target_os = "linux", target_os = "android"))]
            let peer_ptr = ifa.ifa_ifu;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let peer_ptr = ifa.ifa_dstaddr;

            let flags = ifa.ifa_flags as i32;
            let broadcast = if (flags & libc::IFF_BROADCAST) != 0 {
                unsafe { SockaddrStorage::from_raw(peer_ptr) }
            } else {
                None
            };
            let destination = if (flags & libc::IFF_POINTOPOINT) != 0 {
                unsafe { SockaddrStorage::from_raw(peer_ptr) }
            } else {
                None
            };

            out.push(InterfaceAddress {
                interface_name,
                address,
                netmask,
                broadcast,
                destination,
            });
            cur = ifa.ifa_next;
        }
        unsafe { libc::freeifaddrs(head) };
        Ok(out)
    }
}
