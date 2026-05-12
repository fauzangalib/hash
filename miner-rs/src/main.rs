//! hash256 Rust CLI miner.
//!
//!   1. Fetch per-wallet challenge + miningState from the contract.
//!   2. Spawn N CPU threads brute-forcing keccak256(challenge || nonce_be_u256).
//!   3. On a hit, build & send an EIP-1559 `mine(nonce)` tx.
//!   4. Poll every POLL_MS. When challenge/difficulty changes, restart threads.
//!
//! Private key stays local. Read README.md first.

use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use alloy::network::{EthereumWallet, TransactionBuilder};
use alloy::primitives::{address, utils::format_units, Address, B256, U256};
use alloy::providers::{DynProvider, Provider, ProviderBuilder};
use alloy::rpc::types::TransactionRequest;
use alloy::signers::local::PrivateKeySigner;
use alloy::sol;
use anyhow::{anyhow, Context, Result};
use tokio::sync::mpsc;

use hash256_miner::keccak::{Hit, Prepared, Target};

// Contract: 0xAC7b5d06fa1e77D08aea40d46cB7C5923A87A0cc (Ethereum Mainnet)
const HASH_CONTRACT: Address = address!("AC7b5d06fa1e77D08aea40d46cB7C5923A87A0cc");

// Minimal ABI for mining. Trimmed from the official frontend bundle.
sol! {
    #[sol(rpc)]
    contract Hash256 {
        function getChallenge(address miner) external view returns (bytes32);
        function miningState() external view returns (
            uint256 era,
            uint256 reward,
            uint256 difficulty,
            uint256 minted,
            uint256 remaining,
            uint256 epoch,
            uint256 epochBlocksLeft
        );
        function balanceOf(address) external view returns (uint256);
        function mine(uint256 nonce) external;
    }
}

#[derive(Clone)]
struct Config {
    rpc_url: String,
    private_key: String,
    workers: usize,
    tip_gwei: u64,      // in gwei
    max_fee_gwei: Option<u64>,
    poll_ms: u64,
}

impl Config {
    fn from_env() -> Result<Self> {
        let rpc_url = std::env::var("RPC_URL")
            .context("missing RPC_URL env var (e.g. https://ethereum-rpc.publicnode.com)")?;
        let private_key = std::env::var("PRIVATE_KEY")
            .context("missing PRIVATE_KEY env var")?;
        let workers: usize = std::env::var("WORKERS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(num_cpus::get);
        let tip_gwei: u64 = std::env::var("TIP_GWEI")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(2);
        let max_fee_gwei: Option<u64> = std::env::var("MAX_FEE_GWEI")
            .ok()
            .and_then(|s| s.parse().ok());
        let poll_ms: u64 = std::env::var("POLL_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(12000);
        Ok(Self { rpc_url, private_key, workers, tip_gwei, max_fee_gwei, poll_ms })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct State {
    challenge: B256,
    difficulty: U256,
    era: U256,
    reward: U256,
    epoch: U256,
    epoch_blocks_left: U256,
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<()> {
    let _ = dotenvy::dotenv();
    let cfg = Config::from_env()?;

    let signer = PrivateKeySigner::from_str(cfg.private_key.trim())
        .context("invalid PRIVATE_KEY (expected 0x-prefixed 32-byte hex)")?;
    let miner_addr: Address = signer.address();
    let wallet = EthereumWallet::from(signer);

    let provider: DynProvider = ProviderBuilder::new()
        .wallet(wallet)
        .connect(&cfg.rpc_url)
        .await
        .context("failed to connect to RPC")?
        .erased();

    let contract = Hash256::new(HASH_CONTRACT, provider.clone());

    log(format!("miner     {}", miner_addr));
    log(format!("workers   {}", cfg.workers));
    log(format!("rpc       {}", mask_url(&cfg.rpc_url)));
    log(format!("contract  {}", HASH_CONTRACT));

    let shared_counter = Arc::new(AtomicU64::new(0));
    let stop_workers = Arc::new(AtomicBool::new(false));
    let (hit_tx, mut hit_rx) = mpsc::unbounded_channel::<Hit>();

    let mut current_state: Option<State> = None;
    let mut worker_handles: Vec<std::thread::JoinHandle<()>> = Vec::new();
    let mut last_hashes: u64 = 0;
    let mut last_stats = std::time::Instant::now();

    // periodic state refresh
    let mut poll = tokio::time::interval(Duration::from_millis(cfg.poll_ms));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    // status print
    let mut status = tokio::time::interval(Duration::from_secs(5));
    status.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut submitting = false;
    let mut last_submitted_nonce: Option<u128> = None;

    #[allow(unused_assignments)]
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                log("shutdown…");
                stop_workers.store(true, Ordering::Relaxed);
                break;
            }

            _ = poll.tick() => {
                match fetch_state(&contract, miner_addr, &provider).await {
                    Ok((st, bal, eth)) => {
                        let changed = match current_state {
                            Some(c) => c.challenge != st.challenge || c.difficulty != st.difficulty,
                            None => true,
                        };
                        if changed {
                            print_state(&st, bal, eth);
                            // restart workers
                            stop_workers.store(true, Ordering::Relaxed);
                            for h in worker_handles.drain(..) { let _ = h.join(); }
                            stop_workers.store(false, Ordering::Relaxed);
                            shared_counter.store(0, Ordering::Relaxed);
                            last_hashes = 0;
                            last_stats = std::time::Instant::now();
                            last_submitted_nonce = None;

                            worker_handles = spawn_workers(
                                &st,
                                cfg.workers,
                                shared_counter.clone(),
                                stop_workers.clone(),
                                hit_tx.clone(),
                            );
                            current_state = Some(st);
                        }
                    }
                    Err(e) => warn(format!("refreshState failed: {e:#}")),
                }
            }

            _ = status.tick() => {
                if current_state.is_some() {
                    let now = std::time::Instant::now();
                    let cur = shared_counter.load(Ordering::Relaxed);
                    let dt = now.duration_since(last_stats).as_secs_f64().max(0.001);
                    let dh = cur.saturating_sub(last_hashes) as f64;
                    let rate = dh / dt;
                    log(format!(
                        "[status] hashrate {:.2} MH/s  workers={}{}",
                        rate / 1e6,
                        cfg.workers,
                        match last_submitted_nonce {
                            Some(n) => format!("  last=0x{:x}", n),
                            None => String::new(),
                        }
                    ));
                    last_hashes = cur;
                    last_stats = now;
                }
            }

            Some(hit) = hit_rx.recv() => {
                if submitting { continue; }
                if last_submitted_nonce == Some(hit.nonce) { continue; }
                last_submitted_nonce = Some(hit.nonce);
                submitting = true;
                log(format!("HIT  nonce=0x{:x}  hash=0x{}", hit.nonce, hex_fmt(&hit.hash)));

                let nonce_u256 = U256::from(hit.nonce);

                // Submit synchronously; the multi-threaded scheduler keeps
                // stats/poll ticks responsive. `submit_mine` has its own 180s
                // receipt timeout.
                if let Err(e) = submit_mine(&contract, &provider, nonce_u256, &cfg).await {
                    warn(format!("submit failed: {e:#}"));
                }
                submitting = false;
                let _ = submitting; // silence unused_assignments after last flip
            }
        }
    }

    for h in worker_handles { let _ = h.join(); }
    Ok(())
}

fn spawn_workers(
    st: &State,
    n: usize,
    counter: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    hit_tx: mpsc::UnboundedSender<Hit>,
) -> Vec<std::thread::JoinHandle<()>> {
    let target_bytes: [u8; 32] = st.difficulty.to_be_bytes();
    let challenge_bytes: [u8; 32] = st.challenge.into();
    let prep = Prepared::new(&challenge_bytes, Target::from_be_bytes(&target_bytes));

    // Random 96-bit base offset, aligned to stride.
    let base: u128 = {
        use rand::Rng;
        let r: u128 = rand::thread_rng().gen::<u128>() >> 32; // 96-bit
        r - (r % n as u128)
    };

    (0..n)
        .map(|i| {
            let counter = counter.clone();
            let stop = stop.clone();
            let hit_tx = hit_tx.clone();
            let prep = prep;
            let start = base + i as u128;
            let stride = n as u128;
            std::thread::Builder::new()
                .name(format!("miner-{i}"))
                .spawn(move || {
                    hash256_miner::keccak::run(
                        &prep,
                        start,
                        stride,
                        || stop.load(Ordering::Relaxed),
                        |hit| { let _ = hit_tx.send(hit); },
                        &|n| { counter.fetch_add(n, Ordering::Relaxed); },
                    );
                })
                .expect("spawn worker")
        })
        .collect()
}

async fn fetch_state(
    contract: &Hash256::Hash256Instance<DynProvider>,
    miner: Address,
    provider: &DynProvider,
) -> Result<(State, U256, U256)> {
    let challenge = contract.getChallenge(miner).call().await?;
    let s = contract.miningState().call().await?;
    let bal = contract.balanceOf(miner).call().await?;
    let eth = provider.get_balance(miner).await?;
    Ok((
        State {
            challenge,
            difficulty: s.difficulty,
            era: s.era,
            reward: s.reward,
            epoch: s.epoch,
            epoch_blocks_left: s.epochBlocksLeft,
        },
        bal,
        eth,
    ))
}

async fn submit_mine(
    contract: &Hash256::Hash256Instance<DynProvider>,
    provider: &DynProvider,
    nonce: U256,
    cfg: &Config,
) -> Result<()> {
    // Re-check difficulty before sending to avoid wasting gas if the epoch
    // just rotated out from under us.
    let s = contract.miningState().call().await?;
    if s.difficulty == U256::ZERO {
        return Err(anyhow!("difficulty==0, contract not accepting mints"));
    }

    // EIP-1559 fees
    let tip = U256::from(cfg.tip_gwei) * U256::from(1_000_000_000u64);
    let base_fee = provider
        .get_block(alloy::eips::BlockNumberOrTag::Latest.into())
        .await?
        .and_then(|b| b.header.base_fee_per_gas)
        .unwrap_or(0) as u128;
    let base_fee = U256::from(base_fee);
    let max_fee = if let Some(cap) = cfg.max_fee_gwei {
        U256::from(cap) * U256::from(1_000_000_000u64)
    } else {
        base_fee * U256::from(2) + tip
    };

    let tx_call = contract.mine(nonce);
    let tx = TransactionRequest::default()
        .with_to(HASH_CONTRACT)
        .with_input(tx_call.calldata().clone())
        .with_max_priority_fee_per_gas(tip.to::<u128>())
        .with_max_fee_per_gas(max_fee.to::<u128>());

    // gas estimate
    let gas: u64 = match provider.estimate_gas(tx.clone()).await {
        Ok(g) => {
            let bumped = (g as u128 * 3 / 2).clamp(200_000, 500_000);
            bumped as u64
        }
        Err(e) => {
            warn(format!("gas estimate failed, using 300k: {e}"));
            300_000
        }
    };
    let tx = tx.with_gas_limit(gas);

    let max_eth = format_units(U256::from(gas) * max_fee, 18).unwrap_or_else(|_| "?".into());
    log(format!(
        "submit tx: gasLimit={} maxFee={}gwei tip={}gwei ~max {} ETH",
        gas,
        cfg.max_fee_gwei.unwrap_or_else(|| (max_fee / U256::from(1_000_000_000u64)).to::<u64>()),
        cfg.tip_gwei,
        max_eth,
    ));

    let pending = provider.send_transaction(tx).await?;
    let tx_hash = *pending.tx_hash();
    log(format!("tx sent   {tx_hash}"));

    let rcpt = pending
        .with_timeout(Some(Duration::from_secs(180)))
        .get_receipt()
        .await?;

    if rcpt.status() {
        log(format!(
            "MINED ok in block {}  gasUsed={}",
            rcpt.block_number.unwrap_or_default(),
            rcpt.gas_used
        ));
    } else {
        warn(format!("tx reverted: {}", rcpt.transaction_hash));
    }
    Ok(())
}

// ── display helpers ──────────────────────────────────────────────────

fn print_state(s: &State, bal: U256, eth: U256) {
    log(format!("{}", "─".repeat(70)));
    log(format!(
        "era       {}  reward {} HASH/mint",
        s.era,
        format_units(s.reward, 18).unwrap_or_else(|_| "?".into()),
    ));
    log(format!(
        "epoch     {}  rotates in {} blk",
        s.epoch, s.epoch_blocks_left
    ));
    log(format!("difficulty 0x{:064x}", s.difficulty));
    log(format!("challenge  {}", s.challenge));
    log(format!(
        "balance    {} HASH  ·  {} ETH",
        format_units(bal, 18).unwrap_or_else(|_| "?".into()),
        format_units(eth, 18).unwrap_or_else(|_| "?".into()),
    ));
    log(format!("{}", "─".repeat(70)));
}

fn hex_fmt(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push_str(&format!("{:02x}", x));
    }
    s
}

fn mask_url(s: &str) -> String {
    if let Some(i) = s.find("://") {
        let after = &s[i + 3..];
        if let Some(j) = after.find('/') {
            return format!("{}/…", &s[..i + 3 + j]);
        }
    }
    s.to_string()
}

fn log(s: impl AsRef<str>) {
    let t = current_time_utc();
    println!("[{}] {}", t, s.as_ref());
}
fn warn(s: impl AsRef<str>) {
    let t = current_time_utc();
    eprintln!("[{}] ! {}", t, s.as_ref());
}
fn current_time_utc() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", h, m, s)
}
