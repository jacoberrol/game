//! Which servers are near enough to be reached without encryption.

use std::net::IpAddr;

/// Whether an address belongs to a private network, such as that of a home. The internet does not
/// reach it, but everyone on that network does.
pub fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => address.is_private(),
        IpAddr::V6(address) => address.is_unique_local(),
    }
}

/// Whether what is sent to the host of a URL stays on this computer. Only there can a login go
/// without encryption.
pub fn is_this_computer(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || parse(host).is_some_and(|address| address.is_loopback())
}

/// Whether the host of a URL is this computer or in a private network.
pub fn is_near(host: &str) -> bool {
    is_this_computer(host) || parse(host).is_some_and(is_private)
}

/// The address of a host that is not a name.
fn parse(host: &str) -> Option<IpAddr> {
    host.trim_matches(['[', ']']).parse().ok()
}
