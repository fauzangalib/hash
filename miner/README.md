# hash256 CLI miner

Native, multi-threaded `keccak256` miner for [hash256.fun](https://hash256.fun) — no browser needed. Runs on Linux, macOS, Windows, **Termux**, or a VPS.

> ⚠️ This submits real transactions to Ethereum Mainnet. Every "hit" costs gas (~$0.50–$5 depending on network). Read the code before you run it. The miner holds your private key in memory; use a fresh wallet, not your main one.

---

## What it does

1. Connects to an Ethereum RPC.
2. Reads `getChallenge(miner)` and `currentDifficulty` from contract `0xAC7b…A0cc`.
3. Spawns one worker per CPU core. Each worker brute-forces:
   ```
   keccak256( challenge(32 bytes) || nonce_big_endian_uint256(32 bytes) ) < currentDifficulty
   ```
   searching a disjoint arithmetic progression so workers never collide.
4. On a hit → builds an EIP-1559 tx, estimates gas, and calls `mine(nonce)` from your wallet.
5. Polls state every ~12s. When the epoch rotates (challenge changes) it restarts workers automatically.

## Prereqs

- **Node.js ≥ 18** (includes `worker_threads`, `crypto.getRandomValues`, native ESM).
- An Ethereum **mainnet RPC URL** (public endpoint is fine to start).
- A wallet with a tiny amount of **ETH for gas**. Start with ~0.01 ETH. Use a **fresh wallet** — this process needs the private key.

---

## Quickstart (Linux / macOS / WSL)

```bash
cd hash/miner
npm install
cp .env.example .env
# edit .env: set RPC_URL and PRIVATE_KEY
node src/index.js
```

## Termux (Android)

```bash
pkg update && pkg upgrade
pkg install nodejs git
git clone <this-repo>
cd <repo>/hash/miner
npm install
cp .env.example .env
nano .env      # set RPC_URL, PRIVATE_KEY, and keep WORKERS low (2-4) on phone
node src/index.js
```

Tip for Termux: run with `termux-wake-lock` in a parallel session so the OS doesn't sleep the miner.

```bash
termux-wake-lock       # prevent CPU throttle
# in another session:
node src/index.js
# when done:
termux-wake-unlock
```

## Windows (cmd / PowerShell)

```powershell
cd hash\miner
npm install
copy .env.example .env
notepad .env
node src\index.js
```

---

## Config (env vars)

| var | required | default | notes |
|---|---|---|---|
| `RPC_URL` | yes | — | Ethereum mainnet JSON-RPC URL. |
| `PRIVATE_KEY` | yes | — | `0x…` private key of miner wallet. |
| `WORKERS` | no | `#cpus` | Number of worker threads. |
| `TIP_GWEI` | no | `2` | EIP-1559 priority fee. Bump to **5–8** if other miners keep beating you to the 10-mints-per-block cap. |
| `MAX_FEE_GWEI` | no | auto | Cap on `maxFeePerGas`. Default = `baseFee·2 + tip`. |
| `POLL_MS` | no | `12000` | How often to re-fetch challenge/difficulty. |

---

## What a normal session looks like

```
[12:03:41] miner     0xYourAddress…
[12:03:41] workers   8
[12:03:41] rpc       https://eth.llamarpc.com/…
[12:03:41] contract  0xAC7b5d06fa1e77D08aea40d46cB7C5923A87A0cc
[12:03:42] era       1  reward 100.0 HASH/mint
[12:03:42] epoch     0  rotates in 100 blk
[12:03:42] difficulty 0x00000000…
[12:03:42] challenge  0xabc…
[12:03:42] balance    0.0 HASH  ·  0.010 ETH
[12:03:47] [status] hashrate 3,200,000 H/s (3.20 MH/s)  workers=8
…
[12:05:11] HIT  nonce=0x…  hash=0x000000…
[12:05:11] submit tx: gasLimit=180000 maxFee=18gwei tip=2gwei ~max 0.0032 ETH
[12:05:11] tx sent   0x9f…
[12:05:23] MINED ok in block 21234567  gasUsed=152000
```

---

## Economics (read this before running for hours)

- **Global target:** 1 mint/min, max 10 mints/block. So ~**1,440 mints/day for the entire network**.
- If N miners have equal hashrate, you get ~`1440/N` mints/day.
- **Every hit = 1 tx ≈ 150k gas.** At 20 gwei baseFee + 5 gwei tip, that's ~0.00375 ETH (~$13 at $3,500/ETH) per attempt. If reward (100 HASH) sells for less than your gas cost, you lose money.
- Check:
  - ETH price and current gas (`https://etherscan.io/gastracker`)
  - HASH market price (if a pool exists yet — check the genesis/pool status)
  - Network hashrate competing against you

If in doubt, run only when gas is low and stop when it isn't.

---

## Known limits / honest notes

- This miner uses **pure-JS keccak256** via `ethers` (which ships `@noble/hashes`). Typical throughput on a modern CPU core is **~0.3–1.0 MH/s per worker**.
- A **native C/Rust miner** would be ~10–50× faster. If a pool emerges, serious miners will be running those. Competing with a JS miner only makes sense while the network is small or gas is very low.
- No pool-mining protocol support here. Solo only. Each miner gets their own address-bound challenge — you cannot share work.
- The miner does not cache partial progress. On restart each worker picks a new random 64-bit start offset.
- There is no kill-switch on wallet balance. If ETH runs out, `mine()` tx will fail with insufficient funds until you top up.

---

## Safety

- **Use a dedicated wallet.** Don't paste your main private key.
- `.env` is in `.gitignore` — never commit it.
- Review `src/worker.js` and `src/index.js` yourself. It's ~250 LoC total.
- The only write path to the chain is `contract.mine(nonce)`. The miner never signs anything else.
