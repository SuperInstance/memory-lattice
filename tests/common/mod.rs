#![allow(dead_code)]
//! Shared fixtures: a fixed-seed zero-dependency PRNG, the three-device
//! offline-reconcile scenario, and the join-semilattice law harness.
//!
//! The law harness is the detector the pre-registered kill is stated over:
//! a merge function that does not converge fails at least one law, and the
//! negative-control tests pin that the harness actually catches it.

use memory_lattice::{Edit, HlcWord, MemoryStore};

/// SplitMix64: fixed-seed, zero-dependency, reproducible.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    pub fn digest(&mut self) -> [u8; 32] {
        let mut d = [0u8; 32];
        for chunk in d.chunks_mut(8) {
            chunk.copy_from_slice(&self.next_u64().to_be_bytes());
        }
        d
    }
}

/// The memory keys the seeded scenarios write.
pub const CELL_NAMES: [&str; 4] = [
    "pref-dark-mode",
    "server-home",
    "api-key-rotation",
    "last-seen-host",
];

/// Fixed physical base time for seeded scenarios (ms).
pub const BASE_MILLIS: u64 = 1_700_000_000_000;

/// Apply `n` seeded random edits to `store` as `actor`.
pub fn random_edits(store: &mut MemoryStore, rng: &mut Rng, actor: u32, n: u64) {
    for i in 0..n {
        let name = CELL_NAMES[(rng.next_u64() % CELL_NAMES.len() as u64) as usize];
        let ts = HlcWord::new(BASE_MILLIS + i * 1_000 + rng.below(500), (i % 16) as u32);
        let offset = rng.below(256);
        let len = 1 + rng.below(64);
        let digest = rng.digest();
        let edit = Edit::new(offset, len, digest, actor, i + 1).unwrap();
        store.write(name, ts, edit).unwrap();
    }
}

/// Three devices, edited independently and offline (the reconcile scenario).
#[derive(Clone)]
pub struct Scenario {
    pub a: MemoryStore,
    pub b: MemoryStore,
    pub c: MemoryStore,
}

pub fn scenario(seed: u64) -> Scenario {
    let mut a = MemoryStore::new("laptop");
    let mut b = MemoryStore::new("phone");
    let mut c = MemoryStore::new("home-server");
    let mut rng = Rng::new(seed);
    random_edits(&mut a, &mut rng, 1, 12);
    random_edits(&mut b, &mut rng, 2, 12);
    random_edits(&mut c, &mut rng, 3, 12);
    Scenario { a, b, c }
}

/// A merge function for the law harness.
pub type MergeFn = fn(&mut MemoryStore, &MemoryStore);

/// The real merge, wrapped for the harness.
pub fn real_merge(dst: &mut MemoryStore, src: &MemoryStore) {
    dst.merge(src);
}

/// Commutativity: merge(a, b) and merge(b, a) reach the same state.
pub fn law_commutative(s: &Scenario, f: MergeFn) -> bool {
    let mut ab = s.a.clone();
    f(&mut ab, &s.b);
    let mut ba = s.b.clone();
    f(&mut ba, &s.a);
    ab.to_bytes() == ba.to_bytes()
}

/// Associativity: merge(merge(a, b), c) == merge(a, merge(b, c)).
pub fn law_associative(s: &Scenario, f: MergeFn) -> bool {
    let mut left = s.a.clone();
    f(&mut left, &s.b);
    f(&mut left, &s.c);
    let mut bc = s.b.clone();
    f(&mut bc, &s.c);
    let mut right = s.a.clone();
    f(&mut right, &bc);
    left.to_bytes() == right.to_bytes()
}

/// Idempotence: merge(a, a) == a.
pub fn law_idempotent(s: &Scenario, f: MergeFn) -> bool {
    let mut aa = s.a.clone();
    f(&mut aa, &s.a.clone());
    aa.to_bytes() == s.a.to_bytes()
}

/// All six merge orders of a, b, c reach the same state.
pub fn law_permutations(s: &Scenario, f: MergeFn) -> bool {
    let stores = [&s.a, &s.b, &s.c];
    let orders = [
        [0usize, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut first: Option<Vec<u8>> = None;
    for order in orders {
        let mut acc = MemoryStore::new("reconciler");
        for &i in &order {
            f(&mut acc, stores[i]);
        }
        match &first {
            None => first = Some(acc.to_bytes()),
            Some(prev) => {
                if prev != &acc.to_bytes() {
                    return false;
                }
            }
        }
    }
    true
}
