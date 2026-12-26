//! Generated network protocol code.

use std::fmt;

include!(concat!(env!("OUT_DIR"), "/game.rs"));

/// Sent in `Hello`. Increase it when a change to `game.proto` breaks older clients, or
/// when client and server would no longer agree on the shapes of blocks.
pub const PROTOCOL_VERSION: u32 = 18;

/// Largest encoded `ClientMessage` in bytes. The server disconnects a player who sends more.
pub const MAX_CLIENT_MESSAGE_SIZE: usize = 64 * 1024;

/// Largest encoded `ServerMessage` in bytes. Leaves room for chunks and textures.
pub const MAX_SERVER_MESSAGE_SIZE: usize = 4 * 1024 * 1024;

/// Most blocks in one `ChangedBlocks`. The server sends more in several messages.
pub const MAX_CHANGED_BLOCKS: usize = 1024;

/// Most estates in one `Estates`. The server sends more in several messages.
pub const MAX_ESTATES: usize = 32;

impl Welcome {
    /// The ID and the text of the file of each item.
    pub fn item_files(&self) -> Vec<(&str, &str)> {
        let files = self.items.iter();
        files.map(|file| (&*file.id, &*file.text)).collect()
    }
}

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
