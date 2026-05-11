#!/usr/bin/env node
// hash256 CLI miner — native, multi-threaded keccak256 brute force.
// Usage: see README.md
import { Worker } from "node:worker_threads";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";
import { cpus } from "node:os";
import process from "node:process";
import {
  JsonRpcProvider,
  Wallet,
  Contract,
  formatEther,
  formatUnits,
  parseUnits,
  getAddress,
} from "ethers";
import { HASH_ABI, HASH_CONTRACT } from "./abi.js";

const __dirname = dirname(fileURLToPath(import.meta.url));
const WORKER_PATH = resolve(__dirname, "worker.js");

// ─── config ──────────────────────────────────────────────────────────
const RPC_URL = process.env.RPC_URL;
const PRIVATE_KEY = process.env.PRIVATE_KEY;
const TIP_GWEI = parseFloat(process.env.TIP_GWEI ?? "2"); // priority fee
const MAX_FEE_GWEI = process.env.MAX_FEE_GWEI
  ? parseFloat(process.env.MAX_FEE_GWEI)
  : null; // auto from baseFee*2+tip if not set
const WORKERS = Math.max(1, parseInt(process.env.WORKERS ?? String(cpus().length), 10));
const POLL_MS = parseInt(process.env.POLL_MS ?? "12000", 10); // challenge refresh

if (!RPC_URL) die("missing RPC_URL env var (e.g. https://eth.llamarpc.com)");
if (!PRIVATE_KEY) die("missing PRIVATE_KEY env var");

// ─── setup ───────────────────────────────────────────────────────────
const provider = new JsonRpcProvider(RPC_URL, 1 /* mainnet */);
const wallet = new Wallet(PRIVATE_KEY, provider);
const contract = new Contract(HASH_CONTRACT, HASH_ABI, wallet);
const miner = getAddress(wallet.address);

log(`miner     ${miner}`);
log(`workers   ${WORKERS}`);
log(`rpc       ${mask(RPC_URL)}`);
log(`contract  ${HASH_CONTRACT}`);

let workers = [];
let currentChallenge = null;
let currentDifficulty = null;
let lastSubmittedNonce = null;
let totalHashes = 0n;
let hashrate = 0;
let submitting = false;

const hpsByWorker = new Map();

// ─── main loop ───────────────────────────────────────────────────────
await refreshState(true);
spawnWorkers();

setInterval(refreshState, POLL_MS).unref();
setInterval(printStatus, 5000).unref();

process.on("SIGINT", () => {
  log("shutdown…");
  for (const w of workers) w.postMessage({ type: "stop" });
  process.exit(0);
});

// ─── functions ───────────────────────────────────────────────────────
async function refreshState(initial = false) {
  try {
    const [challenge, st, bal, balEth] = await Promise.all([
      contract.getChallenge(miner),
      contract.miningState(),
      contract.balanceOf(miner),
      provider.getBalance(miner),
    ]);
    const difficulty = st[2];
    const reward = st[1];
    const era = st[0];
    const epoch = st[5];
    const epochBlocksLeft = st[6];

    const changed = challenge !== currentChallenge || difficulty !== currentDifficulty;
    currentChallenge = challenge;
    currentDifficulty = difficulty;

    if (initial || changed) {
      log("─".repeat(70));
      log(`era       ${era}  reward ${formatUnits(reward, 18)} HASH/mint`);
      log(`epoch     ${epoch}  rotates in ${epochBlocksLeft} blk`);
      log(`difficulty ${toHex256(difficulty)}`);
      log(`challenge  ${challenge}`);
      log(`balance    ${formatUnits(bal, 18)} HASH  ·  ${formatEther(balEth)} ETH`);
      log("─".repeat(70));
      if (!initial && changed) restartWorkers();
    }
  } catch (e) {
    warn("refreshState failed:", e.shortMessage ?? e.message);
  }
}

function spawnWorkers() {
  const baseSeed = randSeed(); // shared across all workers this spawn
  for (let i = 0; i < WORKERS; i++) {
    const w = new Worker(WORKER_PATH, {
      workerData: {
        challengeHex: currentChallenge,
        targetHex: toHex256(currentDifficulty),
        // disjoint arithmetic progression: seed + i, seed + i + N, seed + i + 2N, …
        startNonce: "0x" + (baseSeed + BigInt(i)).toString(16),
        stride: WORKERS,
        reportEvery: 2000,
      },
    });
    w.on("message", (m) => onWorkerMsg(i, m));
    w.on("error", (e) => warn(`worker ${i} error:`, e.message));
    w.on("exit", (code) => {
      if (code !== 0) warn(`worker ${i} exited ${code}`);
    });
    workers.push(w);
  }
}

function restartWorkers() {
  log("challenge/difficulty changed → restarting workers");
  for (const w of workers) w.postMessage({ type: "stop" });
  workers = [];
  hpsByWorker.clear();
  lastSubmittedNonce = null;
  spawnWorkers();
}

async function onWorkerMsg(id, m) {
  if (m.type === "stats") {
    hpsByWorker.set(id, m.hps);
    hashrate = [...hpsByWorker.values()].reduce((a, b) => a + b, 0);
    totalHashes = BigInt(m.tried); // approximate (last-reporter) — fine for display
  } else if (m.type === "hit") {
    await submit(m);
  }
}

async function submit({ nonce, hash }) {
  if (submitting) return;
  if (nonce === lastSubmittedNonce) return;
  lastSubmittedNonce = nonce;
  submitting = true;
  try {
    log(`HIT  nonce=${nonce}  hash=${hash}`);

    // sanity: re-verify against freshest state
    await refreshState();
    if (BigInt(hash) >= currentDifficulty) {
      warn("hit invalid under current difficulty — discarding");
      return;
    }

    // fee setup (EIP-1559)
    const block = await provider.getBlock("latest");
    const baseFee = block?.baseFeePerGas ?? 0n;
    const tip = parseUnits(String(TIP_GWEI), "gwei");
    const maxFee = MAX_FEE_GWEI
      ? parseUnits(String(MAX_FEE_GWEI), "gwei")
      : baseFee * 2n + tip;

    let gasLimit = 300_000n;
    try {
      const est = await contract.mine.estimateGas(BigInt(nonce));
      gasLimit = (est * 3n) / 2n;
    } catch (e) {
      warn("gas estimate failed, using 300k:", e.shortMessage ?? e.message);
    }
    if (gasLimit < 200_000n) gasLimit = 200_000n;
    if (gasLimit > 500_000n) gasLimit = 500_000n;

    const maxEth = Number(formatEther(gasLimit * maxFee)).toFixed(6);
    log(`submit tx: gasLimit=${gasLimit} maxFee=${formatUnits(maxFee, "gwei")}gwei tip=${formatUnits(tip, "gwei")}gwei ~max ${maxEth} ETH`);

    const tx = await contract.mine(BigInt(nonce), {
      gasLimit,
      maxFeePerGas: maxFee,
      maxPriorityFeePerGas: tip,
    });
    log(`tx sent   ${tx.hash}`);
    const rcpt = await tx.wait();
    if (rcpt?.status === 1) {
      log(`MINED ok in block ${rcpt.blockNumber}  gasUsed=${rcpt.gasUsed}`);
      await refreshState(true); // force re-print & next challenge
    } else {
      warn(`tx reverted: ${tx.hash}`);
    }
  } catch (e) {
    warn("submit failed:", e.shortMessage ?? e.message ?? e);
  } finally {
    submitting = false;
  }
}

function printStatus() {
  if (!currentChallenge) return;
  const mh = (hashrate / 1e6).toFixed(2);
  log(
    `[status] hashrate ${hashrate.toLocaleString()} H/s (${mh} MH/s)` +
      `  workers=${workers.length}` +
      (lastSubmittedNonce ? `  last=${lastSubmittedNonce.slice(0, 14)}…` : "")
  );
}

// ─── utils ───────────────────────────────────────────────────────────
function toHex256(v) {
  const h = BigInt(v).toString(16).padStart(64, "0");
  return "0x" + h;
}
function randSeed() {
  // random 128-bit base, aligned to stride so workers 0..N-1 each land on
  // different residues mod WORKERS (when we add `i` in spawnWorkers)
  const b = new Uint8Array(16);
  crypto.getRandomValues(b);
  let n = 0n;
  for (const x of b) n = (n << 8n) | BigInt(x);
  return n - (n % BigInt(WORKERS)); // divisible by WORKERS
}
function log(...a) {
  const t = new Date().toISOString().slice(11, 19);
  console.log(`[${t}]`, ...a);
}
function warn(...a) {
  const t = new Date().toISOString().slice(11, 19);
  console.warn(`[${t}] !`, ...a);
}
function mask(s) {
  return s.replace(/(https?:\/\/[^/]+).*/, "$1/…");
}
function die(m) {
  console.error("fatal:", m);
  process.exit(1);
}
