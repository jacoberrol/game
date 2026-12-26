//! The addresses of servers: checks them, and completes what players write.

use game_core::address::is_near;
use tokio_tungstenite::tungstenite::http::Uri;

/// Checks the address of a server. Only this computer and those in a private network can be reached
/// without encryption.
pub fn check_url(text: &str) -> Result<String, String> {
    let uri: Uri = text.parse().map_err(|error| format!("{error}"))?;
    if !matches!(uri.scheme_str(), Some("ws" | "wss")) || uri.host().is_none_or(str::is_empty) {
        return Err("it must look like ws://127.0.0.1:7000/play".to_owned());
    }
    if uri.scheme_str() == Some("ws") && !uri.host().is_some_and(is_near) {
        return Err("others could read along. Use wss:// instead of ws://".to_owned());
    }
    Ok(text.to_owned())
}

/// The URL for an address as players write it, such as `example.com`.
pub fn complete_url(address: &str) -> Result<String, String> {
    let wrong = || "it must be an address such as play.example.com".to_owned();
    let address = address.trim();
    let (scheme, rest) = match address.split_once("://") {
        Some((scheme, rest)) => (scheme.to_lowercase(), rest),
        None => (String::new(), address),
    };
    let uri: Uri = format!("ws://{rest}").parse().map_err(|_| wrong())?;
    let host = uri.host().filter(|host| !host.is_empty());
    let (host, authority) = host.zip(uri.authority()).ok_or_else(wrong)?;
    if uri.port().is_none() && authority.as_str() != host {
        // Something else than a port is there.
        return Err(wrong());
    }
    let (scheme, port) = match (scheme.as_str(), is_near(host), uri.port()) {
        ("ws" | "wss", ..) => (scheme.as_str(), ""),
        ("", false, _) => ("wss", ""),
        ("", true, None) => ("ws", ":7000"),
        ("", true, Some(_)) => ("ws", ""),
        _ => return Err(wrong()),
    };
    let path = uri.path_and_query().map_or("/", |path| path.as_str());
    let path = if path == "/" { "/play" } else { path };
    check_url(&format!("{scheme}://{authority}{port}{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_needs_only_what_players_know() {
        for (address, url) in [
            ("play.example.com", "wss://play.example.com/play"),
            (" example.com:444/ ", "wss://example.com:444/play"),
            ("example.com/other", "wss://example.com/other"),
            ("localhost", "ws://localhost:7000/play"),
            ("127.0.0.1:7100", "ws://127.0.0.1:7100/play"),
            ("192.168.1.5", "ws://192.168.1.5:7000/play"),
            ("[::1]", "ws://[::1]:7000/play"),
            ("8.8.8.8", "wss://8.8.8.8/play"),
            ("WSS://example.com", "wss://example.com/play"),
            ("ws://127.0.0.1:80", "ws://127.0.0.1:80/play"),
            ("LOCALHOST", "ws://LOCALHOST:7000/play"),
            ("wss://example.com/play", "wss://example.com/play"),
        ] {
            assert_eq!(complete_url(address).as_deref(), Ok(url));
        }
        for wrong in [
            "",
            ":7000",
            "my server",
            "https://example.com",
            "192.168.1.5:",
            "192.168.1.5:99999",
            "example.com:99999",
        ] {
            let reason = complete_url(wrong).unwrap_err();
            assert!(reason.contains("such as play.example.com"), "{wrong}");
        }
        let reason = complete_url("ws://example.com").unwrap_err();
        assert!(reason.contains("others could read along"), "{reason}");
    }

    #[test]
    fn addresses_need_a_websocket_scheme_and_a_host() {
        assert!(check_url("ws://127.0.0.1:7000/play").is_ok());
        assert!(check_url("wss://example.com/play").is_ok());
        for wrong in ["", "localhost:7000", "http://example.com/play", "/play"] {
            assert!(check_url(wrong).is_err(), "{wrong}");
        }
    }
}
