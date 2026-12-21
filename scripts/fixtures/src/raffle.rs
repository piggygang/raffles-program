//! The fixture raffle: a raffle of the fixture set's, from its create to its
//! close, as its creator, its entrants, a crank and its winner take it on a
//! cluster. It is the devnet deploy's acceptance (PIG-155), and the loop of
//! the program's `lifecycle::a_raffle_lives_from_its_create_to_its_close` on
//! a cluster:
//!
//! 1. The creator creates it, with one Test Prize Token in escrow and the
//!    draw fee in its vault.
//! 2. Three wallets enter stand-ins of the three collections, one of them a
//!    pig of each, for the Full Gang bonus.
//! 3. Once it has ended, the crank requests its draw. ORAO answers: on devnet
//!    its own authorities, on a local validator keys of the localnet seed in
//!    their place. Without an answer, the crank asks again.
//! 4. The crank records the winner, and the winner claims the prize.
//! 5. The winner hands the prize back to the creator, so that the fixture set
//!    is as `apply` left it.
//! 6. The crank closes the entry accounts, whose rent goes back to their
//!    wallets, then the raffle with its escrow and its vault, whose lamports
//!    go back to the creator.
//!
//! Each actor pays for its own transactions. Each step checks what the
//! program says it did, in its event, and what it did, in the accounts and
//! the balances. A run picks a raffle up in whatever state it is: `--nonce`
//! resumes one that a run left behind. The close of the raffle comes last,
//! since nothing can be resumed after it. A raffle that ended before every
//! wallet entered goes to its close too, one without any entry by the crank's
//! reclaim of its prize, and the run then fails: it shows less than the
//! acceptance asks for.

use {
    crate::{
        chain::{Chain, Landed},
        keys::Keys,
        orao::{self, Answer},
        program::{
            self, event, Entry, EntryAccount, Nft, ACTIVE, CANCELLED, DRAWING, DRAWN, SETTLED,
        },
        spec::{holder, Pigs, Spec, Token, Wallet},
        Cluster,
    },
    anyhow::{bail, ensure, Context, Result},
    mpl_core::accounts::BaseAssetV1,
    orao_solana_vrf::state::NetworkState,
    raffles_client::{
        accounts::{Config, EntryPosition, Raffle},
        anchor_lang::AccountDeserialize,
        constants::{DRAW_FEE_REQUESTS, FULL_GANG, VRF_RETRY_TIMEOUT_SLOTS},
        draw_seed, pda,
        types::RaffleTerms,
        winner_index,
    },
    solana_keypair::Keypair,
    solana_program_pack::Pack,
    solana_pubkey::Pubkey,
    solana_signer::Signer,
    spl_token_interface::{
        instruction as token_instruction,
        state::{Account as TokenAccount, AccountState},
    },
    std::{
        collections::{HashMap, HashSet},
        time::{Duration, Instant},
    },
};

/// The rules document of every fixture raffle: its sha256 is the raffle's
/// `rules_hash`, and `RULES_URI` is where it is published.
const RULES: &[u8] = include_bytes!("../raffle-rules.md");
const RULES_URI: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/raw/main/scripts/fixtures/raffle-rules.md"
);
const DESCRIPTION: &str = "Test pigs, a test token and a test cluster's SOL: nothing of value.";

/// The wallets that enter, each with how many pigs of which collections:
/// the first ones the fixture set gives it. The full-gang holder enters a
/// pig of each collection, for the Full Gang bonus, and the whale's two
/// collections earn none. Both kinds of pig are entered: Token Metadata's
/// and Core's.
const ENTRANTS: [(Wallet, &[(Pigs, usize)]); 3] = [
    (Wallet::SingleHolder, &[(Pigs::SolGang, 1)]),
    (
        Wallet::FullGangHolder,
        &[
            (Pigs::SolGang, 2),
            (Pigs::GirlGang, 1),
            (Pigs::PiggyGang, 1),
        ],
    ),
    (Wallet::Whale, &[(Pigs::GirlGang, 2), (Pigs::PiggyGang, 2)]),
];

/// The prize: one whole token of the fixture set's.
const PRIZE_TOKENS: u64 = 1;
/// The seconds from the create to the end that `--duration` gives by
/// default: time for the three claims to land.
pub const DURATION: u32 = 120;
/// What a run leaves over `Config`'s shortest duration, for the create to
/// land after the run reads the time.
const LANDING: u32 = 30;
/// How often a run looks at the cluster while it waits.
const POLL: Duration = Duration::from_secs(2);
/// How long a run waits for ORAO's answer before it stops. A rerun with
/// `--nonce` waits again.
const PATIENCE: Duration = Duration::from_secs(20 * 60);
/// The entry accounts that one close takes, each with its wallet: they fit
/// a transaction.
const CLOSE_BATCH: usize = 10;

/// Takes the fixture raffle of `nonce`, a new one without it, from where it
/// is to its close.
pub async fn run(
    chain: &Chain,
    keys: &Keys,
    spec: &Spec,
    cluster: Cluster,
    nonce: Option<u64>,
    duration: u32,
) -> Result<()> {
    let creator = Wallet::Creator.keypair(keys);
    let resumed = nonce.is_some();
    let nonce = match nonce {
        Some(nonce) => nonce,
        None => u64::try_from(chain.time().await?).context("a cluster time before 1970")?,
    };
    let run = Run {
        chain,
        keys,
        cluster,
        raffle: pda::raffle(&creator.pubkey(), nonce).0,
        creator,
        crank: Wallet::Crank.keypair(keys),
        network: orao::network_state(chain).await?,
    };
    let existing = program::read_raffle(chain, &run.raffle).await?;
    match (&existing, resumed) {
        (None, true) => bail!(
            "the creator has no raffle of nonce {nonce}: it is closed already, or was never \
             created. `fixtures check` says whether the creator has all of its tokens"
        ),
        (Some(_), false) => bail!(
            "another run has just created the raffle of nonce {nonce}, which is the cluster's \
             time: run `raffle` again for one of your own"
        ),
        _ => {}
    }
    let taken_on_from = existing.as_ref().map(|raffle| state_name(raffle.state));

    let mut raffle = match existing {
        Some(raffle) => {
            run.announce(nonce);
            raffle
        }
        None => {
            let prize_mint = keys.address(&spec.token.label);
            let config = run.config_for_a_create(&prize_mint).await?;
            run.announce(nonce);
            let duration = duration.max(config.min_duration.saturating_add(LANDING));
            ensure!(
                duration <= config.max_duration,
                "Config allows a raffle {} s at the most",
                config.max_duration
            );
            let amount = PRIZE_TOKENS * 10u64.pow(u32::from(spec.token.decimals));
            run.create(prize_mint, amount, nonce, duration, &config)
                .await?;
            run.read().await?
        }
    };
    let mut all_in = false;
    loop {
        // The receipts are all there until the closes, which come once the
        // raffle is settled.
        all_in =
            all_in || entrants_are_in(keys, &program::entry_accounts(chain, &run.raffle).await?)?;
        match raffle.state {
            ACTIVE => {
                run.enter(&raffle).await?;
                run.wait_for_the_end(raffle.end_ts).await?;
                // Read after the end: until then others can enter too.
                raffle = run.read().await?;
                if raffle.total_entries > 0 {
                    run.request(&raffle).await?;
                } else {
                    run.reclaim_prize(&raffle).await?;
                }
            }
            DRAWING => {
                let randomness = run.answer().await?;
                run.fulfill(&run.read().await?, randomness).await?;
            }
            DRAWN => run.claim_prize(&raffle).await?,
            SETTLED => {
                // A raffle without an entry has no winner.
                if raffle.winner != Pubkey::default() {
                    run.return_prize(&raffle, &spec.token).await?;
                }
                run.close_entry_accounts().await?;
                let raffle = run.read().await?;
                run.close(&raffle).await?;
                let whole = all_entries(raffle.full_gang_bonus)?;
                ensure!(
                    all_in,
                    "the raffle is closed, but it doesn't accept a deploy: the run didn't find a \
                     receipt for every pig that its wallets enter. They make {whole} entries, and \
                     the raffle had {}: it ended too soon, or its receipts were closing before \
                     this run took it on. Run `raffle` again",
                    raffle.total_entries
                );
                println!(
                    "The fixture raffle went from its create to its close on {}.",
                    cluster.name()
                );
                if let Some(state) = taken_on_from {
                    println!(
                        "This run took it on from {state}, and checked the steps from there. The \
                         ones before are in the output of the run that sent them."
                    );
                }
                return Ok(());
            }
            CANCELLED => bail!(
                "the raffle is cancelled: its prize is the creator's to reclaim, and the closes \
                 anyone's"
            ),
            state => bail!("the raffle is in a state this run doesn't know: {state}"),
        }
        raffle = run.read().await?;
    }
}

struct Run<'a> {
    chain: &'a Chain,
    keys: &'a Keys,
    cluster: Cluster,
    raffle: Pubkey,
    creator: Keypair,
    crank: Keypair,
    network: NetworkState,
}

impl Run<'_> {
    fn announce(&self, nonce: u64) {
        println!(
            "The fixture raffle {} on {}: the creator {}'s, of nonce {nonce}. `raffle --nonce \
             {nonce}` picks it up where a run left it.",
            self.raffle,
            self.cluster.name(),
            self.creator.pubkey(),
        );
    }

    /// `Config`, for a new raffle, which has to be as `fixtures config` leaves
    /// it. A raffle that exists needs nothing of it: it has its own rules, cap
    /// and bonus, and a pause stops only its claims and its draw requests,
    /// which the program refuses itself.
    async fn config_for_a_create(&self, prize_mint: &Pubkey) -> Result<Config> {
        let config = program::read_config(self.chain)
            .await?
            .context("the program has no Config on this cluster: run `fixtures config` first")?;
        ensure!(!config.paused, "the program is paused");
        ensure!(
            program::same(
                &config.membership_rules,
                &program::membership_rules(self.keys)
            ),
            "Config's membership rules aren't the fixture set's: run `fixtures config`"
        );
        let entries = [
            pda::creator_entry(&self.creator.pubkey()).0,
            pda::prize_entry(program::PRIZE_MINT, prize_mint).0,
        ];
        ensure!(
            program::owned(self.chain, &entries).await?.len() == entries.len(),
            "the creator isn't registered, or the prize token isn't allowlisted: run `fixtures \
             config`"
        );
        Ok(config)
    }

    async fn read(&self) -> Result<Raffle> {
        program::read_raffle(self.chain, &self.raffle)
            .await?
            .with_context(|| format!("the raffle {} is gone", self.raffle))
    }

    /// The creator's create: the prize into escrow, and the draw fee into
    /// the vault.
    async fn create(
        &self,
        prize_mint: Pubkey,
        amount: u64,
        nonce: u64,
        duration: u32,
        config: &Config,
    ) -> Result<()> {
        let creator = self.creator.pubkey();
        // The end counts from each attempt: from the first one it could be
        // nearer than `Config` allows by the second.
        let (landed, end_ts) = program::send_built(self.chain, &self.creator, async || {
            let end_ts = self.chain.time().await? + i64::from(duration);
            let terms = RaffleTerms {
                end_ts,
                entry_cap: config.entry_cap,
                full_gang_bonus: config.full_gang_bonus,
                rules_hash: rules_hash(),
                rules_uri: RULES_URI.into(),
                title: format!("Fixture raffle {nonce}"),
                description: DESCRIPTION.into(),
            };
            let create = program::create_raffle(creator, nonce, prize_mint, amount, terms);
            Ok((create, end_ts))
        })
        .await?;
        let created = event!(landed, RaffleCreated)?;
        ensure!(
            (created.raffle, created.creator, created.nonce) == (self.raffle, creator, nonce)
                && (created.prize_mint, created.prize_amount) == (prize_mint, amount)
                && created.end_ts == end_ts
                && created.rules_hash == rules_hash(),
            "RaffleCreated isn't the create's"
        );
        let raffle = self.read().await?;
        ensure!(raffle.state == ACTIVE, "the raffle isn't Active");
        let escrow = pda::token_escrow(&self.raffle, &prize_mint).0;
        ensure!(
            self.tokens(&escrow).await? == amount,
            "the escrow doesn't hold the prize"
        );
        let (before, after) = landed.balance(&pda::vault(&self.raffle).0)?;
        ensure!(
            after.checked_sub(before) == Some(created.draw_fee_lamports)
                && raffle.draw_fee_lamports == created.draw_fee_lamports,
            "the vault didn't take the draw fee"
        );
        println!(
            "create_raffle: {amount} base units of the prize token in escrow, a draw fee of {} \
             lamports in the vault, the end in {duration} s  {}",
            created.draw_fee_lamports, landed.signature
        );
        Ok(())
    }

    /// Each entrant's claim, of its pigs that the raffle doesn't have yet:
    /// a claim lands whole, so a rerun finds all of a wallet's or none.
    async fn enter(&self, raffle: &Raffle) -> Result<()> {
        let mut total = raffle.total_entries;
        for (wallet, collections) in ENTRANTS {
            let keypair = wallet.keypair(self.keys);
            let address = keypair.pubkey();
            let pigs = pigs(self.keys, wallet, collections)?;
            let receipts: Vec<Pubkey> = pigs
                .iter()
                .map(|(_, nft)| pda::entry_receipt(&self.raffle, &nft.nft).0)
                .collect();
            let entered = program::owned(self.chain, &receipts).await?;
            let (labels, nfts): (Vec<String>, Vec<Nft>) = pigs
                .into_iter()
                .zip(&receipts)
                .filter(|(_, receipt)| !entered.contains_key(receipt))
                .map(|(pig, _)| pig)
                .unzip();
            if nfts.is_empty() {
                continue;
            }
            if self.chain.time().await? >= raffle.end_ts {
                println!(
                    "The raffle ended before {} entered: the run takes it to its close, and fails \
                     there.",
                    wallet.label()
                );
                break;
            }
            self.check_holdings(&address, &labels, &nfts).await?;

            let position = pda::entry_position(&self.raffle, &address).0;
            let positions = program::owned(self.chain, &[position]).await?;
            let (seen, awarded) = match positions.get(&position) {
                Some(account) => {
                    let position = EntryPosition::try_deserialize(&mut account.data.as_slice())?;
                    (position.collections_seen, position.bonus_awarded)
                }
                None => (0, false),
            };
            let seen = nfts
                .iter()
                .fold(seen, |seen, nft| seen | (1 << nft.rule_index));
            let bonus = if seen == FULL_GANG && !awarded {
                raffle.full_gang_bonus
            } else {
                0
            };
            let count = u8::try_from(nfts.len())? + bonus;

            let landed = program::send(
                self.chain,
                &keypair,
                program::claim_entries(address, self.raffle, &nfts),
            )
            .await?;
            let claimed = event!(landed, EntriesClaimed)?;
            let entered: Vec<Pubkey> = nfts.iter().map(|nft| nft.nft).collect();
            // Not at `total` exactly: another wallet can enter in between.
            ensure!(
                (claimed.raffle, claimed.wallet) == (self.raffle, address)
                    && claimed.nfts == entered
                    && claimed.range.start >= total
                    && claimed.range.count == count
                    && claimed.bonus_entries == bonus
                    && claimed.total_entries == claimed.range.start + u32::from(count),
                "EntriesClaimed isn't {}'s claim of {}",
                wallet.label(),
                labels.join(", ")
            );
            total = claimed.total_entries;
            let bonus = if bonus > 0 {
                format!(" and the Full Gang bonus of {bonus}")
            } else {
                String::new()
            };
            println!(
                "claim_entries: {} enters {}{bonus}, entries {} to {}  {}",
                wallet.label(),
                labels.join(", "),
                claimed.range.start,
                total - 1,
                landed.signature
            );
        }
        Ok(())
    }

    /// Refuses a pig that isn't where the fixture set puts it, or that the
    /// claim would refuse: a token account of the wallet's own with the one
    /// token, neither frozen nor delegated, or a Core asset it owns.
    async fn check_holdings(&self, wallet: &Pubkey, labels: &[String], nfts: &[Nft]) -> Result<()> {
        let held: Vec<Pubkey> = nfts.iter().map(|nft| nft.accounts[0]).collect();
        let accounts = self.chain.accounts(&held).await?;
        for (label, address) in labels.iter().zip(&held) {
            let holds = accounts.get(address).is_some_and(|account| {
                if account.owner == spl_token_interface::ID {
                    TokenAccount::unpack(&account.data).is_ok_and(|token| {
                        token.owner == *wallet
                            && token.amount == 1
                            && token.state == AccountState::Initialized
                            && token.delegate.is_none()
                    })
                } else {
                    account.owner == mpl_core::ID
                        && BaseAssetV1::from_bytes(&account.data)
                            .is_ok_and(|asset| asset.owner == *wallet)
                }
            });
            ensure!(
                holds,
                "{wallet} doesn't hold {label} as the fixture set has it: `fixtures apply` \
                 returns the pigs that wandered"
            );
        }
        Ok(())
    }

    async fn wait_for_the_end(&self, end_ts: i64) -> Result<()> {
        let mut told = false;
        loop {
            let left = end_ts - self.chain.time().await?;
            if left <= 0 {
                return Ok(());
            }
            if !told {
                println!("Waiting {left} s for the raffle's end.");
                told = true;
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// The crank's draw request: the raffle's first, or a later one for a
    /// request that nobody answered. The vault pays ORAO.
    async fn request(&self, raffle: &Raffle) -> Result<()> {
        let number = raffle.vrf_requests + 1;
        let previous = (raffle.vrf_requests > 0).then_some(raffle.vrf_seed);
        let treasury = self.network.config.treasury;
        // Each attempt names a slot of its own: the program takes one for about
        // as long as a blockhash lives, and a second attempt comes after that.
        let (landed, (slot, seed)) = program::send_built(self.chain, &self.crank, async || {
            let (slot, slot_hash) = self.chain.newest_slot_hash().await?;
            let seed = draw_seed(&self.raffle, number, &slot_hash);
            let request =
                program::request_draw(self.raffle, slot, &seed, treasury, previous.as_ref());
            Ok((request, (slot, seed)))
        })
        .await?;
        let requested = event!(landed, DrawRequested)?;
        let request = pda::vrf_request(&seed).0;
        ensure!(
            requested.raffle == self.raffle
                && (requested.vrf_requests, requested.vrf_seed) == (number, seed)
                && requested.vrf_request == request
                && requested.vrf_requested_slot >= slot
                && requested.total_entries == raffle.total_entries,
            "DrawRequested isn't the request's"
        );
        // The vault paid ORAO's fee and the request account's rent, and the
        // crank only its transaction's fee.
        let (_, rent) = landed.balance(&request)?;
        let (before, after) = landed.balance(&treasury)?;
        let fee = after.saturating_sub(before);
        let (before, after) = landed.balance(&pda::vault(&self.raffle).0)?;
        let paid = before.saturating_sub(after);
        ensure!(
            fee == self.network.config.request_fee && paid == fee + rent,
            "the vault paid {paid} lamports, and the treasury had {fee}: not ORAO's fee of {} \
             and the request's rent of {rent}",
            self.network.config.request_fee
        );
        paid_its_fee(&landed, &self.crank.pubkey())?;
        println!(
            "request_draw: request {number}, ORAO's {request}, by the crank  {}",
            landed.signature
        );
        Ok(())
    }

    /// ORAO's answer to the raffle's latest request, once a quorum of its
    /// authorities has given it. On a local validator the run gives it. A
    /// request that nobody answers within `VRF_RETRY_TIMEOUT_SLOTS` is asked
    /// again, as often as the draw fee pays for.
    async fn answer(&self) -> Result<[u8; 64]> {
        let quorum = orao::quorum(&self.network);
        let deadline = Instant::now() + PATIENCE;
        let mut told = None;
        loop {
            let raffle = self.read().await?;
            ensure!(raffle.state == DRAWING, "the raffle isn't Drawing");
            if self.cluster == Cluster::Localnet {
                orao::answer_on_localnet(self.chain, self.keys, &raffle.vrf_seed).await?;
            }
            let answer = orao::answer(self.chain, &raffle.vrf_seed)
                .await?
                .context("ORAO has no account for the raffle's request")?;
            let answers = match answer {
                Answer::Fully(randomness) => return Ok(randomness),
                Answer::Partly(answers) => answers,
                Answer::None => {
                    let retry = raffle.vrf_requested_slot + VRF_RETRY_TIMEOUT_SLOTS;
                    if self.chain.slot().await? >= retry {
                        ensure!(
                            raffle.vrf_requests < u32::from(DRAW_FEE_REQUESTS),
                            "ORAO answered none of the {} requests that the draw fee pays for",
                            raffle.vrf_requests
                        );
                        println!(
                            "ORAO answered nothing in {VRF_RETRY_TIMEOUT_SLOTS} slots: the crank \
                             asks again."
                        );
                        self.request(&raffle).await?;
                        told = None;
                        continue;
                    }
                    0
                }
            };
            if told != Some((raffle.vrf_requests, answers)) {
                println!(
                    "Waiting for ORAO's answer to request {}: {answers} of the {quorum} \
                     authorities that make a quorum have answered.",
                    raffle.vrf_requests
                );
                told = Some((raffle.vrf_requests, answers));
            }
            ensure!(
                Instant::now() < deadline,
                "ORAO hasn't answered in {} minutes. A rerun with --nonce waits again, and asks \
                 again once it may",
                PATIENCE.as_secs() / 60
            );
            tokio::time::sleep(POLL).await;
        }
    }

    /// The crank's record of the winner: the position whose ranges hold the
    /// entry that ORAO's randomness draws.
    async fn fulfill(&self, raffle: &Raffle, randomness: [u8; 64]) -> Result<()> {
        let index = winner_index(&randomness, raffle.total_entries)
            .context("a raffle without an entry has no winner")?;
        let entries = program::entry_accounts(self.chain, &self.raffle).await?;
        let winner = entries
            .iter()
            .find(|account| match &account.entry {
                Entry::Position(position) => program::holds_entry(position, index),
                Entry::Receipt { .. } => false,
            })
            .with_context(|| format!("no position holds the winning entry {index}"))?;
        let landed = program::send(
            self.chain,
            &self.crank,
            program::fulfill_draw(self.raffle, &raffle.vrf_seed, winner.address),
        )
        .await?;
        let drawn = event!(landed, WinnerDrawn)?;
        ensure!(
            (drawn.raffle, drawn.winner) == (self.raffle, winner.wallet)
                && (drawn.winner_index, drawn.total_entries) == (index, raffle.total_entries)
                && drawn.vrf_randomness == randomness
                && drawn.vrf_request == pda::vrf_request(&raffle.vrf_seed).0,
            "WinnerDrawn isn't ORAO's answer's"
        );
        paid_its_fee(&landed, &self.crank.pubkey())?;
        println!(
            "fulfill_draw: entry {index} of {}, {}'s, by the crank  {}",
            raffle.total_entries,
            self.name(&winner.wallet),
            landed.signature
        );
        Ok(())
    }

    /// The winner's claim of the prize, into its associated token account.
    async fn claim_prize(&self, raffle: &Raffle) -> Result<()> {
        let wallet = self.wallet(&raffle.winner).with_context(|| {
            format!(
                "the winner {} isn't one of the fixture set's wallets, so the claim is its own to \
                 send. Once it has, `raffle --nonce` takes the raffle to its close",
                raffle.winner
            )
        })?;
        let winner = wallet.keypair(self.keys);
        let token = pda::token_account(&raffle.winner, &raffle.prize_mint).0;
        let held = self.tokens(&token).await?;
        let landed = program::send(
            self.chain,
            &winner,
            program::claim_prize(winner.pubkey(), self.raffle, raffle.prize_mint),
        )
        .await?;
        let claimed = event!(landed, PrizeClaimed)?;
        ensure!(
            (claimed.raffle, claimed.winner) == (self.raffle, raffle.winner)
                && (claimed.prize_mint, claimed.amount) == (raffle.prize_mint, raffle.prize_amount),
            "PrizeClaimed isn't the winner's claim"
        );
        let escrow = pda::token_escrow(&self.raffle, &raffle.prize_mint).0;
        ensure!(
            self.tokens(&token).await? == held + raffle.prize_amount
                && self.tokens(&escrow).await? == 0,
            "the prize didn't move from the escrow to the winner"
        );
        println!(
            "claim_prize: {} has the prize  {}",
            wallet.label(),
            landed.signature
        );
        Ok(())
    }

    /// The crank's reclaim of the prize of a raffle that ended without an
    /// entry, which has no draw: into the creator's token account.
    async fn reclaim_prize(&self, raffle: &Raffle) -> Result<()> {
        let creators = pda::token_account(&raffle.creator, &raffle.prize_mint).0;
        let held = self.tokens(&creators).await?;
        let caller = self.crank.pubkey();
        let landed = program::send(
            self.chain,
            &self.crank,
            program::reclaim_prize(caller, self.raffle, raffle.creator, raffle.prize_mint),
        )
        .await?;
        let reclaimed = event!(landed, PrizeReclaimed)?;
        ensure!(
            (reclaimed.raffle, reclaimed.creator, reclaimed.caller)
                == (self.raffle, raffle.creator, caller)
                && (reclaimed.prize_mint, reclaimed.amount)
                    == (raffle.prize_mint, raffle.prize_amount),
            "PrizeReclaimed isn't the reclaim's"
        );
        ensure!(
            self.tokens(&creators).await? == held + raffle.prize_amount,
            "the prize didn't move from the escrow to the creator"
        );
        paid_its_fee(&landed, &caller)?;
        println!(
            "reclaim_prize: no entry, so no draw, and the creator has the prize back, by the \
             crank  {}",
            landed.signature
        );
        Ok(())
    }

    /// The crank's closes of the raffle's entry accounts, in batches: every
    /// lamport of each to the wallet that paid its rent.
    async fn close_entry_accounts(&self) -> Result<()> {
        let accounts = program::entry_accounts(self.chain, &self.raffle).await?;
        for batch in accounts.chunks(CLOSE_BATCH) {
            let batch: Vec<&EntryAccount> = batch.iter().collect();
            let landed = program::send(
                self.chain,
                &self.crank,
                program::close_entry_accounts(self.raffle, &batch),
            )
            .await?;
            let closed = event!(landed, EntryAccountsClosed)?;
            let mut wallets = Vec::new();
            let mut nfts = Vec::new();
            let mut refunds: HashMap<Pubkey, u64> = HashMap::new();
            for account in &batch {
                match account.entry {
                    Entry::Position(_) => wallets.push(account.wallet),
                    Entry::Receipt { nft } => nfts.push(nft),
                }
                let (before, after) = landed.balance(&account.address)?;
                ensure!(
                    after == 0,
                    "{} still holds {after} lamports",
                    account.address
                );
                *refunds.entry(account.wallet).or_default() += before;
            }
            ensure!(
                closed.raffle == self.raffle && closed.wallets == wallets && closed.nfts == nfts,
                "EntryAccountsClosed isn't the close's"
            );
            for (wallet, refund) in &refunds {
                let (before, after) = landed.balance(wallet)?;
                ensure!(
                    after.checked_sub(before) == Some(*refund),
                    "{wallet} had {} lamports back, not the {refund} its accounts held",
                    after.saturating_sub(before)
                );
            }
            paid_its_fee(&landed, &self.crank.pubkey())?;
            println!(
                "close_entry_accounts: {} positions and {} receipts, {} lamports back to their \
                 wallets, by the crank  {}",
                wallets.len(),
                nfts.len(),
                refunds.values().sum::<u64>(),
                landed.signature
            );
        }
        let raffle = self.read().await?;
        ensure!(
            raffle.open_entry_accounts == 0,
            "the raffle still counts {} open entry accounts",
            raffle.open_entry_accounts
        );
        Ok(())
    }

    /// The crank's close of the raffle, its escrow and its vault: every
    /// lamport of the three to the creator.
    async fn close(&self, raffle: &Raffle) -> Result<()> {
        let vault = pda::vault(&self.raffle).0;
        let escrow = pda::token_escrow(&self.raffle, &raffle.prize_mint).0;
        let landed = program::send(
            self.chain,
            &self.crank,
            program::close_raffle(self.raffle, raffle.creator, raffle.prize_mint),
        )
        .await?;
        let closed = event!(landed, RaffleClosed)?;
        ensure!(
            (closed.raffle, closed.creator) == (self.raffle, raffle.creator),
            "RaffleClosed isn't the close's"
        );
        let mut returned = 0;
        for address in [self.raffle, vault, escrow] {
            let (before, after) = landed.balance(&address)?;
            ensure!(after == 0, "{address} still holds {after} lamports");
            returned += before;
        }
        let (before, after) = landed.balance(&raffle.creator)?;
        ensure!(
            after.checked_sub(before) == Some(returned),
            "the creator had {} lamports back, not the {returned} the raffle held",
            after.saturating_sub(before)
        );
        // Not the vault: an answer that ORAO gives after the close returns its
        // rent to that address.
        ensure!(
            self.chain
                .accounts(&[self.raffle, escrow])
                .await?
                .is_empty(),
            "the raffle or its escrow is still there"
        );
        paid_its_fee(&landed, &self.crank.pubkey())?;
        println!(
            "close_raffle: {returned} lamports back to the creator, by the crank  {}",
            landed.signature
        );
        Ok(())
    }

    /// The winner's prize back to the creator, and the winner's token
    /// account closed when that empties it. `apply` and `check` hold the
    /// wallets to the tokens that the fixture set gives them: a run leaves the
    /// set as it found it, but for the fees. So a winner owes the prize only
    /// while it has it on top of its own tokens. One that doesn't has handed
    /// it back, in a run that stopped before the closes, or never claimed it,
    /// and the creator reclaimed it: either way the creator has all of its
    /// tokens. A winner from outside the fixture set keeps the prize.
    async fn return_prize(&self, raffle: &Raffle, token: &Token) -> Result<()> {
        let Some(wallet) = self.wallet(&raffle.winner) else {
            println!(
                "The winner {} isn't one of the fixture set's wallets, and hands nothing back: \
                 `fixtures apply` mints the creator what it is short of.",
                raffle.winner
            );
            return Ok(());
        };
        let held = pda::token_account(&raffle.winner, &raffle.prize_mint).0;
        let creators = pda::token_account(&raffle.creator, &raffle.prize_mint).0;
        let (before, creators_before) = (self.tokens(&held).await?, self.tokens(&creators).await?);
        if before < token.given(wallet) + raffle.prize_amount {
            ensure!(
                creators_before >= token.given(Wallet::Creator),
                "{} doesn't have the prize any more, and the creator holds less {} than the \
                 fixture set gives it: `fixtures apply` mints what is missing, and `raffle \
                 --nonce` then takes the raffle to its close",
                wallet.label(),
                token.symbol
            );
            println!("The prize is back with the creator already.");
            return Ok(());
        }
        let winner = wallet.keypair(self.keys);
        let mut instructions = vec![token_instruction::transfer_checked(
            &spl_token_interface::ID,
            &held,
            &raffle.prize_mint,
            &creators,
            &raffle.winner,
            &[],
            raffle.prize_amount,
            token.decimals,
        )?];
        let closes = before == raffle.prize_amount;
        if closes {
            instructions.push(token_instruction::close_account(
                &spl_token_interface::ID,
                &held,
                &raffle.winner,
                &raffle.winner,
                &[],
            )?);
        }
        let signature = self.chain.paid_by(&winner).send(&instructions, &[]).await?;
        let landed = self.chain.landed(&signature).await?;
        ensure!(
            self.tokens(&creators).await? == creators_before + raffle.prize_amount
                && self.tokens(&held).await? == before - raffle.prize_amount,
            "the prize didn't go back from the winner to the creator"
        );
        if closes {
            // The token account's rent goes back to the winner, which paid
            // the transaction's fee.
            let (rent, gone) = landed.balance(&held)?;
            let (paid, kept) = landed.balance(&raffle.winner)?;
            ensure!(
                gone == 0 && kept + landed.fee == paid + rent,
                "the winner's token account didn't close into the winner"
            );
        }
        println!(
            "The prize back: {} returns it to the creator{}  {}",
            wallet.label(),
            if closes {
                ", and closes the token account the claim opened"
            } else {
                ""
            },
            landed.signature
        );
        Ok(())
    }

    /// The tokens in the token account at `address`: none while there is no
    /// account.
    async fn tokens(&self, address: &Pubkey) -> Result<u64> {
        self.chain
            .accounts(&[*address])
            .await?
            .remove(address)
            .map_or(Ok(0), |account| {
                Ok(TokenAccount::unpack(&account.data)
                    .with_context(|| format!("{address} isn't a token account"))?
                    .amount)
            })
    }

    /// The fixture wallet at `address`. Whoever holds a stand-in can enter, and
    /// win: another fixture wallet than the run's entrants, or one from outside
    /// the set.
    fn wallet(&self, address: &Pubkey) -> Option<Wallet> {
        Wallet::ALL
            .into_iter()
            .find(|wallet| wallet.address(self.keys) == *address)
    }

    /// The label of the fixture wallet at `address`, or the address of a wallet
    /// from outside the set.
    fn name(&self, address: &Pubkey) -> String {
        self.wallet(address)
            .map_or_else(|| address.to_string(), |wallet| wallet.label().into())
    }
}

/// The first pigs that the fixture set gives `wallet` of each collection, as
/// a claim takes them, each with its name.
fn pigs(keys: &Keys, wallet: Wallet, collections: &[(Pigs, usize)]) -> Result<Vec<(String, Nft)>> {
    let address = wallet.address(keys);
    let mut pigs = Vec::new();
    for &(collection, count) in collections {
        let rule_index = collection
            .rule_slot()
            .with_context(|| format!("{} has no membership rule", collection.name()))?;
        let held: Vec<u32> = (1..=collection.count())
            .filter(|&index| holder(collection, index) == wallet)
            .take(count)
            .collect();
        ensure!(
            held.len() == count,
            "the fixture set gives {} {} pigs of {}, not {count}",
            wallet.label(),
            held.len(),
            collection.name()
        );
        for index in held {
            let nft = keys.address(&collection.label(index));
            let name = format!("{} #{index}", collection.name());
            pigs.push(match collection.symbol() {
                Some(_) => (name, Nft::token(rule_index, &address, &nft)),
                None => (name, Nft::asset(rule_index, &nft)),
            });
        }
    }
    Ok(pigs)
}

/// Whether `entries` has every entrant's receipt of each of its pigs. The count
/// of a raffle's entries doesn't tell: others can enter too.
fn entrants_are_in(keys: &Keys, entries: &[EntryAccount]) -> Result<bool> {
    let receipts: HashSet<(Pubkey, Pubkey)> = entries
        .iter()
        .filter_map(|account| match account.entry {
            Entry::Receipt { nft } => Some((account.wallet, nft)),
            Entry::Position(_) => None,
        })
        .collect();
    for (wallet, collections) in ENTRANTS {
        let address = wallet.address(keys);
        for (_, pig) in pigs(keys, wallet, collections)? {
            if !receipts.contains(&(address, pig.nft)) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The entries of a raffle that every entrant has entered: one for each pig,
/// and the Full Gang bonus for a wallet with a pig of each collection.
fn all_entries(full_gang_bonus: u8) -> Result<u32> {
    let entries: usize = ENTRANTS
        .iter()
        .map(|(_, collections)| {
            let pigs: usize = collections.iter().map(|(_, count)| count).sum();
            let seen = collections
                .iter()
                .filter_map(|(collection, _)| collection.rule_slot())
                .fold(0, |seen, slot| seen | (1 << slot));
            if seen == FULL_GANG {
                pigs + usize::from(full_gang_bonus)
            } else {
                pigs
            }
        })
        .sum();
    Ok(u32::try_from(entries)?)
}

/// A raffle's state, as the program names it.
fn state_name(state: u8) -> &'static str {
    match state {
        ACTIVE => "Active",
        DRAWING => "Drawing",
        DRAWN => "Drawn",
        SETTLED => "Settled",
        CANCELLED => "Cancelled",
        _ => "a state it doesn't know",
    }
}

fn rules_hash() -> [u8; 32] {
    solana_sha256_hasher::hashv(&[RULES]).to_bytes()
}

/// Refuses a transaction that cost its payer more than its fee.
fn paid_its_fee(landed: &Landed, payer: &Pubkey) -> Result<()> {
    let (before, after) = landed.balance(payer)?;
    ensure!(
        before.checked_sub(after) == Some(landed.fee),
        "{payer} paid {} lamports for {}, whose fee was {}",
        before.saturating_sub(after),
        landed.signature,
        landed.fee
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use {super::*, raffles_client::constants::MAX_RULES_URI_LEN};

    /// The rules URI fits the program's limit, and names this crate's own
    /// copy of the document.
    #[test]
    fn the_rules_are_published_where_the_raffle_says() {
        assert!(
            RULES_URI.len() <= usize::from(MAX_RULES_URI_LEN),
            "{RULES_URI}"
        );
        let path = RULES_URI
            .split_once("/raw/main/")
            .map(|(_, path)| path)
            .unwrap();
        assert_eq!(
            std::fs::read(crate::repo().join(path)).unwrap(),
            RULES,
            "{path}"
        );
        assert!(DESCRIPTION.len() <= 100);
    }

    /// The entrants hold what they enter: two kinds of pig, the full set
    /// once, and no more than a cap's worth each.
    #[test]
    fn the_entrants_enter_both_kinds_and_one_full_set() {
        let keys = Keys::localnet();
        let mut full_sets = 0;
        let mut kinds = (false, false);
        for (wallet, collections) in ENTRANTS {
            let pigs = pigs(&keys, wallet, collections).unwrap();
            let seen = pigs
                .iter()
                .fold(0, |seen, (_, nft)| seen | (1 << nft.rule_index));
            full_sets += usize::from(seen == FULL_GANG);
            assert!(pigs.len() <= usize::from(program::ENTRY_CAP));
            for (_, nft) in &pigs {
                match nft.accounts.len() {
                    1 => kinds.1 = true,
                    _ => kinds.0 = true,
                }
            }
        }
        assert_eq!(full_sets, 1);
        assert_eq!(kinds, (true, true));
        // What the acceptance asks for: the README has it.
        assert_eq!(all_entries(program::FULL_GANG_BONUS).unwrap(), 12);
    }

    /// Only the entrants' own receipts say that they are in: with another
    /// wallet's in place of one, a raffle has as many entries.
    #[test]
    fn the_entrants_are_in_by_their_own_receipts() {
        let keys = Keys::localnet();
        let mut entries = Vec::new();
        for (wallet, collections) in ENTRANTS {
            for (_, pig) in pigs(&keys, wallet, collections).unwrap() {
                assert!(!entrants_are_in(&keys, &entries).unwrap());
                entries.push(EntryAccount {
                    address: Pubkey::new_unique(),
                    wallet: wallet.address(&keys),
                    entry: Entry::Receipt { nft: pig.nft },
                });
            }
        }
        assert!(entrants_are_in(&keys, &entries).unwrap());

        entries.last_mut().unwrap().wallet = Wallet::Seller.address(&keys);
        assert!(!entrants_are_in(&keys, &entries).unwrap());
    }

    /// A winner keeps the tokens that the fixture set gives it, and the
    /// entrants have none, so all that they hold is a prize.
    #[test]
    fn the_fixture_set_gives_the_entrants_no_prize_token() {
        let token = Spec::new().token;
        let whole = 10u64.pow(u32::from(token.decimals));
        assert_eq!(token.given(Wallet::Creator), 1_000 * whole);
        assert_eq!(token.given(Wallet::GmBot), 1_000 * whole);
        for (wallet, _) in ENTRANTS {
            assert_eq!(token.given(wallet), 0, "{}", wallet.label());
        }
    }
}
