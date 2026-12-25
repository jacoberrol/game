//! Generated network protocol code.

include!(concat!(env!("OUT_DIR"), "/game.rs"));

/// Sent in `Hello`. Increase it when a change to `game.proto` breaks older clients.
pub const PROTOCOL_VERSION: u32 = 12;

/// Largest encoded `ClientMessage` in bytes. The server disconnects a player who sends more.
pub const MAX_CLIENT_MESSAGE_SIZE: usize = 64 * 1024;

/// Largest encoded `ServerMessage` in bytes. Leaves room for chunks and textures.
pub const MAX_SERVER_MESSAGE_SIZE: usize = 4 * 1024 * 1024;

/// Most blocks in one `ChangedBlocks`. The server sends more in several messages.
pub const MAX_CHANGED_BLOCKS: usize = 1024;
