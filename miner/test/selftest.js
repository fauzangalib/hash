// Self-test: verify our hashing matches the contract's expected format.
// Format: keccak256( challenge(32B) || nonce_big_endian_uint256(32B) )
// We cross-check with ethers' solidityPackedKeccak256 which uses the
// same ABI-style packed encoding the Solidity miner does.
import { keccak256, solidityPackedKeccak256, toBeHex } from "ethers";
import { Worker } from "node:worker_threads";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";

const __dirname = dirname(fileURLToPath(import.meta.url));

function ourHash(challengeHex, nonce) {
  const buf = Buffer.alloc(64);
  Buffer.from(challengeHex.slice(2), "hex").copy(buf, 0);
  let v = BigInt(nonce);
  for (let i = 31; i >= 0; i--) {
    buf[32 + i] = Number(v & 0xffn);
    v >>= 8n;
  }
  return keccak256(buf);
}

const challenge = "0x" + "ab".padEnd(64, "b"); // 32 bytes
const cases = [0n, 1n, 42n, 0xdeadbeefn, (1n << 200n) + 7n, (1n << 255n) - 1n];
let ok = 0;
for (const n of cases) {
  const a = ourHash(challenge, n);
  // solidity equivalent: abi.encodePacked(bytes32, uint256) → concat 32+32
  const b = solidityPackedKeccak256(["bytes32", "uint256"], [challenge, n]);
  const pass = a === b;
  console.log(
    `nonce=${n.toString(16).padStart(8, "0")}  ours=${a.slice(0, 12)}…  packed=${b.slice(0, 12)}…  ${pass ? "OK" : "FAIL"}`
  );
  if (pass) ok++;
}
console.log(`\n${ok}/${cases.length} cases match — hash format is ${ok === cases.length ? "correct" : "BROKEN"}`);
if (ok !== cases.length) process.exit(1);

// ── mini benchmark: 1 worker, 3s ─────────────────────────────────────
console.log("\nbench: 1 worker, 3s…");
const w = new Worker(resolve(__dirname, "../src/worker.js"), {
  workerData: {
    challengeHex: challenge,
    // "impossibly hard" target so workers never post a hit during bench
    targetHex: "0x0000000000000000000000000000000000000000000000000000000000000001",
    startNonce: "0x0",
    stride: 1,
    reportEvery: 500,
  },
});
let samples = [];
w.on("message", (m) => {
  if (m.type === "stats") samples.push(m.hps);
});
setTimeout(() => {
  w.postMessage({ type: "stop" });
  if (samples.length) {
    const avg = Math.round(samples.reduce((a, b) => a + b, 0) / samples.length);
    console.log(`avg single-worker hashrate: ${avg.toLocaleString()} H/s (${(avg / 1e6).toFixed(3)} MH/s)`);
  } else {
    console.log("no samples collected");
  }
  process.exit(0);
}, 3000);
