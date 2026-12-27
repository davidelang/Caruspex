//! Seed derivation and the pseudo-random generator of vehicle packs.
//!
//! The rules are fixed so the Rust engine and the browser mock produce the
//! same numbers for the same seed: FNV-1a 64-bit over UTF-8, and SplitMix64
//! as mixer and generator. Rust's DefaultHasher is not used because it is
//! not guaranteed to stay the same across releases.

/// FNV-1a 64-bit over the UTF-8 bytes of `text`.
pub fn fnv1a64(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in text.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// One SplitMix64 step: advances `state` and returns the mixed value.
pub fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Mixes a seed with a name, so every signal and event gets its own stream.
pub fn derive(seed: u64, namespace: &str, name: &str, position: usize) -> u64 {
    let mut state = seed ^ fnv1a64(namespace);
    let mixed = splitmix64(&mut state);
    let mut state = mixed ^ fnv1a64(name);
    let mixed = splitmix64(&mut state);
    let mut state = mixed ^ (position as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    splitmix64(&mut state)
}

/// A stream of pseudo-random numbers.
#[derive(Clone, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        splitmix64(&mut self.state)
    }

    /// Uniform in [0, 1).
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in [-1, 1).
    pub fn next_signed(&mut self) -> f64 {
        self.next_f64() * 2.0 - 1.0
    }
}

/// A value in [0, 1) that depends only on the stream and a counter, so a
/// signal read twice at the same counter gives the same number.
pub fn unit_at(seed: u64, counter: u64) -> f64 {
    let mut state = seed ^ counter.wrapping_mul(0xD1B5_4A32_D192_ED03);
    splitmix64(&mut state);
    (splitmix64(&mut state) >> 11) as f64 / (1u64 << 53) as f64
}

/// A new 64-bit seed from the operating system, for "random" runs.
pub fn os_seed() -> u64 {
    let mut bytes = [0u8; 8];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        if file.read_exact(&mut bytes).is_ok() {
            return u64::from_le_bytes(bytes);
        }
    }
    // Fallback when /dev/urandom is not available: mix time and an address.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let addr = &bytes as *const _ as u64;
    let mut state = now ^ addr;
    splitmix64(&mut state)
}
