//! The RPC side: reading accounts in bulk, and landing transactions the way
//! the PIG-114 spike's driver did. That means simulating to size the compute
//! budget, sending, polling the signature, and re-signing with a fresh
//! blockhash. This one re-signs only once the finalized chain rules the
//! transaction out. Then reading a landed transaction back: its balances and
//! its inner instructions, where the raffles program's events are.

use {
    crate::Cluster,
    anyhow::{anyhow, bail, Context, Result},
    serde_json::json,
    solana_account::Account,
    solana_account_decoder_client_types::UiAccountEncoding,
    solana_commitment_config::CommitmentConfig,
    solana_compute_budget_interface::ComputeBudgetInstruction,
    solana_instruction::Instruction,
    solana_keypair::{read_keypair_file, Keypair},
    solana_message::{Message, VersionedMessage},
    solana_pubkey::Pubkey,
    solana_rpc_client::nonblocking::rpc_client::RpcClient,
    solana_rpc_client_api::{
        client_error::{ErrorKind as ClientErrorKind, Result as ClientResult},
        config::{
            RpcAccountInfoConfig, RpcProgramAccountsConfig, RpcSendTransactionConfig,
            RpcSignaturesForAddressConfig, RpcSimulateTransactionConfig, RpcTransactionConfig,
        },
        custom_error::JSON_RPC_SERVER_ERROR_MIN_CONTEXT_SLOT_NOT_REACHED,
        filter::{Memcmp, RpcFilterType},
        request::{RpcError, RpcRequest},
        response::RpcConfirmedTransactionStatusWithSignature,
    },
    solana_signature::Signature,
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
    solana_transaction_status_client_types::{
        UiInnerInstructions, UiInstruction, UiTransactionEncoding,
    },
    std::{
        collections::HashMap,
        path::Path,
        sync::atomic::{AtomicU64, Ordering},
        time::{Duration, Instant},
    },
};

const DEVNET_GENESIS_HASH: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
const TESTNET_GENESIS_HASH: &str = "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY";
const MAINNET_GENESIS_HASH: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
const CLOCK_SYSVAR: Pubkey = Pubkey::from_str_const("SysvarC1ock11111111111111111111111111111111");
pub const SLOT_HASHES_SYSVAR: Pubkey =
    Pubkey::from_str_const("SysvarS1otHashes111111111111111111111111111");
/// Signature polling interval: about a slot.
const POLL: Duration = Duration::from_millis(400);
const SEND_ATTEMPTS: u32 = 3;
const MAX_COMPUTE_UNITS: u32 = 1_400_000;
/// `getMultipleAccounts` takes at most 100 addresses.
const ACCOUNTS_PER_CALL: usize = 100;
/// `getSignaturesForAddress` lists at most 1,000 signatures.
const SIGNATURES_PER_CALL: usize = 1_000;
/// How often a read is asked again, a second apart, while the RPC's node
/// lags: `landed`'s of a transaction that the RPC has confirmed and doesn't
/// serve yet, and one whose `min_context_slot` the node hasn't reached. A
/// node behind a load balancer can lag the one that confirmed a transaction.
const LANDED_ATTEMPTS: u32 = 30;

pub struct Chain {
    pub rpc: RpcClient,
    /// `None` for the commands that only read.
    payer: Option<Keypair>,
    /// The slot of the latest transaction that `landed` read back. Reads and
    /// simulations come from that slot on, so none of them answers from
    /// before what the run has done.
    seen: AtomicU64,
}

/// A transaction that landed, as the cluster recorded it.
pub struct Landed {
    pub signature: Signature,
    /// Each of its accounts, with its lamports before and after it.
    pub balances: HashMap<Pubkey, (u64, u64)>,
    /// Each inner instruction, in their order: its program and its data.
    pub inner_instructions: Vec<(Pubkey, Vec<u8>)>,
    /// The fee its payer paid.
    pub fee: u64,
}

impl Landed {
    /// The lamports `address` held before the transaction, and after it.
    pub fn balance(&self, address: &Pubkey) -> Result<(u64, u64)> {
        self.balances
            .get(address)
            .copied()
            .with_context(|| format!("{address} isn't among {}'s accounts", self.signature))
    }
}

impl Chain {
    pub fn new(url: &str, payer: Option<&Path>) -> Result<Self> {
        let payer = payer
            .map(|path| {
                read_keypair_file(path).map_err(|err| anyhow!("reading {}: {err}", path.display()))
            })
            .transpose()?;
        Ok(Self {
            rpc: RpcClient::new_with_commitment(url.to_owned(), CommitmentConfig::confirmed()),
            payer,
            seen: AtomicU64::new(0),
        })
    }

    /// The same RPC, with `payer` paying for what `send` lands and signing it:
    /// each actor of a raffle pays for its own transactions.
    pub fn paid_by(&self, payer: &Keypair) -> Self {
        Self {
            rpc: RpcClient::new_with_commitment(self.rpc.url(), CommitmentConfig::confirmed()),
            payer: Some(payer.insecure_clone()),
            seen: AtomicU64::new(self.seen.load(Ordering::Relaxed)),
        }
    }

    /// The slot that reads come from, once `landed` has read a transaction
    /// back.
    fn min_context_slot(&self) -> Option<u64> {
        match self.seen.load(Ordering::Relaxed) {
            0 => None,
            slot => Some(slot),
        }
    }

    /// How an account is read: confirmed, in base64, from the latest landed
    /// transaction on.
    fn read_config(&self) -> RpcAccountInfoConfig {
        RpcAccountInfoConfig {
            encoding: Some(UiAccountEncoding::Base64),
            commitment: Some(CommitmentConfig::confirmed()),
            min_context_slot: self.min_context_slot(),
            ..RpcAccountInfoConfig::default()
        }
    }

    /// `request`, asked again while the RPC's node hasn't reached the slot
    /// that it asks for.
    async fn fresh<T>(&self, request: impl AsyncFn() -> ClientResult<T>) -> Result<T> {
        let mut attempts = 0;
        loop {
            match request().await {
                Err(err) if attempts < LANDED_ATTEMPTS && lags(err.kind()) => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                result => return Ok(result?),
            }
        }
    }

    pub fn payer(&self) -> &Keypair {
        self.payer
            .as_ref()
            .unwrap_or_else(|| unreachable!("commands that sign load the payer"))
    }

    /// Refuses an RPC that isn't the cluster the command names, by its genesis
    /// hash: `--cluster localnet` against devnet would scatter localnet's
    /// public keys there.
    pub async fn require(&self, cluster: Cluster) -> Result<()> {
        let genesis = self.rpc.get_genesis_hash().await?.to_string();
        let ok = match cluster {
            Cluster::Devnet => genesis == DEVNET_GENESIS_HASH,
            Cluster::Localnet => ![
                DEVNET_GENESIS_HASH,
                TESTNET_GENESIS_HASH,
                MAINNET_GENESIS_HASH,
            ]
            .contains(&genesis.as_str()),
        };
        if !ok {
            bail!(
                "the RPC's genesis hash is {genesis}, which isn't {}",
                cluster.name()
            );
        }
        Ok(())
    }

    /// The accounts that exist among `addresses`.
    pub async fn accounts(&self, addresses: &[Pubkey]) -> Result<HashMap<Pubkey, Account>> {
        let mut found = HashMap::new();
        for chunk in addresses.chunks(ACCOUNTS_PER_CALL) {
            let accounts = self
                .fresh(async || {
                    self.rpc
                        .get_multiple_ui_accounts_with_config(chunk, self.read_config())
                        .await
                })
                .await?
                .value;
            for (address, account) in chunk.iter().zip(accounts) {
                if let Some(account) = account {
                    let account = account
                        .to_account()
                        .with_context(|| format!("{address} came back in a text encoding"))?;
                    found.insert(*address, account);
                }
            }
        }
        Ok(found)
    }

    /// The account holding a single-supply token now, and its owner.
    pub async fn token_holder(&self, mint: &Pubkey) -> Result<Option<(Pubkey, Pubkey)>> {
        let largest = self.rpc.get_token_largest_accounts(mint).await?;
        let Some(held) = largest.iter().find(|account| account.amount.amount == "1") else {
            return Ok(None);
        };
        let address: Pubkey = held.address.parse()?;
        let account = self.rpc.get_account(&address).await?;
        let owner = account
            .data
            .get(32..64)
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .context("a token account shorter than its owner field")?;
        Ok(Some((address, Pubkey::new_from_array(owner))))
    }

    /// The accounts of `program` with `bytes` at `offset` of their data.
    pub async fn program_accounts(
        &self,
        program: &Pubkey,
        offset: usize,
        bytes: &[u8],
    ) -> Result<Vec<(Pubkey, Account)>> {
        let config = || RpcProgramAccountsConfig {
            filters: Some(vec![RpcFilterType::Memcmp(Memcmp::new_base58_encoded(
                offset, bytes,
            ))]),
            account_config: self.read_config(),
            ..RpcProgramAccountsConfig::default()
        };
        self.fresh(async || {
            self.rpc
                .get_program_ui_accounts_with_config(program, config())
                .await
        })
        .await?
        .into_iter()
        .map(|(address, account)| {
            let account = account
                .to_account()
                .with_context(|| format!("{address} came back in a text encoding"))?;
            Ok((address, account))
        })
        .collect()
    }

    /// The cluster's time, as its latest confirmed block has it: what the
    /// next transaction's deadlines count from, give or take its own block.
    pub async fn time(&self) -> Result<i64> {
        let clock = self.sysvar(&CLOCK_SYSVAR).await?;
        // `Clock`: the slot, the epoch's start, the epoch and the leader
        // schedule's epoch, eight bytes each, then the time.
        let time = clock
            .data
            .get(32..40)
            .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
            .context("a Clock sysvar shorter than its fields")?;
        Ok(i64::from_le_bytes(time))
    }

    /// The slot the RPC has confirmed most recently.
    pub async fn slot(&self) -> Result<u64> {
        Ok(self.rpc.get_slot().await?)
    }

    /// The newest entry of the SlotHashes sysvar, as the latest confirmed
    /// block has it: a recent slot and its hash.
    pub async fn newest_slot_hash(&self) -> Result<(u64, [u8; 32])> {
        let account = self.sysvar(&SLOT_HASHES_SYSVAR).await?;
        newest_slot_hash(&account.data)
    }

    async fn sysvar(&self, address: &Pubkey) -> Result<Account> {
        self.accounts(&[*address])
            .await?
            .remove(address)
            .with_context(|| format!("the cluster has no sysvar {address}"))
    }

    /// The transaction `signature`, which landed, as the cluster recorded
    /// it.
    pub async fn landed(&self, signature: &Signature) -> Result<Landed> {
        let config = RpcTransactionConfig {
            encoding: Some(UiTransactionEncoding::Base64),
            commitment: Some(CommitmentConfig::confirmed()),
            max_supported_transaction_version: Some(0),
        };
        let mut attempts = 0;
        let found = loop {
            match self
                .rpc
                .get_transaction_with_config(signature, config)
                .await
            {
                Ok(found) => break found,
                Err(_) if attempts < LANDED_ATTEMPTS => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Err(err) => {
                    return Err(err).with_context(|| format!("reading {signature} back"));
                }
            }
        };
        self.seen.fetch_max(found.slot, Ordering::Relaxed);
        let meta = found
            .transaction
            .meta
            .with_context(|| format!("the RPC has no status for {signature}"))?;
        let transaction = found
            .transaction
            .transaction
            .decode()
            .with_context(|| format!("{signature} came back in an encoding it can't decode"))?;
        // `send` lands legacy transactions, which name every account.
        let keys = transaction.message.static_account_keys();
        let balances = keys
            .iter()
            .zip(meta.pre_balances.iter().zip(&meta.post_balances))
            .map(|(key, (&before, &after))| (*key, (before, after)))
            .collect();
        let inner: Option<Vec<UiInnerInstructions>> = meta.inner_instructions.into();
        let mut inner_instructions = Vec::new();
        for instruction in inner.into_iter().flatten().flat_map(|set| set.instructions) {
            let UiInstruction::Compiled(instruction) = instruction else {
                bail!("{signature} came back with a parsed inner instruction");
            };
            let program = *keys
                .get(usize::from(instruction.program_id_index))
                .with_context(|| format!("{signature} names a program it doesn't have"))?;
            let data = bs58::decode(&instruction.data)
                .into_vec()
                .with_context(|| format!("{signature} has an inner instruction out of base58"))?;
            inner_instructions.push((program, data));
        }
        Ok(Landed {
            signature: *signature,
            balances,
            inner_instructions,
            fee: meta.fee,
        })
    }

    /// Lands `instructions`, paid by the payer and signed by it and whichever
    /// of `signers` the instructions name.
    pub async fn send(
        &self,
        instructions: &[Instruction],
        signers: &[Keypair],
    ) -> Result<Signature> {
        let units = self.simulate(instructions, signers).await?;
        let limit = u32::try_from(units + units / 5 + 1_000).unwrap_or(MAX_COMPUTE_UNITS);
        let mut all = vec![ComputeBudgetInstruction::set_compute_unit_limit(
            limit.min(MAX_COMPUTE_UNITS),
        )];
        all.extend_from_slice(instructions);

        for _ in 0..SEND_ATTEMPTS {
            let (blockhash, last_valid_block_height) = self
                .rpc
                .get_latest_blockhash_with_commitment(CommitmentConfig::confirmed())
                .await?;
            // For `never_landed`: what the payer holds before the send, and a
            // slot that is final by then.
            let balance = self.rpc.get_balance(&self.payer().pubkey()).await?;
            let sent_after = self
                .rpc
                .get_slot_with_commitment(CommitmentConfig::finalized())
                .await?;
            let message =
                Message::new_with_blockhash(&all, Some(&self.payer().pubkey()), &blockhash);
            let transaction = self.sign(message, signers)?;
            let signature = self
                .rpc
                .send_transaction_with_config(
                    &transaction,
                    RpcSendTransactionConfig {
                        skip_preflight: true,
                        ..RpcSendTransactionConfig::default()
                    },
                )
                .await?;
            // Re-signing is safe only once the transaction can no longer land
            // and never did; otherwise both could land.
            let deadline = Instant::now() + Duration::from_secs(120);
            loop {
                tokio::time::sleep(POLL).await;
                // An RPC error here is transient (a rate limit, a timeout).
                if let Ok(response) = self.rpc.get_signature_statuses(&[signature]).await {
                    if let Some(status) = response.value.into_iter().flatten().next() {
                        if let Some(err) = status.err {
                            bail!("{signature} failed: {err}");
                        }
                        if status.satisfies_commitment(CommitmentConfig::confirmed()) {
                            return Ok(signature);
                        }
                    }
                }
                if self
                    .never_landed(&signature, last_valid_block_height, balance, sent_after)
                    .await
                {
                    break;
                }
                if Instant::now() > deadline {
                    bail!(
                        "{signature} is unresolved: it isn't confirmed, and the finalized chain \
                         doesn't rule it out. Rerun in a minute: apply skips whatever landed"
                    );
                }
            }
        }
        bail!("not confirmed with {SEND_ATTEMPTS} blockhashes")
    }

    /// Whether the transaction `signature`, whose blockhash is valid up to
    /// `last_valid_block_height`, can no longer land and never did. `balance`
    /// is what its payer held before it was sent, and `sent_after` a slot that
    /// was final by then.
    ///
    /// The finalized chain has to say three things. Whichever node answers,
    /// none is on a fork there, and one that lags is at an earlier slot.
    /// - It is past the blockhash's last block, so nothing lands any more.
    /// - From that slot on, the payer's signatures since `sent_after` don't
    ///   include this one: the transaction is nowhere on the chain.
    /// - From that slot on, the payer holds `balance`, although every
    ///   transaction costs its payer a fee. This is the weaker proof, since a
    ///   deposit or a rollback can leave the balance whole, but it doesn't
    ///   depend on the RPC's transaction history.
    ///
    /// A missing status proves less: a node on a fork without the transaction
    /// has none either.
    async fn never_landed(
        &self,
        signature: &Signature,
        last_valid_block_height: u64,
        balance: u64,
        sent_after: u64,
    ) -> bool {
        let (payer, finalized) = (self.payer().pubkey(), CommitmentConfig::finalized());
        // An RPC error in any of these calls is transient (a rate limit, a
        // timeout): the answer is "not yet".
        let Ok(expiry) = self.rpc.get_epoch_info_with_commitment(finalized).await else {
            return false;
        };
        if expiry.block_height <= last_valid_block_height {
            return false;
        }
        let unpaid = self
            .rpc
            .get_balance_with_commitment(&payer, finalized)
            .await
            .is_ok_and(|now| now.context.slot >= expiry.absolute_slot && now.value == balance);
        if !unpaid {
            return false;
        }
        let config = RpcSignaturesForAddressConfig {
            limit: Some(SIGNATURES_PER_CALL),
            commitment: Some(finalized),
            min_context_slot: Some(expiry.absolute_slot),
            ..RpcSignaturesForAddressConfig::default()
        };
        let Ok(history) = self
            .rpc
            .send::<Vec<RpcConfirmedTransactionStatusWithSignature>>(
                RpcRequest::GetSignaturesForAddress,
                json!([payer.to_string(), config]),
            )
            .await
        else {
            return false;
        };
        // Newest first. The list is whole if it ends, or reaches back to
        // `sent_after`: the transaction can only be in a later slot.
        let whole = history.len() < SIGNATURES_PER_CALL
            || history
                .last()
                .is_some_and(|oldest| oldest.slot <= sent_after);
        let signature = signature.to_string();
        whole && history.iter().all(|entry| entry.signature != signature)
    }

    /// Compute units the instructions use, with the maximum budget. A failure
    /// here stops the run with the program's logs.
    async fn simulate(&self, instructions: &[Instruction], signers: &[Keypair]) -> Result<u64> {
        let mut all = vec![ComputeBudgetInstruction::set_compute_unit_limit(
            MAX_COMPUTE_UNITS,
        )];
        all.extend_from_slice(instructions);
        let blockhash = self.rpc.get_latest_blockhash().await?;
        let message = Message::new_with_blockhash(&all, Some(&self.payer().pubkey()), &blockhash);
        let transaction = self.sign(message, signers)?;
        let result = self
            .fresh(async || {
                self.rpc
                    .simulate_transaction_with_config(
                        &transaction,
                        RpcSimulateTransactionConfig {
                            sig_verify: false,
                            replace_recent_blockhash: true,
                            commitment: Some(CommitmentConfig::confirmed()),
                            min_context_slot: self.min_context_slot(),
                            ..RpcSimulateTransactionConfig::default()
                        },
                    )
                    .await
            })
            .await?
            .value;
        if let Some(err) = result.err {
            bail!(
                "simulation failed: {err}\n{}",
                result.logs.unwrap_or_default().join("\n")
            );
        }
        result
            .units_consumed
            .context("the simulation reported no compute units")
    }

    /// Signs with the payer and the `signers` the message asks for.
    fn sign(&self, message: Message, signers: &[Keypair]) -> Result<VersionedTransaction> {
        let required = &message.account_keys[..usize::from(message.header.num_required_signatures)];
        let mut keys: Vec<&Keypair> = vec![self.payer()];
        for key in required.iter().skip(1) {
            let signer = signers
                .iter()
                .find(|signer| signer.pubkey() == *key)
                .with_context(|| format!("no key to sign for {key}"))?;
            keys.push(signer);
        }
        Ok(VersionedTransaction::try_new(
            VersionedMessage::Legacy(message),
            &keys,
        )?)
    }
}

/// Whether the RPC's node refused a request for a slot it hasn't reached.
fn lags(err: &ClientErrorKind) -> bool {
    matches!(
        err,
        ClientErrorKind::RpcError(RpcError::RpcResponseError { code, .. })
            if *code == JSON_RPC_SERVER_ERROR_MIN_CONTEXT_SLOT_NOT_REACHED
    )
}

/// The newest entry of the SlotHashes sysvar's `data`: the number of its
/// entries as a `u64`, then the entries from the newest slot down, each a
/// slot as a little-endian `u64` and its 32-byte hash.
fn newest_slot_hash(data: &[u8]) -> Result<(u64, [u8; 32])> {
    let (count, entries) = data
        .split_first_chunk::<8>()
        .context("a SlotHashes sysvar without its length")?;
    if u64::from_le_bytes(*count) == 0 {
        bail!("the SlotHashes sysvar has no entry yet");
    }
    let (slot, rest) = entries
        .split_first_chunk::<8>()
        .context("a SlotHashes sysvar shorter than its first entry")?;
    let hash = rest
        .first_chunk::<32>()
        .context("a SlotHashes sysvar shorter than its first entry")?;
    Ok((u64::from_le_bytes(*slot), *hash))
}

#[cfg(test)]
mod tests {
    use {super::*, serde_json::Value, solana_rpc_client::mock_sender::MocksMap};

    #[test]
    fn the_newest_slot_hash_is_the_sysvars_first_entry() {
        let mut data = 2u64.to_le_bytes().to_vec();
        for (slot, byte) in [(41u64, 7u8), (40, 9)] {
            data.extend_from_slice(&slot.to_le_bytes());
            data.extend_from_slice(&[byte; 32]);
        }
        assert_eq!(newest_slot_hash(&data).unwrap(), (41, [7; 32]));
        assert!(newest_slot_hash(&0u64.to_le_bytes()).is_err());
        assert!(newest_slot_hash(&data[..40]).is_err());
    }

    /// The last block height at which the mock RPC's blockhashes are valid.
    const LAST_VALID: u64 = 100;
    /// The finalized slot at which the mock RPC is past it.
    const FINALIZED: u64 = 500;
    /// The finalized slot before the payer sends, and what it holds then.
    const SENT_AFTER: u64 = 1;
    const BALANCE: u64 = 1_000_000;

    /// A poll that finds no status, and what the finalized chain says then:
    /// its block height, the payer's balance at `slot`, and the payer's
    /// signatures.
    #[derive(Clone, Copy)]
    struct Unseen {
        block_height: u64,
        slot: u64,
        balance: u64,
        history: History,
    }

    /// The payer's finalized signatures, as far as one call lists them.
    #[derive(Clone, Copy)]
    enum History {
        /// None since `SENT_AFTER`.
        Empty,
        /// The transaction.
        Lists(Signature),
        /// A full page of others, all since `SENT_AFTER`: there may be more.
        Cut,
        /// A full page of others that reaches back to `SENT_AFTER`.
        Long,
    }

    fn blockhash(seed: u8) -> Value {
        json!({
            "context": { "slot": SENT_AFTER },
            "value": {
                "blockhash": Pubkey::new_from_array([seed; 32]).to_string(),
                "lastValidBlockHeight": LAST_VALID,
            },
        })
    }

    fn balance(slot: u64, lamports: u64) -> Value {
        json!({ "context": { "slot": slot }, "value": lamports })
    }

    fn statuses(status: Value) -> Value {
        json!({ "context": { "slot": FINALIZED }, "value": [status] })
    }

    fn history(history: History) -> Value {
        let entry = |signature: Signature, slot: u64| {
            json!({
                "signature": signature.to_string(),
                "slot": slot,
                "err": null,
                "memo": null,
                "blockTime": null,
                "confirmationStatus": "finalized",
            })
        };
        let other = Signature::default();
        let mut page = vec![entry(other, SENT_AFTER + 1); SIGNATURES_PER_CALL];
        match history {
            History::Empty => page.clear(),
            History::Lists(signature) => page = vec![entry(signature, SENT_AFTER + 1)],
            History::Cut => {}
            History::Long => page[SIGNATURES_PER_CALL - 1] = entry(other, SENT_AFTER),
        }
        json!(page)
    }

    /// Sends a transfer through a mock RPC whose polls find no status, as
    /// `unseen` lists, and then the transaction finalized. The first
    /// transaction gets blockhash 2, a re-signed one blockhash 3.
    async fn send(payer: &Keypair, unseen: Vec<Unseen>) -> Result<Signature> {
        let mut mocks = MocksMap::default();
        mocks.insert(
            RpcRequest::SimulateTransaction,
            json!({ "context": { "slot": SENT_AFTER }, "value": { "unitsConsumed": 150 } }),
        );
        // The simulation takes blockhash 1.
        for seed in 1..=3 {
            mocks.insert(RpcRequest::GetLatestBlockhash, blockhash(seed));
        }
        // Before each of the two sends.
        for _ in 0..2 {
            mocks.insert(RpcRequest::GetSlot, json!(SENT_AFTER));
        }
        mocks.insert(RpcRequest::GetBalance, balance(SENT_AFTER, BALANCE));
        for poll in unseen {
            mocks.insert(RpcRequest::GetSignatureStatuses, statuses(Value::Null));
            mocks.insert(
                RpcRequest::GetEpochInfo,
                json!({
                    "epoch": 1,
                    "slotIndex": 68,
                    "slotsInEpoch": 432,
                    "absoluteSlot": FINALIZED,
                    "blockHeight": poll.block_height,
                }),
            );
            mocks.insert(RpcRequest::GetBalance, balance(poll.slot, poll.balance));
            mocks.insert(RpcRequest::GetSignaturesForAddress, history(poll.history));
        }
        mocks.insert(
            RpcRequest::GetSignatureStatuses,
            statuses(json!({
                "slot": 400,
                "confirmations": null,
                "status": { "Ok": null },
                "err": null,
                "confirmationStatus": "finalized",
            })),
        );
        // A re-signed transaction starts from the same balance.
        mocks.insert(RpcRequest::GetBalance, balance(SENT_AFTER, BALANCE));
        let chain = Chain {
            rpc: RpcClient::new_mock_with_mocks_map("succeeds", mocks),
            payer: Some(payer.insecure_clone()),
            seen: AtomicU64::new(0),
        };
        let transfer = solana_system_interface::instruction::transfer(
            &payer.pubkey(),
            &Pubkey::new_from_array([9; 32]),
            1,
        );
        chain.send(&[transfer], &[]).await
    }

    #[tokio::test]
    async fn send_resigns_only_once_the_finalized_chain_rules_the_transaction_out() -> Result<()> {
        let payer = Keypair::new();
        let first = send(&payer, vec![]).await?;
        // Expired, the transaction not among the payer's signatures, and the
        // payer's balance whole at the expiry: all it takes.
        let gone = Unseen {
            block_height: LAST_VALID + 1,
            slot: FINALIZED,
            balance: BALANCE,
            history: History::Empty,
        };
        let with = |history| Unseen { history, ..gone };
        let (unexpired, listed, cut, paid, behind, nowhere, long) = tokio::try_join!(
            // The blockhash is still valid: the transaction can land.
            send(
                &payer,
                vec![Unseen {
                    block_height: LAST_VALID,
                    ..gone
                }]
            ),
            // The transaction is on the chain, though the balance is whole, as
            // after a deposit or the rollback of an earlier fee: it landed.
            send(&payer, vec![with(History::Lists(first))]),
            // The signatures don't reach back to the send: it may be among
            // the older ones.
            send(&payer, vec![with(History::Cut)]),
            // The payer paid a fee: it landed.
            send(
                &payer,
                vec![Unseen {
                    balance: BALANCE - 5_000,
                    ..gone
                }]
            ),
            // The balance is from before the expiry: it can still change.
            send(
                &payer,
                vec![Unseen {
                    slot: FINALIZED - 1,
                    ..gone
                }]
            ),
            send(&payer, vec![gone]),
            send(&payer, vec![with(History::Long)]),
        )?;
        // The same signature means the same blockhash: no second transaction.
        assert_eq!(unexpired, first);
        assert_eq!(listed, first);
        assert_eq!(cut, first);
        assert_eq!(paid, first);
        assert_eq!(behind, first);
        assert_ne!(nowhere, first);
        assert_ne!(long, first);
        Ok(())
    }
}
