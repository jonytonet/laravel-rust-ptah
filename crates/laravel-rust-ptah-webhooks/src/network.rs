//! What is an address of the internet, and a resolver that gives no other.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use laravel::http::client::reqwest::dns::{Addrs, Name, Resolve, Resolving};

const RESERVED_V4: [([u8; 4], u32); 14] = [
    ([0, 0, 0, 0], 8),
    ([10, 0, 0, 0], 8),
    ([100, 64, 0, 0], 10),
    ([127, 0, 0, 0], 8),
    ([169, 254, 0, 0], 16),
    ([172, 16, 0, 0], 12),
    ([192, 0, 0, 0], 24),
    ([192, 0, 2, 0], 24),
    ([192, 88, 99, 0], 24),
    ([192, 168, 0, 0], 16),
    ([198, 18, 0, 0], 15),
    ([198, 51, 100, 0], 24),
    ([203, 0, 113, 0], 24),
    ([224, 0, 0, 0], 3),
];

// The internet uses 2000::/3. These parts of it carry an IPv4 address inside, or are not for use.
const RESERVED_V6: [([u16; 2], u32); 4] = [([0x2001, 0], 23), ([0x2001, 0x0db8], 32), ([0x2002, 0], 16), ([0x3fff, 0], 20)];

/// An address of the internet.
pub(crate) fn is_public(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(v4) => {
            let bits = u32::from(v4);
            !RESERVED_V4.iter().any(|(base, length)| (bits ^ u32::from(Ipv4Addr::from(*base))) >> (32 - length) == 0)
        }
        IpAddr::V6(v6) => {
            let bits = u128::from(v6);
            bits >> 125 == 1 && !RESERVED_V6.iter().any(|([a, b], length)| (bits ^ u128::from(Ipv6Addr::new(*a, *b, 0, 0, 0, 0, 0, 0))) >> (128 - length) == 0)
        }
    }
}

/// Resolves only to addresses of the internet. The connection uses what it returned, so a name that
/// changes of address between a check and the connection does not pass.
pub(crate) struct Internet {
    /// Turned on when an address was refused.
    pub refused: Arc<AtomicBool>,
}

impl Resolve for Internet {
    fn resolve(&self, name: Name) -> Resolving {
        let refused = Arc::clone(&self.refused);
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            let public: Vec<SocketAddr> = found.iter().copied().filter(|a| is_public(a.ip())).collect();
            if public.is_empty() && !found.is_empty() {
                refused.store(true, Ordering::Relaxed);
                return Err("the address is in the internal network".into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_the_internet() {
        for (address, want) in [
            ("8.8.8.8", true),
            ("2606:4700::1111", true),
            ("127.0.0.1", false),
            ("10.1.2.3", false),
            ("172.20.0.1", false),
            ("192.168.1.1", false),
            ("169.254.169.254", false),
            ("100.64.0.1", false),
            ("0.0.0.0", false),
            ("224.0.0.1", false),
            ("255.255.255.255", false),
            ("::1", false),
            ("::", false),
            ("fe80::1", false),
            ("fc00::1", false),
            ("::ffff:10.0.0.1", false),
            ("64:ff9b::a00:1", false),
            ("2002:a00:1::", false),
            ("2001::1", false),
        ] {
            assert_eq!(is_public(address.parse().unwrap()), want, "{address}");
        }
    }

    #[tokio::test]
    async fn a_name_of_the_internal_network_is_refused() {
        let refused = Arc::new(AtomicBool::new(false));
        let resolver = Internet { refused: Arc::clone(&refused) };
        assert!(resolver.resolve("localhost".parse().unwrap()).await.is_err());
        assert!(refused.load(Ordering::Relaxed));
    }
}
