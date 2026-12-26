//! The Pi's own addresses, and which callers may talk to it.

use std::net::{IpAddr, Ipv4Addr};

/// Only machines on a home network: private and link-local addresses, and the Pi itself.
pub fn local_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local(),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => local_peer(IpAddr::V4(v4)),
            None => a.is_loopback() || (a.segments()[0] & 0xffc0) == 0xfe80 || (a.segments()[0] & 0xfe00) == 0xfc00,
        },
    }
}

/// IPv4 addresses of the network adapters, without the loopback one.
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list that is only read here and freed once.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut at = list;
        while !at.is_null() {
            let a = (*at).ifa_addr;
            let up = (*at).ifa_flags & libc::IFF_UP as libc::c_uint != 0;
            if up && !a.is_null() && i32::from((*a).sa_family) == libc::AF_INET {
                let s = &*a.cast::<libc::sockaddr_in>();
                let ip = Ipv4Addr::from(u32::from_be(s.sin_addr.s_addr));
                if !ip.is_loopback() {
                    out.push(ip);
                }
            }
            at = (*at).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out
}

/// `n` random bytes from the kernel.
pub fn random(n: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut b = vec![0; n];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_home_networks() {
        for ok in [
            "192.168.1.7",
            "10.0.0.2",
            "172.20.1.1",
            "127.0.0.1",
            "169.254.3.4",
            "::1",
            "fe80::1",
            "::ffff:192.168.0.2",
        ] {
            assert!(local_peer(ok.parse().unwrap()), "{ok}");
        }
        for no in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "2001:db8::1", "::ffff:1.1.1.1"] {
            assert!(!local_peer(no.parse().unwrap()), "{no}");
        }
    }
}
