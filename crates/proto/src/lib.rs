//! Generated network protocol code.

use std::fmt;
use std::net::IpAddr;

include!(concat!(env!("OUT_DIR"), "/game.rs"));

/// Sent in `Hello`. Increase it when a change to `game.proto` breaks older clients.
pub const PROTOCOL_VERSION: u32 = 14;

/// Largest encoded `ClientMessage` in bytes. The server disconnects a player who sends more.
pub const MAX_CLIENT_MESSAGE_SIZE: usize = 64 * 1024;

/// Largest encoded `ServerMessage` in bytes. Leaves room for chunks and textures.
pub const MAX_SERVER_MESSAGE_SIZE: usize = 4 * 1024 * 1024;

/// Most blocks in one `ChangedBlocks`. The server sends more in several messages.
pub const MAX_CHANGED_BLOCKS: usize = 1024;

/// Leaves out the invite code and the token.
impl fmt::Debug for Hello {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Hello")
            .field("protocol_version", &self.protocol_version)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Leaves out the token, and the long rest.
impl fmt::Debug for Welcome {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Welcome")
            .field("player_id", &self.player_id)
            .finish_non_exhaustive()
    }
}

/// Whether an address belongs to a private network, such as that of a home. The internet does not
/// reach it, but everyone on that network does.
pub fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => address.is_private(),
        IpAddr::V6(address) => address.is_unique_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_shown_without_their_secrets() {
        let hello = client_message::Message::Hello(Hello {
            name: "Ann".to_owned(),
            invite_code: "SECRET".to_owned(),
            token: "SECRET".to_owned(),
            ..Hello::default()
        });
        let welcome = server_message::Message::Welcome(Welcome {
            token: "SECRET".to_owned(),
            ..Welcome::default()
        });
        let shown = format!("{hello:?} {welcome:?}");
        assert!(
            shown.contains("Ann") && !shown.contains("SECRET"),
            "{shown}"
        );
    }
}
