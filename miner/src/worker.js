// Mining worker: brute-forces keccak256(challenge || nonce_be32) < target.
// Uses Node's built-in crypto 'sha3-256' (== keccak256 for Ethereum? NO — keccak256
// is the original pre-NIST version; Node's 'sha3-256' is different. We must use
// ethers' keccak256 or js-sha3. ethers ships a pure-JS keccak via @noble/hashes.)
import { parentPort, workerData } from "node:worker_threads";
import { keccak256 } from "ethers";

const { challengeHex, targetHex, startNonce, stride, reportEvery } = workerData;

// 64-byte input buffer: [challenge(32) || nonce_be(32)]
const input = Buffer.alloc(64);
Buffer.from(challengeHex.slice(2), "hex").copy(input, 0);

const target = BigInt(targetHex);

let nonce = BigInt(startNonce);
const stride_n = BigInt(stride);
let tried = 0n;
let lastReportTs = Date.now();
let lastReportTried = 0n;

function writeNonceBE(buf, offset, value) {
  // write big-endian uint256 into 32 bytes at offset
  for (let i = 31; i >= 0; i--) {
    buf[offset + i] = Number(value & 0xffn);
    value >>= 8n;
  }
}

// handle control messages
parentPort.on("message", (msg) => {
  if (msg?.type === "stop") process.exit(0);
});

while (true) {
  writeNonceBE(input, 32, nonce);
  // ethers keccak256 accepts Uint8Array / hex string
  const hHex = keccak256(input); // "0x..." 32 bytes
  const h = BigInt(hHex);
  if (h < target) {
    parentPort.postMessage({
      type: "hit",
      nonce: "0x" + nonce.toString(16),
      hash: hHex,
      tried: tried.toString(),
    });
    // keep searching in case the submit fails; master decides when to stop
  }

  nonce += stride_n;
  tried += 1n;

  if ((tried & 0xfffn) === 0n) {
    const now = Date.now();
    if (now - lastReportTs >= reportEvery) {
      const dt = (now - lastReportTs) / 1000;
      const dn = Number(tried - lastReportTried);
      parentPort.postMessage({
        type: "stats",
        tried: tried.toString(),
        hps: Math.round(dn / dt),
      });
      lastReportTs = now;
      lastReportTried = tried;
    }
  }
}
