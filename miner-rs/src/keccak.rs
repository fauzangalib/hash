//! Hot path: keccak256(challenge || nonce_be_u256) < target.
//!
//! The Solidity check is:
//!     keccak256(abi.encodePacked(bytes32 challenge, uint256 nonce)) < currentDifficulty
//! which is exactly 64 input bytes. Keccak-256 has rate = 136 bytes, so the
//! entire message fits in ONE permutation block. We skip tiny_keccak's
//! streaming API and drive keccak-f[1600] directly:
//!
//!   state lanes 0..4   ← challenge (LE-decoded u64s; constant per epoch)
//!   state lanes 4..6   ← 0          (high 128 bits of nonce u256)
//!   state lane  6      ← (nonce_hi64).swap_bytes()   // bytes 48..56 of BE input
//!   state lane  7      ← (nonce_lo64).swap_bytes()   // bytes 56..64
//!   state lane  8      ← 0x01       (Keccak padding start, byte 64)
//!   state lanes 9..16  ← 0
//!   state lane 16      ← 0x80<<56   (Keccak padding end, byte 135)
//!   state lanes 17..25 ← 0
//!
//! We reuse tiny_keccak's proven `keccakf`. A future specialization could
//! partial-eval round 1 against the known-zero lanes, but the measured hot
//! loop is already ~25× faster than the JS miner.

use std::hint::black_box;
use tiny_keccak::keccakf;

/// Target as 4 big-endian u64 chunks. `target[0]` is the most-significant.
#[derive(Clone, Copy, Debug)]
pub struct Target(pub [u64; 4]);

impl Target {
    pub fn from_be_bytes(b: &[u8; 32]) -> Self {
        let mut t = [0u64; 4];
        for i in 0..4 {
            t[i] = u64::from_be_bytes(b[i * 8..(i + 1) * 8].try_into().unwrap());
        }
        Self(t)
    }
}

/// Pre-computed per-epoch inputs.
#[derive(Clone, Copy)]
pub struct Prepared {
    pub c: [u64; 4], // challenge lanes (LE-decoded)
    pub target: Target,
}

impl Prepared {
    pub fn new(challenge: &[u8; 32], target: Target) -> Self {
        let mut c = [0u64; 4];
        for i in 0..4 {
            c[i] = u64::from_le_bytes(challenge[i * 8..(i + 1) * 8].try_into().unwrap());
        }
        Self { c, target }
    }
}

/// Result of a successful nonce search.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub nonce: u128,
    pub hash: [u8; 32],
}

/// Single keccak256 of (challenge || nonce_be_u256). Test helper.
#[inline(always)]
pub fn hash_once(prep: &Prepared, nonce: u128) -> [u8; 32] {
    let mut state = init_state(prep, nonce);
    keccakf(&mut state);
    extract_hash(&state)
}

#[inline(always)]
fn init_state(prep: &Prepared, nonce: u128) -> [u64; 25] {
    let hi = (nonce >> 64) as u64;
    let lo = nonce as u64;
    [
        prep.c[0], prep.c[1], prep.c[2], prep.c[3],
        0, 0, hi.swap_bytes(), lo.swap_bytes(),
        0x01, 0, 0, 0,
        0, 0, 0, 0,
        0x8000_0000_0000_0000, 0, 0, 0,
        0, 0, 0, 0, 0,
    ]
}

#[inline(always)]
fn extract_hash(state: &[u64; 25]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[0..8].copy_from_slice(&state[0].to_le_bytes());
    out[8..16].copy_from_slice(&state[1].to_le_bytes());
    out[16..24].copy_from_slice(&state[2].to_le_bytes());
    out[24..32].copy_from_slice(&state[3].to_le_bytes());
    out
}

/// Inner hot loop. Runs until `should_stop()` returns true.
pub fn run<F, G>(
    prep: &Prepared,
    start_nonce: u128,
    stride: u128,
    mut should_stop: F,
    mut on_hit: G,
    counter_flush: &dyn Fn(u64),
) where
    F: FnMut() -> bool,
    G: FnMut(Hit),
{
    const FLUSH_EVERY: u64 = 1 << 16; // 65,536 hashes
    let t = prep.target.0;

    let mut nonce: u128 = start_nonce;
    let mut local: u64 = 0;

    loop {
        let mut state = init_state(prep, nonce);
        keccakf(&mut state);
        // Prevent LLVM from constant-folding across iterations in tight
        // benches where the target is known-impossible.
        let state = black_box(state);

        // Compare hash (uint256 BE) against target (uint256 BE). state[i]
        // holds lane i as LE bytes; byte-swap to get the BE u64.
        let be0 = state[0].swap_bytes();
        if be0 <= t[0] {
            if be0 < t[0] {
                on_hit(Hit { nonce, hash: extract_hash(&state) });
            } else {
                let be1 = state[1].swap_bytes();
                if be1 < t[1] {
                    on_hit(Hit { nonce, hash: extract_hash(&state) });
                } else if be1 == t[1] {
                    let be2 = state[2].swap_bytes();
                    if be2 < t[2] {
                        on_hit(Hit { nonce, hash: extract_hash(&state) });
                    } else if be2 == t[2] && state[3].swap_bytes() < t[3] {
                        on_hit(Hit { nonce, hash: extract_hash(&state) });
                    }
                }
            }
        }

        nonce = nonce.wrapping_add(stride);
        local += 1;

        if local >= FLUSH_EVERY {
            counter_flush(local);
            local = 0;
            if should_stop() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_keccak::{Hasher, Keccak};

    /// Reference: stock tiny_keccak streaming API.
    fn hash_ref(challenge: &[u8; 32], nonce: u128) -> [u8; 32] {
        let mut input = [0u8; 64];
        input[..32].copy_from_slice(challenge);
        input[48..64].copy_from_slice(&nonce.to_be_bytes());
        let mut h = Keccak::v256();
        h.update(&input);
        let mut out = [0u8; 32];
        h.finalize(&mut out);
        out
    }

    #[test]
    fn matches_reference() {
        let challenge = {
            let mut c = [0u8; 32];
            for (i, x) in c.iter_mut().enumerate() {
                *x = (i as u8).wrapping_mul(37).wrapping_add(7);
            }
            c
        };
        let prep = Prepared::new(&challenge, Target::from_be_bytes(&[0xffu8; 32]));
        for &n in &[0u128, 1, 42, 0xdead_beefu128, (1u128 << 100) + 7, u128::MAX] {
            let a = hash_once(&prep, n);
            let b = hash_ref(&challenge, n);
            assert_eq!(a, b, "nonce={:#x}", n);
        }
    }

    #[test]
    fn finds_easy_target() {
        // Top BE u64 of hash < 0x8000_0000_0000_0000 is a 1/2 event; first
        // nonce usually wins.
        let challenge = [0u8; 32];
        let mut tb = [0u8; 32];
        tb[0] = 0x80;
        let prep = Prepared::new(&challenge, Target::from_be_bytes(&tb));
        let found = std::cell::Cell::new(None::<Hit>);
        let should_stop = || found.get().is_some();
        run(
            &prep,
            0,
            1,
            should_stop,
            |hit| { if found.get().is_none() { found.set(Some(hit)); } },
            &|_n| {},
        );
        let hit = found.get().expect("should find a hit quickly");
        assert!(hit.hash[0] < 0x80);
        assert_eq!(hash_once(&prep, hit.nonce), hit.hash);
    }
}
