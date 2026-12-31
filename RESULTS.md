# memory-lattice 0.1.0 — Stage 1 RESULTS

Offline-first CRDT agent memory: named memory cells that auto-resolve
conflicts across devices with receipted merges. No cloud account. Stage 1:
`MemoryCell`, `MemoryStore`, the cell-by-cell CRDT merge, merge receipting,
the convergence laws, and the soundness gates. `publish = false`.

Name: `memory-lattice` re-verified FREE at build time — crates.io returns 404
for `/api/v1/crates/memory-lattice`.

## Composition (not duplication)

- `weight-lattice 0.1.1` (by version): the join cells. A `MemoryCell` is a
  product lattice over three of them: `ActorCounts` (the per-actor Or-set of
  observations — per-lane max, never a sum), `LwwCell<[u8; 32]>` (the
  last-writer-wins content register, total order `(ts, actor, digest)`), and
  `HlcWord` (the logical clock). The lattice code is theirs; this crate
  composes it.
- `tensor-region-merge 0.1.1` (by version): the `Lane` of region edits and
  `merge(base, ours, theirs)` for deterministic conflict provenance. The
  merge is a pure function of the union of the lanes, so both merge
  directions report identical conflicts.
- `receipt-ledger 0.1.0` (by version): every merge pushes one receipt onto
  the store's `Ledger` — hash-chained, tamper-localized, replayable. Digests
  are `receipt_ledger::payload_sha256` (honest-core SHA-256); nothing is
  re-implemented.
- Zero third-party dependencies. `Cargo.lock` holds exactly five packages:
  memory-lattice + the three above + their transitive `honest-core 0.1.2`
  and `weight-journal 0.1.2` (all ours).

## The bare-lattice mapping decision (MSRV conflict, documented)

The stage brief listed `bare-lattice` (newest) as a consumed crate. It is
deliberately NOT a dependency — the MSRV 1.70 gate forbids it, and the house
rule for that case is map-without-depending (the precedent receipt-ledger
set by mapping `verdict-log` out). Evidence, measured:

1. crates.io: bare-lattice versions are `0.1.0, 0.2.0, 0.2.1, 0.2.2, 0.2.3`;
   newest `0.2.3` declares `rust-version = "1.79"`.
2. `cargo +1.70.0 check` with bare-lattice 0.2.3:
   `error: package bare-lattice v0.2.3 cannot be built because it requires
   rustc 1.79 or newer, while the currently active rustc version is 1.70.0`.
3. bare-lattice 0.1.0 declares no rust-version, but rustc 1.70 rejects its
   source: inline-const array expressions (`words: [const { AtomicU32::new(0) };
   WORDS]`, stabilized in 1.79) fail with E0658.

So no published bare-lattice version builds under MSRV 1.70. The join-cell
role is mapped onto `weight-lattice 0.1.1` — the same `JoinSemilattice`
discipline (idempotent/commutative/associative joins, `Delta`, changed flags)
at MSRV 1.70. Remap plan for stage 2: if the MSRV moves to 1.79, bare-lattice
0.2.3 slots in for the fixed-width owner cells (`OrCell`/`MaxCell`/`GSet`);
the trait shape is identical.

## [measured] Test counts

`cargo test` (stable 1.99.1): **57 passed, 0 failed, 1 ignored** —
17 unit (cell 6, encoding 5, receipt 2, store 4) + 6 laws + 7 conflicts +
7 receipts + 4 replay + 3 golden (+1 ignored printer) + 11 negative +
2 doctests (lib example + README example).

`cargo +1.70.0 test`: **57 passed, 0 failed, 1 ignored** (Cargo.lock moved
aside for the run, restored byte-identical afterwards; sha256
`a1e16d70d7ffe6b6a38e97b39d649dbfee8d633a42938b79aefe74445e61b24d` before and
after).

## [measured] ACI convergence evidence (the pre-registered kill gate)

5 fixed seeds (SplitMix64, zero-dependency PRNG), 3 devices × 12 seeded
random edits each (4 memory keys, overlapping region space):

- commutativity `merge(a,b) == merge(b,a)` on canonical bytes: 5/5 seeds;
- associativity `merge(merge(a,b),c) == merge(a,merge(b,c))`: 5/5 seeds;
- idempotence `merge(a,a) == a`: 5/5 seeds;
- all six merge orders of a,b,c converge: 5/5 seeds;
- offline reconcile (two independently edited stores, either merge order):
  same post-digest;
- re-merge of a converged store: `changed` empty, pre == post digest.

Kill status: **not triggered** — the merge converges commutatively,
associatively and idempotently, and every merge is receipted.

## [measured] Golden pins

Golden scenario: seed `0x6D46_5F00_1234_5678`, three devices, fixed merge
order (a←b, then ←c):

- **merged store digest**: `200dd72ed8f5488ae7c51fac290e18687c956368108e8f9feb18ebbbb15f7c9d`
- **ledger root**: `b3deea9e965903f674633d9904de582d392d2fdd206297013575eeb0cb9be06a`
- clock `1782579211886657547`, encoding 2796 bytes, 4 cells, 2 merge
  receipts (both `memory-merge-conflicted` — the seeded scenario conflicts).

Pinned in `tests/golden.rs`; any behavioral change breaks the build.

## [measured] Merge-receipt result

- Every `merge` pushes exactly one receipt: actor = device label, action kind
  `memory-merge` (clean) or `memory-merge-conflicted`, verdict `Accept` (the
  merge converged; conflicts are provenance, not failure), logical time =
  the merged clock word.
- The payload is the canonical merge record `MLMRGE1`: pre/post store
  digests, merged clock, the changed cell names, and — per conflicted cell —
  the full tensor-region-merge `Summary` bytes (applied regions + conflicts
  with actor/seq provenance). `payload_sha256(record) == receipt.payload_digest`
  is asserted.
- Ledger verification: `verify(None)` reports `Outcome::Unanchored` (honest,
  never a plain OK); `verify(Some(&anchor))` reports `Outcome::Anchored`.
- Tamper localization: tampering the middle record's payload digest of a
  3-receipt ledger fails at `VerifyFault::Record { index: 1 }` — exact.
- Store-bytes tamper: exhaustive single-bit campaign over the merged store's
  canonical encoding — **1980 bytes × 8 bits = 15,840 flips, 0 missed**
  (every flip is either refused by the decoder with a typed error or yields
  a different store digest).
- Replay: the same fixed-seed scenario run twice gives byte-identical store
  encodings and byte-identical ledgers; `replay_checked` reproduces the chain;
  a tampered event sequence is caught (`ReplayError`).

Sample rendered receipt line (golden scenario):

```text
#0 laptop did memory-merge-conflicted: accepted; at logical-time 27200000179904:11; payload digest 5dfbcfd7…; chain head 61e58b8e…
```

## [measured] Negative controls

- `keep_self` (a "sync" that never joins): fails commutativity — caught by
  the same harness that passes the real merge on the same scenarios; it
  passes associativity/idempotence/permutations trivially, and that exact
  failure profile is pinned, so a harness that silently stops checking a law
  is itself caught.
- `take_theirs` (destructive overwrite): fails commutativity — caught.
- Encoding negatives, all refused with typed errors: bad magic, bad version,
  short input, trailing bytes, non-canonical cell names, duplicate cell
  names, non-canonical observation actors, non-canonical lane edits,
  degenerate (zero-length) lane edits. A canonical hand-built image decodes
  and re-encodes byte-identically (the hand encoder and the crate agree).

## Gates

- `cargo test` stable: 57 passed, 0 failed.
- `cargo +1.70.0 test`: 57 passed, 0 failed; lock aside/restore
  byte-identical (sha256 above).
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo fmt --check`: clean.
- `#![forbid(unsafe_code)]`; MSRV 1.70 (`rust-version = "1.70"`); zero
  third-party deps beyond our crates; `publish = false`; LICENSE-MIT +
  LICENSE-APACHE present.

## Honest notes

- `Receipt::timestamp_logical` carries the weight-lattice `HlcWord` raw word;
  receipt-ledger renders it through the weight-journal Hlc lens (48-bit ms <<
  16 | counter). The value is preserved exactly under max-join; only the
  rendering interpretation differs.
- The device label is receipt-side identity, not state: it is not in the
  canonical encoding, so two stores with equal cells + clock share a digest.
- Merge receipts are directional (pre/post digests differ by direction);
  the convergence laws are stated over the post-merge store state, which is
  direction-independent.
- `HlcWord`'s millisecond field wraps after ~557 years and has no epoch of
  its own (inherited from weight-lattice 0.1.1, documented there).

## Stage 2 needs

1. **Deletion / tombstones**: no delete in a pure join. Either map in
   bare-lattice 0.2's `OrSet` (2P remove-wins, needs MSRV 1.79) or design a
   tombstone cell at MSRV 1.70 — and hand erasure proofs to the forget-cert
   lane rather than reinventing them.
2. **Delta/gossip transport**: weight-lattice `Delta` (and bare-lattice's
   frame codec if remapped) for send-only-what-the-peer-lacks sync; csfl-sync
   composition per the seed synthesis.
3. **Anchor distribution**: stores verify unanchored today; stage 2 should
   carry the ledger anchor out of band (or chain it into a family root) so
   `Outcome::Anchored` is the normal path.
4. **Scale-up**: property harness to 10k random scenarios (the
   tensor-region-merge scale) and a cross-run golden corpus.
5. **Hlc epoch policy** and the timestamp rendering unification.
6. **Polyglot-conformance hook**: the canonical `MLAT` encoding is the
   byte-exact identity candidate for the cross-substrate determinism lane.
