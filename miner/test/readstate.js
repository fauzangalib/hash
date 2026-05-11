// Read-only smoke test: fetch miningState + challenge for a dummy address.
import { JsonRpcProvider, Contract, formatUnits, ZeroAddress } from "ethers";
import { HASH_ABI, HASH_CONTRACT } from "../src/abi.js";

const RPC = process.env.RPC_URL ?? "https://eth.llamarpc.com";
const who = process.env.MINER ?? "0x000000000000000000000000000000000000dEaD";

const provider = new JsonRpcProvider(RPC, 1);
const c = new Contract(HASH_CONTRACT, HASH_ABI, provider);

console.log(`rpc      ${RPC.replace(/(https?:\/\/[^/]+).*/, "$1/…")}`);
console.log(`contract ${HASH_CONTRACT}`);
console.log(`miner    ${who}`);

try {
  const st = await c.miningState();
  const [era, reward, diff, minted, remaining, epoch, epochBlocksLeft] = st;
  console.log(`\nminingState()`);
  console.log(`  era              ${era}`);
  console.log(`  reward           ${formatUnits(reward, 18)} HASH/mint`);
  console.log(`  difficulty       0x${BigInt(diff).toString(16).padStart(64, "0")}`);
  console.log(`  minted           ${formatUnits(minted, 18)} HASH`);
  console.log(`  remaining        ${formatUnits(remaining, 18)} HASH`);
  console.log(`  epoch            ${epoch}`);
  console.log(`  epochBlocksLeft  ${epochBlocksLeft}`);

  const ch = await c.getChallenge(who);
  console.log(`\ngetChallenge(${who}) = ${ch}`);

  const bal = await c.balanceOf(who);
  console.log(`balanceOf(${who}) = ${formatUnits(bal, 18)} HASH`);
} catch (e) {
  console.error("failed:", e.shortMessage ?? e.message ?? e);
  process.exit(1);
}
