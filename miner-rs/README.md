# hash256 Rust CLI miner

Native keccak256 miner for [hash256.fun](https://hash256.fun) — same wallet & contract as the browser miner and the [Node.js CLI miner](../miner), but **~25-100× faster** per CPU core.

> ⚠️ Submits real transactions to Ethereum mainnet. Every hit costs gas. Use a **fresh wallet**, not your main one. Read the code before running.

## Why this over the Node.js miner

| miner | per-core rate (typical) |
|---|---|
| browser WASM | ~0.3–1 MH/s |
| Node.js (`hash/miner`) | ~0.1–0.3 MH/s |
| **this crate (Rust)** | **~2.5–5 MH/s** |

Measured in the sandbox (8× vCPU): **~11 MH/s aggregate, 2.8 MH/s single-thread**.

Sources of speedup vs JS:
- `tiny_keccak::keccakf` unrolled permutation, native u64 rotates
- Single-block hashing: we skip padding/update overhead (input is always 64 B; rate is 136 B)
- Direct u64-lane state construction from challenge and nonce
- Lane-0 BE u64 early-exit on the target compare (~99.999% of iterations)
- Fat LTO, single codegen unit, `panic = "abort"`, stripped

## Install & run

### Prereq: Rust
If you don't have it:
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

Windows: install from [rustup.rs](https://rustup.rs/).

### Build

```bash
git clone https://github.com/fauzangalib/hash
cd hash/miner-rs
cargo build --release
```

The binary lands at `./target/release/hash-miner`.

### Configure

Copy the example env and fill in:
```bash
cp .env.example .env
# edit .env
```

Minimal `.env`:
```
RPC_URL=https://ethereum-rpc.publicnode.com
PRIVATE_KEY=0x<your-64-hex-char-key>
```

### Run

```bash
./target/release/hash-miner
```

Stop with `Ctrl+C`.

### Output

```
[12:03:41] miner     0xYourAddress…
[12:03:41] workers   8
[12:03:41] contract  0xAC7b5d06fa1e77D08aea40d46cB7C5923A87A0cc
[12:03:41] era       0  reward 100.0 HASH/mint
[12:03:41] difficulty 0x0000000000000fff...
[12:03:41] challenge  0xabc...
[12:03:41] balance    0.0 HASH · 0.01 ETH
[12:03:46] [status] hashrate 22.31 MH/s workers=8
…
[12:11:07] HIT  nonce=0x3fa7d2…  hash=0x000000…
[12:11:07] submit tx: gasLimit=180000 maxFee=18gwei tip=2gwei ~max 0.0032 ETH
[12:11:08] tx sent   0x9f…
[12:11:20] MINED ok in block 21234567  gasUsed=152000
```

## Config (env)

| var | default | notes |
|---|---|---|
| `RPC_URL` | — | Mainnet JSON-RPC URL. Public: `https://ethereum-rpc.publicnode.com` |
| `PRIVATE_KEY` | — | `0x…` private key. Fresh wallet only. |
| `WORKERS` | `#cpus` | Override thread count. |
| `TIP_GWEI` | `2` | Priority fee. Bump to 5-10 if you're losing races at the 10-mints-per-block cap. |
| `MAX_FEE_GWEI` | auto | Hard cap on `maxFeePerGas`. Default = `baseFee·2 + tip`. |
| `POLL_MS` | `12000` | State refresh interval. |

## Benchmark your machine

Without any chain I/O:
```bash
./target/release/hash-bench            # all cores, 5s
./target/release/hash-bench 1 5        # 1 thread, 5s
./target/release/hash-bench 16 10      # 16 threads, 10s
```

## What's in here

```
src/
  main.rs       # orchestrator: RPC, signing, submit, state loop
  keccak.rs     # hot path: init_state + keccakf + target compare
  lib.rs        # re-exports
  bin/bench.rs  # throughput benchmark (no chain I/O)
Cargo.toml
.env.example
```

## Correctness

`cargo test --release` verifies:
- Our fast path produces bytes identical to `tiny_keccak::Keccak::v256()` on 6 representative nonces (including `0`, `u128::MAX`, a large bigint).
- The hot loop actually finds a valid nonce on an easy target and the recovered hash matches a fresh recomputation.

The matching against the Solidity `keccak256(abi.encodePacked(bytes32, uint256))` layout was additionally cross-checked against `ethers` in the Node.js miner — same bytes at every tested nonce.

## Economics (read before long runs)

- **Network target:** 1 mint/min, 10 mints/block max → ~1,440 mints/day globally.
- **Current difficulty:** ~208-bit target → ~2⁴⁸ expected hashes per hit.
  - At 3 MH/s → ~2.9 years per hit solo.
  - At 100 MH/s (desktop with 32 cores) → ~32 days per hit solo.
- **Every hit = 1 tx ≈ 150k gas.** Don't run when `gasPrice × 150000` exceeds the market value of 100 HASH.
- If a pool emerges or someone ships a GPU miner (keccak is OpenCL-friendly), solo CPU mining stops being competitive.

## Safety

- `.env` is gitignored. Never commit it.
- Only call to the chain: `mine(nonce)` via your signer. The miner never signs anything else.
- No admin / upgradability / network-dial on anything outside `RPC_URL`.

## Roadmap ideas

- [ ] Partial-evaluate keccak-f round 1 against the mostly-zero starting state (~15% more throughput expected).
- [ ] SIMD (4-way keccak) via `std::simd` or `wide` crate (2–3× more on AVX2 / NEON).
- [ ] OpenCL / CUDA GPU backend (10–100× more on consumer GPUs).
- [ ] Auto-stop if ETH balance falls below 3× gas-cost floor.
- [ ] Auto-skip submit if current baseFee makes the tx unprofitable.

PRs welcome.
