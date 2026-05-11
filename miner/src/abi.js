// Minimal ABI for hash256 mining (extracted from the official frontend bundle).
// Contract: 0xAC7b5d06fa1e77D08aea40d46cB7C5923A87A0cc (Ethereum Mainnet)
export const HASH_CONTRACT = "0xAC7b5d06fa1e77D08aea40d46cB7C5923A87A0cc";

export const HASH_ABI = [
  "function getChallenge(address miner) view returns (bytes32)",
  "function currentDifficulty() view returns (uint256)",
  "function currentReward() view returns (uint256)",
  "function epochBlocksLeft() view returns (uint256)",
  "function totalMints() view returns (uint256)",
  "function miningState() view returns (uint256 era, uint256 reward, uint256 difficulty, uint256 minted, uint256 remaining, uint256 epoch, uint256 epochBlocksLeft)",
  "function balanceOf(address) view returns (uint256)",
  "function usedProofs(bytes32) view returns (bool)",
  "function mine(uint256 nonce)",
  "event Mined(address indexed miner, uint256 nonce, uint256 reward, uint256 era)",
];
