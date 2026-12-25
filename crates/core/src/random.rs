//! Numbers that look random and are the same on every computer.

/// The FNV-1a hash of a text.
pub fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The SplitMix64 random number generator.
pub struct Random(u64);

impl Random {
    /// Always gives the same numbers for a text, and most likely others for another text.
    pub fn from_text(text: &str) -> Self {
        Self(hash(text))
    }

    /// The next number, from 0 to just below 1.
    pub fn fraction(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((bits ^ (bits >> 31)) >> 40) as f32 / (1 << 24) as f32
    }

    /// From `low` to just below `high`.
    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.fraction()
    }

    /// One of the items, all equally likely. There must be at least one.
    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[(self.fraction() * items.len() as f32) as usize]
    }
}
