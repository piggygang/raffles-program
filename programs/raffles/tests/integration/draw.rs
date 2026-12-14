//! `request_draw` and `fulfill_draw` (docs/instructions.md): when a raffle's
//! draw opens and to whom, what a request asks ORAO for and with which seed,
//! who pays for it, how ORAO's answer picks the winning entry and which
//! position wins, what each writes, each way they fail, and the events they
//! emit.
//!
//! ORAO is the program that devnet runs, from the fixtures, with keys of the
//! test's as its fulfillment authorities (`orao.rs`). Where a test says what
//! ORAO does, it holds for that deploy, and a refreshed fixture runs it
//! again. A test that needs a given entry to win picks the keys whose answer
//! draws it (`Orao::steer`): the answer is still ORAO's own.

use {
    crate::{
        create::{allowlist, priority_fee, rent, stored, DAY, NONCE, NOW},
        harness::{
            claim_entries, create_raffle, create_raffle_accounts, custom_error, failed_account,
            failed_program, fulfill_draw, fulfill_draw_accounts, grouped, piggy_rules,
            request_draw, request_draw_accounts, settings, terms, update_config, wire_size, Nft,
            Sent, Test, MAX_TRANSACTION_BYTES, PIGGY_GANG, UNITS_PER_TRY,
        },
        metaplex::{core_collection, core_collection_asset, give, token},
        orao::{Orao, UNKNOWN_TREASURY_GIVEN},
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::{Pubkey, SlotHashes},
        solana_program::{
            instruction::{error::InstructionError, Instruction},
            system_instruction, system_program,
            sysvar::SysvarId,
        },
    },
    litesvm::types::FailedTransactionMetadata,
    raffles::{
        constants::{
            CLAIM_WINDOW_SECS, DRAW_FEE_REQUESTS, VRF_REQUEST_FEE_LAMPORTS, VRF_REQUEST_SPACE,
            VRF_RETRY_TIMEOUT_SLOTS, VRF_SEED_SLOT_WINDOW,
        },
        error::RaffleError,
        events::{DrawRequested, WinnerDrawn},
        state::{ConfigSettings, ConfigUpdate, EntryRange, PrizeKind, Raffle, RaffleState},
        vrf,
    },
    raffles_client::pda,
    solana_keypair::Keypair,
    solana_message::Message,
    solana_signer::Signer,
    solana_transaction::TransactionError,
};

const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");

/// When the raffles here end: a week after their create at `NOW`.
pub(crate) const END: i64 = NOW + 7 * DAY;

/// How many of the newest slots with a hash a request can name.
const WINDOW: usize = VRF_SEED_SLOT_WINDOW as usize;

/// Bytes of ORAO's request account once it is fulfilled: its discriminator,
/// then the request with its randomness in place of the responses.
pub(crate) const FULFILLED_SPACE: usize = 8 + orao_solana_vrf::state::RandomnessV2::FULFILLED_SIZE;

/// A raffle that takes entries until `END`, in a VM that runs ORAO, on a
/// chain with a block for each of the slots behind it.
pub(crate) struct Draw {
    pub(crate) test: Test,
    pub(crate) orao: Orao,
    /// The config's authority, which created the raffle.
    pub(crate) deployer: Keypair,
    /// The Core collection of the raffle's third membership rule: a pig of
    /// it enters with one account.
    pub(crate) collection: Pubkey,
    /// Created at `NOW`, with `NONCE`.
    pub(crate) raffle: Pubkey,
}

impl Draw {
    pub(crate) fn new() -> Self {
        Self::on(Test::new())
    }

    /// `new`, in the VM `test`: one whose rent a test has set, for one.
    pub(crate) fn on(mut test: Test) -> Self {
        let collection = core_collection(&mut test);
        test.init_config(ConfigSettings {
            membership_rules: piggy_rules(Keypair::new().pubkey(), test.payer.pubkey(), collection),
            ..settings(0)
        });
        test.set_time(NOW);
        let orao = Orao::load(&mut test);
        // A chain that is older than the SlotHashes sysvar is long: it holds
        // its 512 entries, none of them for the slot that is running.
        test.make_blocks(600);
        let deployer = test.deployer.insecure_clone();
        let raffle = raffle(&mut test, &deployer, NONCE);
        Self {
            test,
            orao,
            deployer,
            collection,
            raffle,
        }
    }

    /// A raffle that `pigs` pigs of one wallet have entered, at its end.
    pub(crate) fn ended_with(pigs: usize) -> Self {
        let mut draw = Self::new();
        draw.enter(pigs);
        draw.test.set_time(END);
        draw
    }

    /// A wallet enters `pigs` pigs of its own in the raffle: an entry each.
    /// The wallet.
    pub(crate) fn enter(&mut self, pigs: usize) -> Keypair {
        let raffle = self.raffle;
        self.enter_in(raffle, pigs)
    }

    /// `enter`, in `raffle`.
    pub(crate) fn enter_in(&mut self, raffle: Pubkey, pigs: usize) -> Keypair {
        let holder = self.test.stranger();
        self.claim_in(raffle, &holder, pigs);
        holder
    }

    /// `holder` claims again in the raffle, with `pigs` more pigs of its
    /// own: a range more in its position.
    pub(crate) fn claim_more(&mut self, holder: &Keypair, pigs: usize) {
        let raffle = self.raffle;
        self.claim_in(raffle, holder, pigs);
    }

    /// `holder` claims in `raffle` with `pigs` pigs, made for it. The pigs.
    pub(crate) fn claim_in(
        &mut self,
        raffle: Pubkey,
        holder: &Keypair,
        pigs: usize,
    ) -> Vec<Pubkey> {
        let assets: Vec<Pubkey> = (0..pigs)
            .map(|_| core_collection_asset(&mut self.test, self.collection, holder.pubkey()))
            .collect();
        let nfts: Vec<Nft> = assets
            .iter()
            .map(|asset| Nft::asset(PIGGY_GANG, asset))
            .collect();
        self.test
            .send(&[claim_entries(holder.pubkey(), raffle, &nfts)], &[holder]);
        assets
    }

    /// Another raffle of the deployer's, with `nonce`, that ends when the
    /// first does if it is created at `NOW`.
    pub(crate) fn another_raffle(&mut self, nonce: u64) -> Pubkey {
        let deployer = self.deployer.insecure_clone();
        raffle(&mut self.test, &deployer, nonce)
    }

    /// The newest slot that has a hash: the one before the slot that a
    /// transaction sent now runs in. It is what a client reads and names.
    pub(crate) fn newest_slot(&self) -> u64 {
        self.test.hashed_slots()[0]
    }

    /// The seed of the raffle's first request, when it names `slot`.
    pub(crate) fn seed(&self, slot: u64) -> [u8; 32] {
        self.seed_of(self.raffle, 1, slot)
    }

    /// The seed of the `request`-th request of `raffle`, counted from 1,
    /// when it names `slot`.
    pub(crate) fn seed_of(&self, raffle: Pubkey, request: u32, slot: u64) -> [u8; 32] {
        let slot_hash = self
            .test
            .slot_hash(slot)
            .unwrap_or_else(|| panic!("slot {slot} has no hash"));
        Raffle::draw_seed(&raffle, request, &slot_hash)
    }

    /// The accounts of a request for the raffle that names `slot`, as a
    /// client places them: ORAO's treasury, and the request account at
    /// ORAO's address for the seed.
    pub(crate) fn accounts(&self, slot: u64) -> raffles::accounts::RequestDraw {
        self.accounts_of(self.raffle, slot)
    }

    /// `accounts`, for the first request of `raffle`.
    pub(crate) fn accounts_of(&self, raffle: Pubkey, slot: u64) -> raffles::accounts::RequestDraw {
        let (request, _) = vrf::find_request_address(&self.seed_of(raffle, 1, slot));
        request_draw_accounts(raffle, self.orao.treasury, request)
    }

    /// The request for the raffle that names `slot`.
    pub(crate) fn instruction(&self, slot: u64) -> Instruction {
        request_draw(&self.accounts(slot), slot)
    }

    /// `instruction`, as a caller builds it that takes the raffle's next
    /// request for its `request`-th: with the request account of that seed.
    pub(crate) fn instruction_for_request(&self, slot: u64, request: u32) -> Instruction {
        let seed = self.seed_of(self.raffle, request, slot);
        let (address, _) = vrf::find_request_address(&seed);
        let accounts = request_draw_accounts(self.raffle, self.orao.treasury, address);
        request_draw(&accounts, slot)
    }

    /// Sends the request that names `slot`. Nobody signs but the payer of
    /// the transaction's fee.
    pub(crate) fn request(&mut self, slot: u64) -> Sent {
        let instruction = self.instruction(slot);
        self.test.send(&[instruction], &[])
    }

    /// The raffle's next request, which asks again, as a client builds it
    /// once the raffle is Drawing: numbered after the raffle's
    /// `vrf_requests`, with the request account of that seed for `slot`, and
    /// ORAO's account for the raffle's `vrf_seed` as the request it
    /// replaces.
    pub(crate) fn again(&self, slot: u64) -> Instruction {
        let raffle = self.stored();
        let seed = self.seed_of(self.raffle, raffle.vrf_requests + 1, slot);
        let mut accounts = request_draw_accounts(
            self.raffle,
            self.orao.treasury,
            vrf::find_request_address(&seed).0,
        );
        accounts.vrf_previous_request = Some(vrf::find_request_address(&raffle.vrf_seed).0);
        request_draw(&accounts, slot)
    }

    /// Sends the next request, which asks again, naming the newest slot.
    /// Its event.
    pub(crate) fn ask_again(&mut self) -> DrawRequested {
        let slot = self.newest_slot();
        let instruction = self.again(slot);
        self.test.send(&[instruction], &[]).event()
    }

    /// Runs the chain on to the first slot in which the raffle may ask
    /// again: the retry timeout after its latest request.
    pub(crate) fn wait_for_the_retry(&mut self) {
        let retry = self.stored().retry_slot().expect("the raffle is Drawing");
        let running = self.test.slot();
        self.test.make_blocks(retry.saturating_sub(running));
        assert_eq!(self.test.slot(), retry.max(running));
    }

    /// The request that names `slot`, with `request` as its request
    /// account: for a slot that has no hash to make a seed of, or a test of
    /// the account itself.
    pub(crate) fn instruction_with(&self, slot: u64, request: Pubkey) -> Instruction {
        let accounts = request_draw_accounts(self.raffle, self.orao.treasury, request);
        request_draw(&accounts, slot)
    }

    /// Sets what the raffle's vault holds, as lamports sent to it or a rent
    /// that moved under it would.
    pub(crate) fn set_vault(&mut self, lamports: u64) {
        let (vault, _) = pda::vault(&self.raffle);
        let mut account = self.test.svm.get_account(&vault).unwrap();
        account.lamports = lamports;
        self.test.svm.set_account(vault, account).unwrap();
    }

    /// The raffle as the program stores it.
    pub(crate) fn stored(&self) -> Raffle {
        self.test.raffle(&self.raffle).unwrap()
    }

    /// The raffle's account, byte for byte, with its lamports.
    pub(crate) fn raffle_account(&self) -> (Vec<u8>, u64) {
        let account = self.test.svm.get_account(&self.raffle).unwrap();
        (account.data, account.lamports)
    }

    /// What the raffle's vault holds.
    pub(crate) fn vault(&self) -> u64 {
        self.test.lamports(&pda::vault(&self.raffle).0)
    }

    pub(crate) fn pause(&mut self, paused: bool) {
        let deployer = self.deployer.insecure_clone();
        let update = ConfigUpdate {
            paused: Some(paused),
            ..ConfigUpdate::default()
        };
        self.test
            .send(&[update_config(deployer.pubkey(), update)], &[&deployer]);
    }

    /// Rewrites the raffle as the program stores it.
    pub(crate) fn edit_raffle(&mut self, edit: impl FnOnce(&mut Raffle)) {
        let mut raffle = self.stored();
        edit(&mut raffle);
        let mut account = self.test.svm.get_account(&self.raffle).unwrap();
        account.data = stored(&raffle);
        self.test.svm.set_account(self.raffle, account).unwrap();
    }

    /// The failure of a request that mustn't go through.
    pub(crate) fn fail(&mut self, instruction: Instruction) -> Box<FailedTransactionMetadata> {
        match self.test.try_send(&[instruction], &[]) {
            Ok(sent) => panic!("the request went through:\n{}", sent.meta.pretty_logs()),
            Err(failed) => failed,
        }
    }

    /// The error with which the program's handler refuses `instruction`: one
    /// of the program's own, which names no account.
    pub(crate) fn refused(&mut self, instruction: Instruction) -> u32 {
        let failed = self.fail(instruction);
        let logs = failed.meta.pretty_logs();
        assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
        assert_eq!(failed_account(&failed), None, "{logs}");
        custom_error(&failed)
    }

    /// The error of Anchor's with which the program refuses `instruction`
    /// for the account in `account`'s place. The number alone could be about
    /// another account.
    pub(crate) fn refused_at(&mut self, instruction: Instruction, account: &str) -> u32 {
        let failed = self.fail(instruction);
        let logs = failed.meta.pretty_logs();
        assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
        assert_eq!(failed_account(&failed).as_deref(), Some(account), "{logs}");
        custom_error(&failed)
    }

    /// The error with which `program` refuses what `instruction` asks of it:
    /// ORAO, or the system program under it. Programs number their errors
    /// from the same numbers, so the number alone doesn't say whose it is.
    pub(crate) fn refused_by(&mut self, instruction: Instruction, program: Pubkey) -> u32 {
        let failed = self.fail(instruction);
        let logs = failed.meta.pretty_logs();
        assert_eq!(failed_program(&failed), program, "{logs}");
        custom_error(&failed)
    }

    // The draw's answer.

    /// Requests the raffle's draw, naming the newest slot. The request's
    /// seed.
    pub(crate) fn requested(&mut self) -> [u8; 32] {
        let slot = self.newest_slot();
        let event: DrawRequested = self.request(slot).event();
        event.vrf_seed
    }

    /// A quorum of ORAO's authorities answers the raffle's latest request
    /// with randomness that draws entry `index`, the keys of its first
    /// authority picked for that (`Orao::steer`). The randomness.
    pub(crate) fn answer_drawing(&mut self, index: u32) -> [u8; 64] {
        let raffle = self.stored();
        let total_entries = raffle.total_entries;
        self.orao
            .steer(&mut self.test, &raffle.vrf_seed, |randomness| {
                Raffle::winner_index(randomness, total_entries) == Some(index)
            });
        self.orao
            .fulfill_by_quorum(&mut self.test, &raffle.vrf_seed)
    }

    /// The request account of the raffle's latest seed: where ORAO's answer
    /// is.
    pub(crate) fn request_account(&self) -> Pubkey {
        vrf::find_request_address(&self.stored().vrf_seed).0
    }

    /// `fulfill_draw` for the raffle, with `wallet`'s position in it as the
    /// winner's, and the request account of its latest seed.
    pub(crate) fn fulfill(&self, wallet: &Keypair) -> Instruction {
        let position = pda::entry_position(&self.raffle, &wallet.pubkey()).0;
        self.fulfill_with(self.request_account(), position)
    }

    /// `fulfill_draw` for the raffle, with `vrf_request` and
    /// `entry_position`.
    pub(crate) fn fulfill_with(&self, vrf_request: Pubkey, entry_position: Pubkey) -> Instruction {
        fulfill_draw(&fulfill_draw_accounts(
            self.raffle,
            vrf_request,
            entry_position,
        ))
    }
}

/// A raffle that `authority`, the config's, creates at the cluster's time: a
/// week long, with a token of its own for a prize, and the config's cap.
fn raffle(test: &mut Test, authority: &Keypair, nonce: u64) -> Pubkey {
    let prize = token(test, 6);
    give(test, prize, authority.pubkey(), 1_000);
    allowlist(test, authority, PrizeKind::Mint, prize);
    let accounts = create_raffle_accounts(authority.pubkey(), nonce, prize, PrizeKind::Mint, prize);
    let terms = terms(test.now());
    test.send(
        &[create_raffle(&accounts, nonce, 100, &terms)],
        &[authority],
    );
    accounts.raffle
}

// What a request does.

/// A request moves an ended raffle with entries to Drawing (spec §8). It
/// asks ORAO for the randomness of the raffle's seed, which mixes in the hash
/// of the slot the request names, and ORAO's request account for that seed is
/// there from then on, pending, with the raffle's vault as its client. The
/// raffle records the request, and nothing else of it changes. The event
/// says what the raffle then holds, and where the randomness will be.
#[test]
fn a_request_moves_an_ended_raffle_to_drawing() {
    let mut draw = Draw::ended_with(3);
    let created = draw.stored();
    assert_eq!(created.state().unwrap(), RaffleState::Active);
    assert_eq!((created.total_entries, created.vrf_requests), (3, 0));
    let slot = draw.newest_slot();
    let landed_in = draw.test.slot();
    assert_eq!(slot + 1, landed_in);
    let seed = draw.seed(slot);
    let (request_address, _) = vrf::find_request_address(&seed);
    assert_eq!(draw.test.svm.get_account(&request_address), None);
    let taken = Orao::network_state(&draw.test).num_received;

    let sent = draw.request(slot);

    // One event, right under the instruction that anyone sent.
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<DrawRequested>(),
        DrawRequested {
            raffle: draw.raffle,
            total_entries: 3,
            draw_requested_at: END,
            vrf_requests: 1,
            vrf_requested_slot: landed_in,
            vrf_seed: seed,
            vrf_request: request_address,
        }
    );

    // The raffle is Drawing, with its request: when it came, in which slot,
    // its number and its seed. Nothing else about it moved, byte for byte.
    let requested = Raffle {
        state: RaffleState::Drawing.into(),
        draw_requested_at: END,
        vrf_requests: 1,
        vrf_requested_slot: landed_in,
        vrf_seed: seed,
        ..created
    };
    assert_eq!(draw.stored(), requested);
    assert_eq!(
        draw.raffle_account(),
        (stored(&requested), rent(&draw.test, Raffle::SPACE))
    );
    // No winner yet: the randomness is ORAO's to give.
    assert_eq!(requested.vrf_randomness, [0; 64]);
    assert_eq!(requested.winner, Pubkey::default());

    // ORAO's request for the seed: pending, without an answer, and the
    // vault's, which paid for it and gets back what it won't need.
    let request = Orao::request(&draw.test, &seed).unwrap();
    let pending = request.pending().expect("the request is pending");
    assert_eq!(pending.seed, seed);
    assert_eq!(pending.client, pda::vault(&draw.raffle).0);
    assert!(pending.responses.is_empty());
    let account = draw.test.svm.get_account(&request_address).unwrap();
    assert_eq!(account.data.len(), usize::from(VRF_REQUEST_SPACE));
    assert_eq!(
        account.lamports,
        rent(&draw.test, usize::from(VRF_REQUEST_SPACE))
    );
    // And ORAO counted it.
    assert_eq!(Orao::network_state(&draw.test).num_received, taken + 1);
}

/// Spec E-D2 and R14: anyone requests a draw, and it costs the sender the
/// transaction's fee and nothing else. No account of the instruction signs.
/// The raffle's vault, which its creator funded at the create, pays ORAO's
/// fee into ORAO's treasury and the rent of the request account, and nobody
/// else pays anything: not the creator, and not an entrant.
#[test]
fn anyone_requests_a_draw_and_pays_only_the_transactions_fee() {
    let mut draw = Draw::new();
    let entrant = draw.enter(1);
    draw.test.set_time(END);
    // A wallet that has nothing to do with the raffle sends the request,
    // and pays its fee.
    let stranger = draw.test.stranger();
    draw.test.payer = stranger.insecure_clone();
    let slot = draw.newest_slot();
    let instruction = draw.instruction(slot);
    assert!(instruction.accounts.iter().all(|meta| !meta.is_signer));
    let (vault, _) = pda::vault(&draw.raffle);
    let (request, _) = vrf::find_request_address(&draw.seed(slot));
    let wallets = [
        stranger.pubkey(),
        vault,
        draw.orao.treasury,
        request,
        draw.deployer.pubkey(),
        entrant.pubkey(),
    ];
    let lamports = |draw: &Draw| wallets.map(|address| draw.test.lamports(&address));
    let before = lamports(&draw);
    // The vault holds what the create put into it, and the fee that ORAO
    // asks is its own to set: devnet's, here.
    assert_eq!(before[1], draw.test.draw_fee());
    assert_eq!(before[1], draw.stored().draw_fee_lamports);
    let fee = Orao::fee(&draw.test);
    assert_eq!(fee, 300_000);
    let request_rent = rent(&draw.test, usize::from(VRF_REQUEST_SPACE));

    let sent = draw.test.send(&[instruction], &[]);

    let after = lamports(&draw);
    // The sender: one signature's fee.
    assert_eq!(before[0] - after[0], sent.meta.fee);
    assert_eq!(sent.meta.fee, 5_000);
    // The vault: ORAO's fee, and the rent of the request account.
    assert_eq!(before[1] - after[1], fee + request_rent);
    assert_eq!(after[2] - before[2], fee);
    assert_eq!((before[3], after[3]), (0, request_rent));
    // The creator and the entrant: nothing.
    assert_eq!(before[4..], after[4..]);
    // What the creator paid at the create is what the raffle still says.
    assert_eq!(draw.stored().draw_fee_lamports, draw.test.draw_fee());
}

/// Spec E-D3 and E-E6: a draw opens at the raffle's `end_ts`, to the
/// second. One second before it the raffle still takes a claim, and no
/// request. At `end_ts` it is the other way around.
#[test]
fn a_draw_opens_at_the_raffles_end_to_the_second() {
    let mut draw = Draw::new();
    draw.enter(1);
    let slot = draw.newest_slot();
    let created = draw.raffle_account();
    let vault = draw.vault();

    for now in [NOW, END - DAY, END - 1] {
        draw.test.set_time(now);
        let request = draw.instruction(slot);
        assert_eq!(
            draw.refused(request),
            u32::from(RaffleError::RaffleNotEnded),
            "{now}"
        );
    }
    // Nothing of a refused request stays: the raffle and its vault are as
    // they were, and ORAO has no request.
    assert_eq!((draw.raffle_account(), draw.vault()), (created, vault));
    assert!(Orao::request(&draw.test, &draw.seed(slot)).is_none());
    // The raffle is still live: another wallet enters.
    draw.enter(2);
    assert_eq!(draw.stored().total_entries, 3);

    draw.test.set_time(END);
    // Too late for a claim, by the same clock.
    let late = draw.test.stranger();
    let pig = core_collection_asset(&mut draw.test, draw.collection, late.pubkey());
    let claim = claim_entries(late.pubkey(), draw.raffle, &[Nft::asset(PIGGY_GANG, &pig)]);
    assert_eq!(
        draw.test.send_err(&[claim], &[&late]),
        u32::from(RaffleError::RaffleNotLive)
    );
    // And in time for the request, which draws from the three entries.
    let event: DrawRequested = draw.request(slot).event();
    assert_eq!((event.total_entries, event.draw_requested_at), (3, END));
}

/// A raffle whose draw nobody requested at its end is drawn whenever
/// somebody does: nothing lapses. `draw_requested_at` is the time of the
/// request, and not the raffle's end.
#[test]
fn a_draw_is_requested_any_time_after_the_end() {
    let mut draw = Draw::ended_with(2);
    let later = END + 40 * DAY;
    draw.test.set_time(later);
    draw.test.make_blocks(1_000);
    let slot = draw.newest_slot();

    let event: DrawRequested = draw.request(slot).event();

    assert_eq!(event.draw_requested_at, later);
    assert_eq!(event.vrf_requested_slot, slot + 1);
    let raffle = draw.stored();
    assert_eq!(raffle.state().unwrap(), RaffleState::Drawing);
    // The end is where it was.
    assert_eq!((raffle.end_ts, raffle.draw_requested_at), (END, later));
}

/// Spec E-D1 and R17: a raffle that ended without an entry has no draw. Its
/// prize goes back to its creator instead, which is `reclaim_prize`'s. One
/// entry is enough for a draw.
#[test]
fn a_raffle_without_an_entry_has_no_draw() {
    let mut draw = Draw::new();
    let with_one = draw.another_raffle(NONCE + 1);
    draw.enter_in(with_one, 1);
    draw.test.set_time(END);
    let slot = draw.newest_slot();
    let created = draw.raffle_account();
    let vault = draw.vault();
    assert_eq!(draw.stored().total_entries, 0);

    let request = draw.instruction(slot);
    assert_eq!(
        draw.refused(request),
        u32::from(RaffleError::RaffleHasNoEntries)
    );
    assert_eq!((draw.raffle_account(), draw.vault()), (created, vault));

    // The raffle next to it has its one entry, and its draw.
    let request = request_draw(&draw.accounts_of(with_one, slot), slot);
    let event: DrawRequested = draw.test.send(&[request], &[]).event();
    assert_eq!((event.raffle, event.total_entries), (with_one, 1));
    // The one without an entry stays Active, for its reclaim.
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Active);
}

/// Spec E-D3: a raffle's draw is requested once, until the retry timeout. A
/// second request finds the raffle Drawing, and is refused while its latest
/// request is younger than that, whatever slot it names, and costs the vault
/// nothing: one that names the latest request as the one it replaces, and
/// one built as a first request. The entries are final from the first
/// request on.
#[test]
fn a_draw_is_requested_once_until_the_retry_timeout() {
    let mut draw = Draw::ended_with(2);
    let first = draw.newest_slot();
    draw.request(first);
    let drawing = draw.raffle_account();
    let vault = draw.vault();
    let seed = draw.stored().vrf_seed;

    // The same request again, and one that names a newer slot: another
    // seed, whose request account doesn't exist.
    draw.test.make_blocks(3);
    draw.test.set_time(END + 600);
    let newer = draw.newest_slot();
    assert_ne!(newer, first);
    for slot in [first, newer] {
        for again in [draw.again(slot), draw.instruction_for_request(slot, 2)] {
            assert_eq!(
                draw.refused(again),
                u32::from(RaffleError::VrfRequestTooRecent),
                "{slot}"
            );
        }
    }
    // And in the last slot before the timeout.
    let retry = draw.stored().retry_slot().unwrap();
    draw.test.make_blocks(retry - 1 - draw.test.slot());
    let slot = draw.newest_slot();
    let again = draw.again(slot);
    assert_eq!(
        draw.refused(again),
        u32::from(RaffleError::VrfRequestTooRecent)
    );
    assert_eq!((draw.raffle_account(), draw.vault()), (drawing, vault));
    assert_eq!(draw.stored().vrf_seed, seed);

    // No entry joins a raffle whose draw is requested, at whatever time.
    draw.test.set_time(END - 1);
    let late = draw.test.stranger();
    let pig = core_collection_asset(&mut draw.test, draw.collection, late.pubkey());
    let claim = claim_entries(late.pubkey(), draw.raffle, &[Nft::asset(PIGGY_GANG, &pig)]);
    assert_eq!(
        draw.test.send_err(&[claim], &[&late]),
        u32::from(RaffleError::RaffleNotLive)
    );
    assert_eq!(draw.stored().total_entries, 2);
}

/// Only an Active raffle takes a first request, and only one that is
/// Drawing a later one (below). A raffle past its draw, a settled one and a
/// cancelled one take none: none of them has a state to move to Drawing
/// from, nor a draw to ask again for.
#[test]
fn a_raffle_past_its_draw_takes_no_request() {
    for &state in RaffleState::ALL {
        if state == RaffleState::Drawing {
            continue;
        }
        let mut draw = Draw::ended_with(1);
        draw.edit_raffle(|raffle| raffle.state = state.into());
        let before = draw.raffle_account();
        let slot = draw.newest_slot();
        let request = draw.instruction(slot);

        if state == RaffleState::Active {
            draw.test.send(&[request], &[]);
            assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawing);
        } else {
            assert_eq!(
                draw.refused(request),
                u32::from(RaffleError::InvalidTransition),
                "{state:?}"
            );
            assert_eq!(draw.raffle_account(), before, "{state:?}");
        }
    }

    // A state byte that the program doesn't know is no state at all.
    let mut draw = Draw::ended_with(1);
    draw.edit_raffle(|raffle| raffle.state = 9);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    assert_eq!(
        draw.refused(request),
        u32::from(RaffleError::InvalidRaffleState)
    );
}

/// Spec §10 and E-D10: a pause blocks a request, and moves no time. The
/// raffle's end stays where it was, and once the pause is lifted the draw is
/// requested like any other.
#[test]
fn a_pause_blocks_a_request_and_moves_no_time() {
    let mut draw = Draw::ended_with(2);
    let created = draw.raffle_account();
    let vault = draw.vault();
    draw.pause(true);

    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    assert_eq!(draw.refused(request), u32::from(RaffleError::Paused));
    assert_eq!((draw.raffle_account(), draw.vault()), (created, vault));

    // A day under the pause, and then the draw.
    draw.test.set_time(END + DAY);
    draw.test.make_blocks(10);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    assert_eq!(draw.refused(request), u32::from(RaffleError::Paused));
    draw.pause(false);
    let event: DrawRequested = draw.request(slot).event();

    assert_eq!(event.draw_requested_at, END + DAY);
    assert_eq!(draw.stored().end_ts, END);
}

// The seed, and the slot a request names.

/// A request's seed is the raffle's own for the slot it names: the sha256 of
/// the prefix, the raffle's address, the request's number, which is 1, and
/// that slot's hash. Two raffles that name one slot have two seeds, and a
/// raffle that names another slot has another. The request account is
/// ORAO's for the seed, and holds it. The slot that the raffle records is
/// the one the request landed in, which the retry timeout counts from, and
/// not the one it names.
#[test]
fn a_requests_seed_is_the_raffles_own_for_the_slot_it_names() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    draw.enter_in(other, 1);
    draw.test.set_time(END);
    // Any of the recent slots can be named: here the eighth newest.
    let slots = draw.test.hashed_slots();
    let (newest, named) = (slots[0], slots[7]);
    let landed_in = draw.test.slot();

    let first: DrawRequested = draw.request(named).event();
    let request = request_draw(&draw.accounts_of(other, named), named);
    let second: DrawRequested = draw.test.send(&[request], &[]).event();

    let seed_of = |raffle: Pubkey, slot: u64| {
        solana_sha256_hasher::hashv(&[
            b"raffle-draw",
            raffle.as_ref(),
            &1_u32.to_le_bytes(),
            &draw.test.slot_hash(slot).unwrap(),
        ])
        .to_bytes()
    };
    assert_eq!(first.vrf_seed, seed_of(draw.raffle, named));
    assert_eq!(second.vrf_seed, seed_of(other, named));
    assert_ne!(first.vrf_seed, second.vrf_seed);
    assert_ne!(first.vrf_seed, seed_of(draw.raffle, newest));
    for (raffle, event) in [(draw.raffle, &first), (other, &second)] {
        assert_eq!(event.raffle, raffle);
        assert_eq!(event.vrf_requests, 1);
        assert_eq!(
            event.vrf_request,
            orao_solana_vrf::randomness_account_address(&orao_solana_vrf::ID, &event.vrf_seed)
        );
        let request = Orao::request(&draw.test, &event.vrf_seed).unwrap();
        assert_eq!(*request.seed(), event.vrf_seed);
        assert_eq!(*request.client(), pda::vault(&raffle).0);
        let stored = draw.test.raffle(&raffle).unwrap();
        assert_eq!(stored.vrf_seed, event.vrf_seed);
        // Where it landed, and not the slot it names.
        assert_eq!(event.vrf_requested_slot, landed_in);
        assert_eq!(stored.vrf_requested_slot, landed_in);
        assert_ne!(landed_in, named);
    }
}

/// A request names a slot whose hash the SlotHashes sysvar has among its 152
/// newest entries, which is one for each of the last 152 blocks. That is as
/// long as the blockhash of the read that named the slot is good for. A read
/// at a block gives that block's blockhash, with the block's SlotHashes,
/// whose newest entry is the block before. A block takes a transaction while
/// its blockhash is one of the 151 newest, ages 0 to 150, so the read's
/// blockhash is last taken 151 blocks after the read: then the slot it named
/// is the last of the window, and one block later neither is taken.
#[test]
fn a_request_names_one_of_the_152_newest_slots_with_a_hash() {
    assert_eq!(WINDOW, 152);
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    draw.enter_in(other, 1);
    draw.test.set_time(END);
    let named = draw.newest_slot();
    let first = draw.instruction(named);
    let second = request_draw(&draw.accounts_of(other, named), named);

    // The read is of the block after the named slot, whose blockhash it
    // gives. 151 blocks on, that blockhash is of age 150, the last that a
    // block takes, and the named slot is the 152nd newest.
    draw.test.make_blocks(151);
    let slots = draw.test.hashed_slots();
    assert_eq!(slots.len(), 512);
    assert_eq!(slots[WINDOW - 2], named + 1);
    assert_eq!(slots[WINDOW - 1], named);
    let event: DrawRequested = draw.test.send(&[first], &[]).event();
    assert_eq!(event.vrf_seed, draw.seed(named));
    assert_eq!(event.vrf_requested_slot, named + 152);

    // One block more, and it is the 153rd: the same request, for the other
    // raffle, has lapsed with the read's blockhash. The sysvar still has the
    // slot's hash.
    draw.test.make_blocks(1);
    assert_eq!(draw.test.hashed_slots()[WINDOW], named);
    assert!(draw.test.slot_hash(named).is_some());
    let before = draw.test.svm.get_account(&other).unwrap();
    let failed = draw.fail(second);
    assert_eq!(failed_program(&failed), raffles::ID);
    assert_eq!(
        custom_error(&failed),
        u32::from(RaffleError::SeedSlotNotRecent)
    );
    assert_eq!(draw.test.svm.get_account(&other).unwrap(), before);
    // A request that names a recent slot takes its place.
    let recent = draw.newest_slot();
    let request = request_draw(&draw.accounts_of(other, recent), recent);
    draw.test.send(&[request], &[]);

    let sentence = format!("one of the {WINDOW} newest");
    assert!(INSTRUCTIONS.contains(&sentence), "{sentence}");
}

/// Every slot that the window doesn't hold is refused: an older one that
/// the sysvar still has, one that it has dropped, the slot that the request
/// itself runs in, whose hash doesn't exist yet, and the slots after it.
#[test]
fn a_slot_outside_the_window_is_refused() {
    let mut draw = Draw::ended_with(1);
    let slots = draw.test.hashed_slots();
    let running = draw.test.slot();
    assert_eq!(slots[0] + 1, running);
    let created = draw.raffle_account();

    // A hash that the sysvar has, past the window: the request account is
    // the one of its seed, so it is the slot that is refused.
    for slot in [slots[WINDOW], slots[WINDOW + 1], slots[511]] {
        let request = draw.instruction(slot);
        assert_eq!(
            draw.refused(request),
            u32::from(RaffleError::SeedSlotNotRecent),
            "{slot}"
        );
    }
    // No hash at all, and so no seed to derive an account from.
    let any = Keypair::new().pubkey();
    for slot in [slots[511] - 1, 0, running, running + 1, u64::MAX] {
        assert_eq!(draw.test.slot_hash(slot), None);
        let request = draw.instruction_with(slot, any);
        assert_eq!(
            draw.refused(request),
            u32::from(RaffleError::SeedSlotNotRecent),
            "{slot}"
        );
    }
    assert_eq!(draw.raffle_account(), created);

    draw.request(slots[0]);
}

/// A slot in which no block was made has no hash, and can't be named. The
/// window counts blocks, and not slot numbers: on a chain whose leaders miss
/// three slots in four, the 152nd newest block is 604 slots back, and
/// counts.
#[test]
fn the_window_counts_blocks_and_a_skipped_slot_has_no_hash() {
    let mut draw = Draw::ended_with(1);
    draw.test.make_blocks_with_skips(200, 3);
    let slots = draw.test.hashed_slots();
    let running = draw.test.slot();
    assert_eq!((slots[0] - slots[1], running - slots[0]), (4, 4));

    let any = Keypair::new().pubkey();
    for skipped in [slots[0] + 1, slots[0] - 1, running - 1] {
        let request = draw.instruction_with(skipped, any);
        assert_eq!(
            draw.refused(request),
            u32::from(RaffleError::SeedSlotNotRecent),
            "{skipped}"
        );
    }

    let last = slots[WINDOW - 1];
    assert_eq!(slots[0] - last, 4 * 151);
    let event: DrawRequested = draw.request(last).event();
    assert_eq!(event.vrf_seed, draw.seed(last));
}

// The request account.

/// The request account has to be new. Anyone can ask ORAO for any seed, the
/// raffle's among them, and see what ORAO answers. A raffle that took such a
/// request for its own would be bound to randomness that somebody may know
/// already: whoever sent the request could have looked first, and named
/// another slot instead. So the program refuses it, pending or answered, and
/// the raffle stays as it was. The next slot has another hash, the raffle
/// another seed, and ORAO a request that nobody has seen an answer to.
#[test]
fn a_request_account_that_exists_is_refused() {
    let mut draw = Draw::ended_with(2);
    let slot = draw.newest_slot();
    let seed = draw.seed(slot);
    let request = draw.instruction(slot);
    let before = (draw.raffle_account(), draw.vault());

    // A stranger asks ORAO for the raffle's seed first, at its own cost.
    let stranger = draw.test.stranger();
    let squat = draw.orao.request_instruction(stranger.pubkey(), seed);
    draw.test.send(&[squat], &[&stranger]);
    let squatted = Orao::request(&draw.test, &seed).unwrap();
    assert!(squatted.pending().is_some());
    assert_eq!(*squatted.client(), stranger.pubkey());
    assert_eq!(
        draw.refused(request.clone()),
        u32::from(RaffleError::VrfRequestExists)
    );

    // ORAO answers the stranger: the randomness of that seed is public.
    let randomness = draw.orao.fulfill_by_quorum(&mut draw.test, &seed);
    assert_ne!(randomness, [0; 64]);
    assert_eq!(
        draw.refused(request),
        u32::from(RaffleError::VrfRequestExists)
    );
    assert_eq!((draw.raffle_account(), draw.vault()), before);

    // ORAO itself takes a seed once, and closes no request: the account is
    // there for good, and a second request for the seed fails in ORAO too.
    // The system program's error 0, "already in use".
    let again = draw.orao.request_instruction(stranger.pubkey(), seed);
    let failed = draw.test.try_send(&[again], &[&stranger]).unwrap_err();
    assert_eq!(failed_program(&failed), system_program::ID);
    assert_eq!(custom_error(&failed), 0);
    assert!(Orao::request(&draw.test, &seed)
        .unwrap()
        .fulfilled()
        .is_some());

    // The next block's hash makes another seed, which nobody has asked for.
    draw.test.make_blocks(1);
    let next = draw.newest_slot();
    let event: DrawRequested = draw.request(next).event();
    assert_ne!(event.vrf_seed, seed);
    let own = Orao::request(&draw.test, &event.vrf_seed).unwrap();
    assert!(own.pending().is_some());
    assert_eq!(*own.client(), pda::vault(&draw.raffle).0);
    assert_eq!(draw.stored().vrf_seed, event.vrf_seed);
}

/// Lamports at the request account's address are no obstacle. Anyone knows
/// the address of a recent slot's seed, and can send lamports there, which
/// is no request: ORAO still creates the account, and the vault pays what is
/// missing of its rent.
#[test]
fn lamports_at_the_request_accounts_address_are_no_obstacle() {
    let mut draw = Draw::ended_with(1);
    let slot = draw.newest_slot();
    let seed = draw.seed(slot);
    let (address, _) = vrf::find_request_address(&seed);
    let stranger = draw.test.stranger();
    let sent = rent(&draw.test, 0);
    draw.test.send(
        &[system_instruction::transfer(
            &stranger.pubkey(),
            &address,
            sent,
        )],
        &[&stranger],
    );
    let account = draw.test.svm.get_account(&address).unwrap();
    assert_eq!(
        (account.owner, account.lamports),
        (system_program::ID, sent)
    );
    let vault = draw.vault();

    let event: DrawRequested = draw.request(slot).event();

    assert_eq!(event.vrf_request, address);
    assert!(Orao::request(&draw.test, &seed)
        .unwrap()
        .pending()
        .is_some());
    let request_rent = rent(&draw.test, usize::from(VRF_REQUEST_SPACE));
    assert_eq!(draw.test.lamports(&address), request_rent);
    assert_eq!(
        vault - draw.vault(),
        Orao::fee(&draw.test) + request_rent - sent
    );
}

/// The places of `request_draw`'s accounts, as section 3 of the document
/// has them.
const CONFIG: usize = 0;
const RAFFLE: usize = 1;
const VAULT: usize = 2;
const SLOT_HASHES: usize = 3;
const VRF_NETWORK_STATE: usize = 4;
const VRF_TREASURY: usize = 5;
const VRF_PREVIOUS_REQUEST: usize = 6;
const VRF_REQUEST: usize = 7;
const VRF_PROGRAM: usize = 8;
const SYSTEM_PROGRAM: usize = 9;
const EVENT_AUTHORITY: usize = 10;
const PROGRAM: usize = 11;

/// The request account is at ORAO's address for the raffle's seed, and
/// nowhere else: the program derives the address itself, and takes no bump
/// from its caller. Another account in its place is a malformed instruction,
/// and gets Anchor's error for an account that isn't where its seeds put it,
/// which names it.
#[test]
fn the_request_account_is_the_one_of_the_raffles_seed() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    draw.enter_in(other, 1);
    draw.test.set_time(END);
    let slots = draw.test.hashed_slots();
    let slot = slots[0];
    let seed = draw.seed(slot);
    let (own, bump) = vrf::find_request_address(&seed);
    let created = draw.raffle_account();
    // The address that the next bump down gives the same seeds, where it
    // gives one: ORAO's own derivation would refuse it too.
    let next_bump = (0..bump).rev().find_map(|bump| {
        Pubkey::create_program_address(
            &[b"orao-vrf-randomness-request", &seed, &[bump]],
            &orao_solana_vrf::ID,
        )
        .ok()
    });

    for in_its_place in [
        // The other raffle's request for the same slot, this raffle's for
        // another slot, and its second request's for this one.
        vrf::find_request_address(&draw.seed_of(other, 1, slot)).0,
        vrf::find_request_address(&draw.seed(slots[1])).0,
        vrf::find_request_address(&draw.seed_of(draw.raffle, 2, slot)).0,
        next_bump.expect("no bump below the canonical one gives an address"),
        // ORAO's network state, the raffle's vault, and nobody's address.
        vrf::NETWORK_STATE,
        pda::vault(&draw.raffle).0,
        Keypair::new().pubkey(),
    ] {
        assert_ne!(in_its_place, own);
        let request = draw.instruction_with(slot, in_its_place);
        assert_eq!(
            draw.refused_at(request, "vrf_request"),
            u32::from(ErrorCode::ConstraintSeeds)
        );
    }
    assert_eq!(draw.raffle_account(), created);
    assert!(Orao::request(&draw.test, &seed).is_none());

    let event: DrawRequested = draw.request(slot).event();
    assert_eq!(event.vrf_request, own);
}

/// Another account in the place of one of the instruction's own fails in
/// Anchor, before the program looks at the raffle, with the error for that
/// account by its name. The hash that a request mixes into its seed comes
/// from the SlotHashes sysvar itself: an account that only reads like it, at
/// another address, is refused, and so is a copy of ORAO's network state.
#[test]
fn another_account_in_the_place_of_one_of_the_requests_own_is_refused() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    draw.enter_in(other, 1);
    draw.test.set_time(END);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    let created = draw.raffle_account();
    let vault = draw.vault();
    // A config of the program's at another address, an account that reads
    // as the sysvar and names a hash of its maker's choosing, and a copy of
    // ORAO's network state.
    let forged_config = draw.test.forged_config(draw.deployer.pubkey());
    let copy_of = |draw: &mut Draw, address: Pubkey| {
        let account = draw.test.svm.get_account(&address).unwrap();
        let copy = Keypair::new().pubkey();
        draw.test.svm.set_account(copy, account).unwrap();
        copy
    };
    let forged_slot_hashes = copy_of(&mut draw, SlotHashes::id());
    let forged_network_state = copy_of(&mut draw, vrf::NETWORK_STATE);
    let wallet = draw.test.stranger().pubkey();
    let nobody = Keypair::new().pubkey();

    for (place, in_its_place, name, error) in [
        (CONFIG, forged_config, "config", ErrorCode::ConstraintSeeds),
        (
            CONFIG,
            draw.raffle,
            "config",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (CONFIG, nobody, "config", ErrorCode::AccountNotInitialized),
        (
            RAFFLE,
            pda::config().0,
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            RAFFLE,
            wallet,
            "raffle",
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (RAFFLE, nobody, "raffle", ErrorCode::AccountNotInitialized),
        // Another raffle, with this one's vault: the vault is the raffle's
        // own, at the address of the raffle that is passed.
        (RAFFLE, other, "vault", ErrorCode::ConstraintSeeds),
        (
            VAULT,
            pda::vault(&other).0,
            "vault",
            ErrorCode::ConstraintSeeds,
        ),
        (VAULT, wallet, "vault", ErrorCode::ConstraintSeeds),
        (
            VAULT,
            draw.raffle,
            "vault",
            ErrorCode::AccountNotSystemOwned,
        ),
        (
            SLOT_HASHES,
            forged_slot_hashes,
            "slot_hashes",
            ErrorCode::ConstraintAddress,
        ),
        (
            SLOT_HASHES,
            anchor_lang::prelude::Clock::id(),
            "slot_hashes",
            ErrorCode::ConstraintAddress,
        ),
        (
            VRF_NETWORK_STATE,
            forged_network_state,
            "vrf_network_state",
            ErrorCode::ConstraintAddress,
        ),
        (
            VRF_PROGRAM,
            mpl_core::ID,
            "vrf_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            VRF_PROGRAM,
            system_program::ID,
            "vrf_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            SYSTEM_PROGRAM,
            orao_solana_vrf::ID,
            "system_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            EVENT_AUTHORITY,
            wallet,
            "event_authority",
            ErrorCode::ConstraintAddress,
        ),
    ] {
        let mut wrong = request.clone();
        assert_ne!(wrong.accounts[place].pubkey, in_its_place);
        wrong.accounts[place].pubkey = in_its_place;
        assert_eq!(
            draw.refused_at(wrong, name),
            u32::from(error),
            "{name}: {in_its_place}"
        );
    }

    // Without the program among its accounts the instruction can't emit,
    // and fails in the runtime. A first request has the program's address
    // in the previous request's place as well, which Anchor reads as none:
    // that is enough for the runtime.
    let mut wrong = request.clone();
    for place in [VRF_PREVIOUS_REQUEST, PROGRAM] {
        assert_eq!(wrong.accounts[place].pubkey, raffles::ID);
        wrong.accounts[place].pubkey = mpl_core::ID;
    }
    assert_eq!(
        draw.fail(wrong).err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );

    // The treasury is ORAO's to check: against the one its network state
    // names.
    let mut wrong = request.clone();
    wrong.accounts[VRF_TREASURY].pubkey = wallet;
    assert_eq!(
        draw.refused_by(wrong, orao_solana_vrf::ID),
        UNKNOWN_TREASURY_GIVEN
    );

    assert_eq!((draw.raffle_account(), draw.vault()), (created, vault));
    draw.test.send(&[request], &[]);
}

/// A request writes five accounts: the raffle, the vault, which pays, and
/// ORAO's three, the network state, which counts the request, the treasury,
/// which takes the fee, and the request account, which ORAO creates. One
/// that isn't passed as writable fails in Anchor, by its name.
#[test]
fn a_request_writes_the_raffle_the_vault_and_oraos_three_accounts() {
    let mut draw = Draw::ended_with(1);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    let written: Vec<bool> = request
        .accounts
        .iter()
        .map(|meta| meta.is_writable)
        .collect();
    assert_eq!(
        written,
        [false, true, true, false, true, true, false, true, false, false, false, false]
    );
    // A first request passes no previous one: the program's own address in
    // its place, which Anchor reads as none.
    assert_eq!(request.accounts[VRF_PREVIOUS_REQUEST].pubkey, raffles::ID);
    let created = draw.raffle_account();

    for (place, name) in [
        (RAFFLE, "raffle"),
        (VAULT, "vault"),
        (VRF_NETWORK_STATE, "vrf_network_state"),
        (VRF_TREASURY, "vrf_treasury"),
        (VRF_REQUEST, "vrf_request"),
    ] {
        let mut read_only = request.clone();
        read_only.accounts[place].is_writable = false;
        assert_eq!(
            draw.refused_at(read_only, name),
            u32::from(ErrorCode::ConstraintMut),
            "{name}"
        );
    }
    assert_eq!(draw.raffle_account(), created);

    draw.test.send(&[request], &[]);
}

// Who pays, and what a vault that can't.

/// A request is paid at the prices of its own moment: ORAO's fee as its
/// network state has it, and the rent of the request account as the Rent
/// sysvar has it. A vault that can't pay fails the request whole, in one of
/// three ways, and the raffle stays as it was: Active, with nothing
/// requested (docs/instructions.md, section 9).
///
/// - It holds less than the request account's rent: the system program
///   refuses to create the account.
/// - It holds that, and less than ORAO's fee on top: ORAO refuses.
/// - It holds both, and what is left would be less than an account may
///   hold, and more than nothing: the runtime refuses the transaction.
///
/// Anyone can send the vault what is missing, and the same request then
/// goes through.
#[test]
fn a_vault_that_cannot_pay_fails_the_request_whole() {
    /// What a vault is short of, by how the request fails.
    #[derive(Debug, PartialEq)]
    enum ShortOf {
        /// The system program's error 1, "insufficient funds".
        Rent,
        /// ORAO's, which is the runtime's own error for it, without a
        /// number.
        Fee,
        /// The runtime's, for the transaction: no program fails.
        ItsOwnMinimum,
    }
    let fee = 300_000;
    let (request_rent, minimum) = {
        let draw = Draw::new();
        assert_eq!(Orao::fee(&draw.test), fee);
        (
            rent(&draw.test, usize::from(VRF_REQUEST_SPACE)),
            rent(&draw.test, 0),
        )
    };

    for (holds, short) in [
        (0, ShortOf::Rent),
        (minimum, ShortOf::Rent),
        (request_rent - 1, ShortOf::Rent),
        (request_rent, ShortOf::Fee),
        (request_rent + fee - 1, ShortOf::Fee),
        (request_rent + fee + 1, ShortOf::ItsOwnMinimum),
        (request_rent + fee + minimum - 1, ShortOf::ItsOwnMinimum),
    ] {
        let mut draw = Draw::ended_with(1);
        draw.set_vault(holds);
        let slot = draw.newest_slot();
        let seed = draw.seed(slot);
        let request = draw.instruction(slot);
        let created = draw.raffle_account();

        let failed = draw.fail(request.clone());
        let failure = match &failed.err {
            TransactionError::InstructionError(0, InstructionError::Custom(1)) => {
                assert_eq!(failed_program(&failed), system_program::ID);
                ShortOf::Rent
            }
            TransactionError::InstructionError(0, InstructionError::InsufficientFunds) => {
                assert_eq!(failed_program(&failed), orao_solana_vrf::ID);
                ShortOf::Fee
            }
            TransactionError::InsufficientFundsForRent { .. } => ShortOf::ItsOwnMinimum,
            other => panic!("{holds}: {other:?}\n{}", failed.meta.pretty_logs()),
        };
        assert_eq!(failure, short, "{holds}");
        // Nothing of the request stays.
        assert_eq!(draw.raffle_account(), created, "{holds}");
        assert_eq!(draw.vault(), holds, "{holds}");
        assert!(Orao::request(&draw.test, &seed).is_none(), "{holds}");
        assert_eq!(draw.stored().state().unwrap(), RaffleState::Active);

        // A stranger sends the vault what it is short of: the fee, the rent
        // and its own minimum. The same request goes through.
        let stranger = draw.test.stranger();
        let missing = request_rent + fee + minimum - holds;
        let (vault, _) = pda::vault(&draw.raffle);
        draw.test.send(
            &[system_instruction::transfer(
                &stranger.pubkey(),
                &vault,
                missing,
            )],
            &[&stranger],
        );
        let event: DrawRequested = draw.test.send(&[request], &[]).event();
        assert_eq!(event.vrf_seed, seed, "{holds}");
        assert_eq!(draw.vault(), minimum, "{holds}");
    }

    // A vault that holds the fee and the rent to the lamport pays both, and
    // is gone: an account can hold nothing. ORAO's answer brings it back,
    // with the rent that the request no longer needs.
    let mut draw = Draw::ended_with(1);
    draw.set_vault(request_rent + fee);
    let slot = draw.newest_slot();
    let event: DrawRequested = draw.request(slot).event();
    let (vault, _) = pda::vault(&draw.raffle);
    assert_eq!(draw.test.svm.get_account(&vault), None);
    draw.orao.fulfill_by_quorum(&mut draw.test, &event.vrf_seed);
    assert_eq!(
        draw.vault(),
        request_rent - rent(&draw.test, FULFILLED_SPACE)
    );
}

/// The draw fee is counted at the create's prices, and a request is paid at
/// its own (docs/instructions.md, section 3). A rent that has risen fourfold
/// since the create, or a fee that ORAO has raised past what the vault
/// holds, leaves the vault short of even its first request: the request
/// fails whole, and goes through once the vault holds what it costs by then.
#[test]
fn a_request_is_paid_at_the_prices_of_its_own_moment() {
    // The rent rises between the create and the draw.
    let mut draw = Draw::ended_with(1);
    let funded = draw.vault();
    assert_eq!(funded, draw.test.draw_fee());
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    let created = draw.raffle_account();
    draw.test
        .svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(4 * 6_960));
    let request_rent = rent(&draw.test, usize::from(VRF_REQUEST_SPACE));
    assert!(request_rent > funded);

    let failed = draw.fail(request.clone());
    assert_eq!(failed_program(&failed), system_program::ID);
    assert_eq!(custom_error(&failed), 1);
    assert_eq!(
        (draw.raffle_account(), draw.vault()),
        (created.clone(), funded)
    );

    let stranger = draw.test.stranger();
    let (vault, _) = pda::vault(&draw.raffle);
    let missing = request_rent + Orao::fee(&draw.test) + rent(&draw.test, 0) - funded;
    draw.test.svm.airdrop(&stranger.pubkey(), missing).unwrap();
    draw.test.send(
        &[system_instruction::transfer(
            &stranger.pubkey(),
            &vault,
            missing,
        )],
        &[&stranger],
    );
    draw.test.send(&[request], &[]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawing);

    // ORAO raises its fee past what the vault holds, and lowers it again.
    let mut draw = Draw::ended_with(1);
    let funded = draw.vault();
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    let created = draw.raffle_account();
    let devnets = Orao::fee(&draw.test);
    Orao::set_fee(&mut draw.test, funded);

    let failed = draw.fail(request.clone());
    assert_eq!(
        failed.err,
        TransactionError::InstructionError(0, InstructionError::InsufficientFunds)
    );
    assert_eq!(failed_program(&failed), orao_solana_vrf::ID);
    assert_eq!((draw.raffle_account(), draw.vault()), (created, funded));

    Orao::set_fee(&mut draw.test, devnets);
    draw.test.send(&[request], &[]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawing);
}

/// At today's rent and ORAO's fee on mainnet, the draw fee is what the
/// documents give, and a request takes out of the vault what the fee was
/// counted with: after the first, the vault holds two more like it and its
/// own minimum, to the lamport. ORAO's answer returns most of the request
/// account's rent.
#[test]
fn at_todays_rent_the_vault_pays_for_three_requests_like_the_first() {
    let mut test = Test::new();
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let mut draw = Draw::on(test);
    Orao::set_fee(&mut draw.test, VRF_REQUEST_FEE_LAMPORTS);
    draw.enter(1);
    draw.test.set_time(END);
    let (request_rent, kept, minimum) = (
        rent(&draw.test, usize::from(VRF_REQUEST_SPACE)),
        rent(&draw.test, FULFILLED_SPACE),
        rent(&draw.test, 0),
    );
    assert_eq!(
        (request_rent, kept, minimum),
        (4_455_160, 1_346_200, 650_240)
    );
    let funded = draw.vault();
    assert_eq!(funded, 15_515_720);
    let slot = draw.newest_slot();

    let event: DrawRequested = draw.request(slot).event();

    let request = VRF_REQUEST_FEE_LAMPORTS + request_rent;
    assert_eq!(request, 4_955_160);
    assert_eq!(funded - draw.vault(), request);
    assert_eq!(
        draw.vault(),
        u64::from(DRAW_FEE_REQUESTS - 1) * request + minimum
    );
    draw.orao.fulfill_by_quorum(&mut draw.test, &event.vrf_seed);
    let returned = request_rent - kept;
    assert_eq!(returned, 3_108_960);
    assert_eq!(draw.vault(), funded - request + returned);
    // What a draw that ORAO answers at once costs the creator: ORAO's fee,
    // and the rent that the request account keeps for good.
    let cost = funded - draw.vault();
    assert_eq!(cost, 1_846_200);

    for figure in [
        format!(
            "a request takes {} lamports out of the vault",
            grouped_lamports(request)
        ),
        format!(
            "returns {} of them to the vault",
            grouped_lamports(returned)
        ),
        format!("costs its creator {} lamports", grouped_lamports(cost)),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
}

/// `4955160` as the documents write it: `4,955,160`.
fn grouped_lamports(lamports: u64) -> String {
    let digits = lamports.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// ORAO can take its fee in a token of its own as well, where its network
/// state has one: into a treasury of that token, from token accounts that
/// the payer brings. A request brings none, and pays in lamports. With the
/// token's treasury in the treasury's place it fails in ORAO, and with the
/// treasury of the lamports it goes through as always, whatever ORAO has set
/// for the token.
#[test]
fn a_request_pays_orao_in_lamports_whatever_orao_takes_in_its_token() {
    let mut draw = Draw::ended_with(1);
    let mint = token(&mut draw.test, 9);
    let orao = draw.test.stranger();
    give(&mut draw.test, mint, orao.pubkey(), 1_000);
    let token_treasury =
        anchor_spl::associated_token::get_associated_token_address(&orao.pubkey(), &mint);
    Orao::set_token_fee(&mut draw.test, mint, token_treasury, 5);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    let created = draw.raffle_account();
    let vault = draw.vault();

    let mut in_tokens = request.clone();
    in_tokens.accounts[VRF_TREASURY].pubkey = token_treasury;
    let failed = draw.fail(in_tokens);
    assert_eq!(failed_program(&failed), orao_solana_vrf::ID);
    assert_eq!(
        failed.err,
        TransactionError::InstructionError(0, InstructionError::InvalidAccountData)
    );
    assert_eq!((draw.raffle_account(), draw.vault()), (created, vault));
    assert_eq!(draw.test.tokens(&token_treasury), 1_000);

    draw.test.send(&[request], &[]);
    let request_rent = rent(&draw.test, usize::from(VRF_REQUEST_SPACE));
    assert_eq!(vault - draw.vault(), Orao::fee(&draw.test) + request_rent);
    assert_eq!(draw.test.tokens(&token_treasury), 1_000);
}

// What follows a request.

/// ORAO's authorities answer the request, as they do on a cluster: each
/// signs the seed, and once a quorum of them has, the request holds the XOR
/// of their signatures as its randomness. The request account shrinks to
/// what a fulfilled one needs, and the rent it no longer needs goes to its
/// client, which is the raffle's vault.
///
/// Nothing of the raffle changes with the answer: it is Drawing, without a
/// winner, until an instruction reads the randomness (PIG-146).
#[test]
fn orao_answers_a_request_and_returns_its_spare_rent_to_the_vault() {
    let mut draw = Draw::ended_with(3);
    let slot = draw.newest_slot();
    let event: DrawRequested = draw.request(slot).event();
    let seed = event.vrf_seed;
    let drawing = draw.raffle_account();
    let vault = draw.vault();
    let quorum = draw.orao.quorum();
    assert!(
        quorum >= 2,
        "the pending checks need at least one answer below quorum"
    );

    // Below the quorum the request is pending, and holds the answers so far.
    for authority in 0..quorum - 1 {
        draw.orao.fulfill(&mut draw.test, &seed, authority);
        let request = Orao::request(&draw.test, &seed).unwrap();
        assert_eq!(request.pending().unwrap().responses.len(), authority + 1);
        assert_eq!(draw.vault(), vault);
    }
    draw.orao.fulfill(&mut draw.test, &seed, quorum - 1);

    let request = Orao::request(&draw.test, &seed).unwrap();
    let fulfilled = request.fulfilled().expect("a quorum has answered");
    assert_eq!(fulfilled.seed, seed);
    assert_eq!(fulfilled.client, pda::vault(&draw.raffle).0);
    // Anyone can recompute it from the authorities' answers.
    assert_eq!(fulfilled.randomness, draw.orao.randomness(&seed));
    assert_ne!(fulfilled.randomness, [0; 64]);
    let account = draw.test.svm.get_account(&event.vrf_request).unwrap();
    assert_eq!((account.data.len(), FULFILLED_SPACE), (137, 137));
    assert_eq!(account.lamports, rent(&draw.test, FULFILLED_SPACE));
    assert_eq!(
        draw.vault() - vault,
        rent(&draw.test, usize::from(VRF_REQUEST_SPACE)) - rent(&draw.test, FULFILLED_SPACE)
    );

    assert_eq!(draw.raffle_account(), drawing);
    let raffle = draw.stored();
    assert_eq!(raffle.state().unwrap(), RaffleState::Drawing);
    assert_eq!(
        (raffle.vrf_randomness, raffle.winner),
        ([0; 64], Pubkey::default())
    );
}

// The order of the checks, and what a request costs to send.

/// A request with several things wrong fails at the first of them, in the
/// order of section 3 of the document: Anchor's checks of the accounts, then
/// the pause, the raffle's state, its end and its entries, the slot, the
/// request account's address and that it is new, and then whatever ORAO
/// refuses.
#[test]
fn a_requests_checks_come_in_the_documented_order() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    // Paused, cancelled, before its end, without an entry, with a slot past
    // the window, another account for the request, and another treasury.
    draw.pause(true);
    draw.edit_raffle(|raffle| {
        raffle.state = RaffleState::Cancelled.into();
        raffle.total_entries = 0;
    });
    let slots = draw.test.hashed_slots();
    let (stale, slot) = (slots[WINDOW], slots[0]);
    let seed = draw.seed(slot);
    let (own, _) = vrf::find_request_address(&seed);
    let elsewhere = Keypair::new().pubkey();
    let stranger = draw.test.stranger();
    let request = |draw: &Draw, slot: u64, request: Pubkey, treasury: Pubkey| {
        let mut accounts = request_draw_accounts(draw.raffle, treasury, request);
        accounts.vrf_treasury = treasury;
        request_draw(&accounts, slot)
    };
    let wrong_treasury = stranger.pubkey();
    let treasury = draw.orao.treasury;

    // Anchor's own checks come before the program's: another raffle's
    // vault, under the pause.
    let mut with_another_vault = request(&draw, stale, elsewhere, wrong_treasury);
    with_another_vault.accounts[VAULT].pubkey = pda::vault(&other).0;
    assert_eq!(
        draw.refused_at(with_another_vault, "vault"),
        u32::from(ErrorCode::ConstraintSeeds)
    );

    let everything_wrong = request(&draw, stale, elsewhere, wrong_treasury);
    assert_eq!(
        draw.refused(everything_wrong.clone()),
        u32::from(RaffleError::Paused)
    );
    draw.pause(false);
    assert_eq!(
        draw.refused(everything_wrong.clone()),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Active.into());
    assert_eq!(
        draw.refused(everything_wrong.clone()),
        u32::from(RaffleError::RaffleNotEnded)
    );
    draw.test.set_time(END);
    assert_eq!(
        draw.refused(everything_wrong.clone()),
        u32::from(RaffleError::RaffleHasNoEntries)
    );
    draw.edit_raffle(|raffle| raffle.total_entries = 1);
    assert_eq!(
        draw.refused(everything_wrong),
        u32::from(RaffleError::SeedSlotNotRecent)
    );
    let elsewhere_request = request(&draw, slot, elsewhere, wrong_treasury);
    assert_eq!(
        draw.refused_at(elsewhere_request, "vrf_request"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    // The seed's own account, which a stranger has asked ORAO for.
    let squat = draw.orao.request_instruction(stranger.pubkey(), seed);
    draw.test.send(&[squat], &[&stranger]);
    let squatted = request(&draw, slot, own, wrong_treasury);
    assert_eq!(
        draw.refused(squatted),
        u32::from(RaffleError::VrfRequestExists)
    );
    // The next slot's seed is nobody's yet. What is left is ORAO's to
    // refuse.
    draw.test.make_blocks(1);
    let slot = draw.newest_slot();
    let (own, _) = vrf::find_request_address(&draw.seed(slot));
    let with_another_treasury = request(&draw, slot, own, wrong_treasury);
    assert_eq!(
        draw.refused_by(with_another_treasury, orao_solana_vrf::ID),
        UNKNOWN_TREASURY_GIVEN
    );
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Active);

    let right = request(&draw, slot, own, treasury);
    draw.test.send(&[right], &[]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawing);
}

/// What the compute budget has to cover of a request with its request
/// account found at the first try: well above what the tests see, since the
/// ORAO of a cluster may come to cost more than the one among the fixtures.
const FOUND_AT_ONCE_BAR: u64 = 45_000;
/// What a compute-unit limit has to cover of a request, where nothing
/// simulated it.
const FALLBACK_COMPUTE_LIMIT: u64 = 100_000;

/// A request fits a transaction with room to spare, also behind the two
/// instructions that set a priority fee, and needs no more compute than an
/// instruction has by default.
///
/// Its compute is what it costs with the request account's address found at
/// the first try, and 3,000 units for each further try: the program
/// searches for that address's bump, and ORAO searches for it again. How
/// many tries that takes differs from one seed to the next, so the test
/// takes them out by the bump before it compares anything.
#[test]
fn a_request_fits_a_transaction_and_the_default_compute_budget() {
    let mut draw = Draw::ended_with(1);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    let (_, bump) = vrf::find_request_address(&draw.seed(slot));
    let [limit, price] = priority_fee(200_000, 1_000);

    // As anyone sends it: the sender pays the fee. On its own, and with a
    // priority fee.
    let payer = draw.test.payer.pubkey();
    let size = |instructions: &[Instruction]| {
        let message = Message::new_with_blockhash(
            instructions,
            Some(&payer),
            &draw.test.svm.latest_blockhash(),
        );
        wire_size(&message)
    };
    let data = request.data.len();
    let bytes = size(std::slice::from_ref(&request));
    let with_a_priority_fee = size(&[limit.clone(), price.clone(), request.clone()]);
    let sent = draw.test.send(&[limit, price, request], &[]);

    // The figures docs/instructions.md gives.
    assert_eq!((data, bytes, with_a_priority_fee), (16, 517, 569));
    for figure in [
        format!("`request_draw`'s data is {data} bytes"),
        format!("{bytes} bytes of the {}", grouped(MAX_TRANSACTION_BYTES)),
        format!("{with_a_priority_fee} with a priority fee"),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }

    // Two searches for the one address: the program's, and ORAO's.
    let further_tries = u64::from(u8::MAX - bump);
    let units = sent.meta.compute_units_consumed;
    let found_at_once = units - 2 * UNITS_PER_TRY * further_tries;
    println!("a request used {units} units, {found_at_once} without {further_tries} further tries");
    assert!(
        found_at_once < FOUND_AT_ONCE_BAR,
        "{found_at_once} of {units}"
    );
    // About 32,900 in the tests, the two instructions in front included.
    let about = (found_at_once + 50) / 100 * 100;
    let spare_tries = (FALLBACK_COMPUTE_LIMIT - FOUND_AT_ONCE_BAR) / (2 * UNITS_PER_TRY);
    assert_eq!(spare_tries, 18);
    for figure in [
        format!("about {} compute units", grouped_lamports(about)),
        format!(
            "Without a simulation, {}",
            grouped_lamports(FALLBACK_COMPUTE_LIMIT)
        ),
        format!("room for {spare_tries} further tries"),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawing);
}

/// The data is the slot: eight bytes after the discriminator. Data that
/// stops short of them doesn't read as the argument, and fails in Anchor.
#[test]
fn a_request_whose_data_is_not_its_slot_is_refused() {
    let mut draw = Draw::ended_with(1);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    assert_eq!(request.data.len(), 8 + 8);
    assert_eq!(request.data[8..], slot.to_le_bytes());
    let created = draw.raffle_account();

    // One byte short of the slot, and no argument at all.
    for len in [request.data.len() - 1, 8] {
        let mut cut = request.clone();
        cut.data.truncate(len);
        assert_eq!(
            draw.refused(cut),
            u32::from(ErrorCode::InstructionDidNotDeserialize),
            "{len}"
        );
    }
    assert_eq!(draw.raffle_account(), created);

    draw.test.send(&[request], &[]);
}

// Asking again: a later request.

/// Spec E-D4: ORAO doesn't answer, and once the retry timeout has passed
/// since the request, anyone asks again. The raffle stays Drawing, and
/// records the new request: its number, the slot it ran in and its seed,
/// which the draw takes from then on. `draw_requested_at` stays the first
/// request's. ORAO has the new request, pending, with the vault as its
/// client, and still has the first, unanswered. The vault pays for the new
/// one as for the first, and the sender pays the transaction's fee and
/// nothing else.
///
/// Every attempt is on the chain: an event, and an account of ORAO's, for
/// each of three requests.
#[test]
fn an_unanswered_request_is_asked_for_again_after_the_retry_timeout() {
    let mut draw = Draw::ended_with(3);
    let slot = draw.newest_slot();
    let first: DrawRequested = draw.request(slot).event();
    // None of ORAO's authorities answers.
    let request = Orao::request(&draw.test, &first.vrf_seed).unwrap();
    assert!(request.pending().unwrap().responses.is_empty());
    draw.test.set_time(END + 5 * 60);
    draw.wait_for_the_retry();
    let landed_in = draw.test.slot();
    assert_eq!(
        landed_in,
        first.vrf_requested_slot + VRF_RETRY_TIMEOUT_SLOTS
    );
    let slot = draw.newest_slot();
    let seed = draw.seed_of(draw.raffle, 2, slot);
    let (request_address, _) = vrf::find_request_address(&seed);
    let requested = draw.stored();
    let instruction = draw.again(slot);
    assert!(instruction.accounts.iter().all(|meta| !meta.is_signer));
    // A wallet that has nothing to do with the raffle sends it.
    let stranger = draw.test.stranger();
    draw.test.payer = stranger.insecure_clone();
    let vault = draw.vault();
    let sender = draw.test.lamports(&stranger.pubkey());

    let sent = draw.test.send(&[instruction], &[]);

    assert_eq!(sent.events().len(), 1);
    assert_eq!(
        sent.event::<DrawRequested>(),
        DrawRequested {
            raffle: draw.raffle,
            total_entries: 3,
            draw_requested_at: END,
            vrf_requests: 2,
            vrf_requested_slot: landed_in,
            vrf_seed: seed,
            vrf_request: request_address,
        }
    );
    // The raffle records the new request, and nothing else of it moved,
    // byte for byte.
    let asked_again = Raffle {
        vrf_requests: 2,
        vrf_requested_slot: landed_in,
        vrf_seed: seed,
        ..requested
    };
    assert_eq!(draw.stored(), asked_again);
    assert_eq!(
        draw.raffle_account(),
        (stored(&asked_again), rent(&draw.test, Raffle::SPACE))
    );
    assert_eq!(asked_again.state().unwrap(), RaffleState::Drawing);
    // ORAO has both requests, each pending and unanswered, each the vault's.
    for seed in [first.vrf_seed, seed] {
        let request = Orao::request(&draw.test, &seed).unwrap();
        let pending = request.pending().expect("the request is pending");
        assert_eq!(pending.client, pda::vault(&draw.raffle).0);
        assert!(pending.responses.is_empty());
    }
    // The vault paid ORAO's fee and the new account's rent, and the sender
    // its one signature's fee.
    assert_eq!(
        vault - draw.vault(),
        Orao::fee(&draw.test) + rent(&draw.test, usize::from(VRF_REQUEST_SPACE))
    );
    assert_eq!(sender - draw.test.lamports(&stranger.pubkey()), 5_000);

    // A third, once the timeout has passed again since the second.
    draw.wait_for_the_retry();
    let third = draw.ask_again();
    assert_eq!((third.vrf_requests, third.draw_requested_at), (3, END));
    let events = [first.vrf_request, request_address, third.vrf_request];
    for (place, address) in events.iter().enumerate() {
        assert!(!events[..place].contains(address));
        let account = draw.test.svm.get_account(address).unwrap();
        assert_eq!(account.owner, orao_solana_vrf::ID);
    }
    assert_eq!(draw.stored().vrf_seed, third.vrf_seed);
}

/// A request that was asked for again stays with ORAO, and ORAO may still
/// answer it. That answer is never read: the draw takes the latest seed's
/// and no other, and the raffle's winner is the one that the latest answer
/// draws. The replaced request's spare rent comes back to the vault all the
/// same.
#[test]
fn the_answer_to_a_replaced_request_is_never_read() {
    let mut draw = Draw::new();
    let wallets = three_wallets(&mut draw);
    draw.test.set_time(END);
    let replaced = draw.requested();
    draw.wait_for_the_retry();
    let latest = draw.ask_again();
    let vault = draw.vault();

    // ORAO answers the replaced request, late.
    draw.orao.fulfill_by_quorum(&mut draw.test, &replaced);
    assert_eq!(
        draw.vault() - vault,
        rent(&draw.test, usize::from(VRF_REQUEST_SPACE)) - rent(&draw.test, FULFILLED_SPACE)
    );
    let drawing = draw.raffle_account();
    // Its account isn't the one of the raffle's seed, whichever position
    // comes with it, and the latest is still pending.
    for wallet in &wallets {
        let position = pda::entry_position(&draw.raffle, &wallet.pubkey()).0;
        let instruction = draw.fulfill_with(vrf::find_request_address(&replaced).0, position);
        assert_eq!(
            draw.refused_at(instruction, "vrf_request"),
            u32::from(ErrorCode::ConstraintSeeds)
        );
        let instruction = draw.fulfill(wallet);
        assert_eq!(
            draw.refused(instruction),
            u32::from(RaffleError::VrfRequestNotFulfilled)
        );
    }
    assert_eq!(draw.raffle_account(), drawing);

    // ORAO answers the latest: entry 6, the third wallet's.
    let randomness = draw.answer_drawing(6);
    let instruction = draw.fulfill(&wallets[2]);
    let event: WinnerDrawn = draw.test.send(&[instruction], &[]).event();

    assert_eq!((event.winner, event.winner_index), (wallets[2].pubkey(), 6));
    assert_eq!(
        (event.vrf_request, event.vrf_randomness),
        (latest.vrf_request, randomness)
    );
}

/// Spec E-D4: an answer that is out stands (PIG-114 §3). Once ORAO has
/// answered the latest request, nobody asks again, however long after the
/// timeout: the request is refused, the raffle and its vault stay as they
/// were, and anyone records the winner from that answer. Otherwise whoever
/// didn't like the winner could ask again, and drop it.
#[test]
fn a_request_that_orao_answered_is_not_asked_for_again() {
    let mut draw = Draw::new();
    let wallet = draw.enter(2);
    draw.test.set_time(END);
    draw.requested();
    draw.answer_drawing(1);
    draw.wait_for_the_retry();
    draw.test.make_blocks(1_000);
    draw.test.set_time(END + 30 * DAY);
    let drawing = draw.raffle_account();
    let vault = draw.vault();

    let slot = draw.newest_slot();
    let again = draw.again(slot);
    assert_eq!(
        draw.refused(again),
        u32::from(RaffleError::VrfRequestFulfilled)
    );

    assert_eq!((draw.raffle_account(), draw.vault()), (drawing, vault));
    let instruction = draw.fulfill(&wallet);
    let event: WinnerDrawn = draw.test.send(&[instruction], &[]).event();
    assert_eq!((event.winner, event.winner_index), (wallet.pubkey(), 1));
}

/// Spec E-D4, and security finding F-3: nor is a request asked for again
/// once any of ORAO's authorities has answered it. ORAO's randomness is what
/// a quorum's answers come to, and each authority answers in a transaction
/// of its own. So whoever sees the answer that completes the quorum before
/// it lands, a slot's leader for one, knows the winner it draws: a later
/// request let through then could land ahead of it, for a second draw. With
/// each count of answers short of the quorum, however long after the
/// timeout, the request is refused, and the raffle and its vault stay as
/// they were. The answers so far reveal nothing: the quorum's last answer
/// completes the request, and anyone records its winner.
#[test]
fn a_request_that_an_authority_answered_is_not_asked_for_again() {
    let mut draw = Draw::new();
    let wallet = draw.enter(2);
    draw.test.set_time(END);
    let seed = draw.requested();
    draw.wait_for_the_retry();
    draw.test.make_blocks(1_000);
    draw.test.set_time(END + 30 * DAY);
    let drawing = draw.raffle_account();
    let vault = draw.vault();
    let quorum = draw.orao.quorum();
    assert!(quorum >= 2, "a quorum of one leaves no answer short of it");

    for authority in 0..quorum - 1 {
        draw.orao.fulfill(&mut draw.test, &seed, authority);
        let request = Orao::request(&draw.test, &seed).unwrap();
        assert_eq!(request.pending().unwrap().responses.len(), authority + 1);

        let slot = draw.newest_slot();
        let again = draw.again(slot);
        assert_eq!(
            draw.refused(again),
            u32::from(RaffleError::VrfRequestPartlyAnswered),
            "{authority}"
        );
        assert_eq!(
            (draw.raffle_account(), draw.vault()),
            (drawing.clone(), vault),
            "{authority}"
        );
    }

    draw.orao.fulfill(&mut draw.test, &seed, quorum - 1);
    let instruction = draw.fulfill(&wallet);
    let event: WinnerDrawn = draw.test.send(&[instruction], &[]).event();
    assert_eq!(event.winner, wallet.pubkey());
    assert_eq!(
        (event.vrf_request, event.vrf_randomness),
        (
            vrf::find_request_address(&seed).0,
            draw.orao.randomness(&seed)
        )
    );
}

/// A later request reads ORAO's account for the raffle's latest seed, and
/// no other: the program derives the address itself. Without it the request
/// is malformed, as without any account it needs, and another account in
/// its place, an answered request among them, is refused as an account that
/// isn't where its seeds put it. Each error names `vrf_previous_request`. A
/// first request replaces nothing, and reads nothing in that place.
#[test]
fn a_later_request_reads_the_latest_requests_account_and_no_other() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    draw.enter_in(other, 1);
    draw.test.set_time(END);
    // The other raffle's first request, answered: a request of ORAO's, for
    // a seed of its own.
    let slot = draw.newest_slot();
    let other_seed = draw.seed_of(other, 1, slot);
    let other_request = request_draw(&draw.accounts_of(other, slot), slot);
    draw.test.send(&[other_request], &[]);
    draw.orao.fulfill_by_quorum(&mut draw.test, &other_seed);
    let answered = vrf::find_request_address(&other_seed).0;

    // A first request passes an answered request in the place, and it is
    // read as nothing.
    let mut first = draw.instruction(slot);
    first.accounts[VRF_PREVIOUS_REQUEST].pubkey = answered;
    let event: DrawRequested = draw.test.send(&[first], &[]).event();
    assert_eq!(event.vrf_requests, 1);
    draw.wait_for_the_retry();
    let slot = draw.newest_slot();
    let again = draw.again(slot);
    let latest = again.accounts[VRF_PREVIOUS_REQUEST].pubkey;
    assert_eq!(latest, event.vrf_request);
    let drawing = draw.raffle_account();
    let (_, bump) = vrf::find_request_address(&event.vrf_seed);
    let next_bump = (0..bump).rev().find_map(|bump| {
        Pubkey::create_program_address(
            &[b"orao-vrf-randomness-request", &event.vrf_seed, &[bump]],
            &orao_solana_vrf::ID,
        )
        .ok()
    });

    let mut without = again.clone();
    without.accounts[VRF_PREVIOUS_REQUEST].pubkey = raffles::ID;
    assert_eq!(
        draw.refused_at(without, "vrf_previous_request"),
        u32::from(ErrorCode::ConstraintAccountIsNone)
    );
    for in_its_place in [
        answered,
        // The request it would make, and the address of the next bump.
        again.accounts[VRF_REQUEST].pubkey,
        next_bump.expect("no bump below the canonical one gives an address"),
        vrf::NETWORK_STATE,
        draw.raffle,
        Keypair::new().pubkey(),
    ] {
        let mut wrong = again.clone();
        wrong.accounts[VRF_PREVIOUS_REQUEST].pubkey = in_its_place;
        assert_eq!(
            draw.refused_at(wrong, "vrf_previous_request"),
            u32::from(ErrorCode::ConstraintSeeds),
            "{in_its_place}"
        );
    }
    assert_eq!(draw.raffle_account(), drawing);

    let event: DrawRequested = draw.test.send(&[again], &[]).event();
    assert_eq!(event.vrf_requests, 2);
}

/// Spec E-D10: a pause blocks a later request as it blocks the first, and
/// moves no clock. The retry timeout counts from the latest request's slot
/// through the pause, the raffle's end and the first request's time stay
/// where they were, and once the pause is lifted the raffle asks again at
/// once.
#[test]
fn a_pause_blocks_a_later_request_and_moves_no_clock() {
    let mut draw = Draw::ended_with(2);
    draw.requested();
    let retry = draw.stored().retry_slot().unwrap();
    draw.pause(true);
    draw.wait_for_the_retry();
    draw.test.make_blocks(500);
    draw.test.set_time(END + DAY);
    let slot = draw.newest_slot();
    let again = draw.again(slot);
    let drawing = draw.raffle_account();

    assert_eq!(draw.refused(again.clone()), u32::from(RaffleError::Paused));
    assert_eq!(draw.raffle_account(), drawing);
    draw.pause(false);
    let event: DrawRequested = draw.test.send(&[again], &[]).event();

    assert_eq!((event.vrf_requests, event.draw_requested_at), (2, END));
    assert_eq!(event.vrf_requested_slot, retry + 500);
    assert_eq!(draw.stored().end_ts, END);
}

/// At today's rent and ORAO's fee on mainnet, the draw fee pays for the
/// first request and for two more while none is answered, and leaves the
/// vault its own minimum. A fourth request finds the vault short of the
/// request account's rent, and fails whole. The shortfall is the creator's
/// to cover (docs/instructions.md, section 9): it sends the vault what a
/// request costs, with a plain transfer, and the same request goes through.
#[test]
fn the_draw_fee_pays_for_three_pending_requests_and_the_creator_for_more() {
    let mut test = Test::new();
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let mut draw = Draw::on(test);
    Orao::set_fee(&mut draw.test, VRF_REQUEST_FEE_LAMPORTS);
    draw.enter(1);
    draw.test.set_time(END);
    let request = VRF_REQUEST_FEE_LAMPORTS + rent(&draw.test, usize::from(VRF_REQUEST_SPACE));
    let minimum = rent(&draw.test, 0);
    assert_eq!(draw.vault(), 15_515_720);

    draw.requested();
    for number in 2..=u32::from(DRAW_FEE_REQUESTS) {
        draw.wait_for_the_retry();
        assert_eq!(draw.ask_again().vrf_requests, number);
    }
    assert_eq!(draw.vault(), minimum);

    draw.wait_for_the_retry();
    let slot = draw.newest_slot();
    let fourth = draw.again(slot);
    let drawing = draw.raffle_account();
    let failed = draw.fail(fourth.clone());
    assert_eq!(failed_program(&failed), system_program::ID);
    assert_eq!(custom_error(&failed), 1);
    assert_eq!((draw.raffle_account(), draw.vault()), (drawing, minimum));

    let creator = draw.deployer.insecure_clone();
    assert_eq!(draw.stored().creator, creator.pubkey());
    let (vault, _) = pda::vault(&draw.raffle);
    draw.test.send(
        &[system_instruction::transfer(
            &creator.pubkey(),
            &vault,
            request,
        )],
        &[&creator],
    );
    let event: DrawRequested = draw.test.send(&[fourth], &[]).event();
    assert_eq!(event.vrf_requests, 4);
    assert_eq!(draw.vault(), minimum);
}

/// A later request with several things wrong fails at the first of them, in
/// the order of section 3 of the document: the pause, the raffle's state,
/// the retry timeout, the latest request's account and its answer, by a
/// quorum or short of one, the slot, the new request account's address and
/// that it is new, and then whatever ORAO refuses.
#[test]
fn a_later_requests_checks_come_in_the_documented_order() {
    let mut draw = Draw::ended_with(2);
    let replaced = draw.requested();
    let (latest, _) = vrf::find_request_address(&replaced);
    let stranger = draw.test.stranger();
    let elsewhere = Keypair::new().pubkey();
    // Paused, Drawn, before the timeout, without the latest request's
    // account, with a slot past the window, another account for the
    // request, and another treasury.
    draw.pause(true);
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Drawn.into());
    let request = |draw: &Draw, slot: u64, previous: Pubkey, request: Pubkey, treasury: Pubkey| {
        let mut accounts = request_draw_accounts(draw.raffle, treasury, request);
        accounts.vrf_previous_request = Some(previous);
        request_draw(&accounts, slot)
    };
    let stale = draw.test.hashed_slots()[WINDOW];
    let everything_wrong = request(&draw, stale, raffles::ID, elsewhere, stranger.pubkey());

    assert_eq!(
        draw.refused(everything_wrong.clone()),
        u32::from(RaffleError::Paused)
    );
    draw.pause(false);
    assert_eq!(
        draw.refused(everything_wrong.clone()),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Drawing.into());
    assert_eq!(
        draw.refused(everything_wrong.clone()),
        u32::from(RaffleError::VrfRequestTooRecent)
    );
    draw.wait_for_the_retry();
    let stale = draw.test.hashed_slots()[WINDOW];
    let without = request(&draw, stale, raffles::ID, elsewhere, stranger.pubkey());
    assert_eq!(
        draw.refused_at(without, "vrf_previous_request"),
        u32::from(ErrorCode::ConstraintAccountIsNone)
    );
    let elsewhere_previous = request(&draw, stale, elsewhere, elsewhere, stranger.pubkey());
    assert_eq!(
        draw.refused_at(elsewhere_previous, "vrf_previous_request"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    // ORAO answers the latest request, and the answer is taken away again:
    // the account as it was before. Then one authority answers, and that is
    // taken away too.
    let pending = draw.test.svm.get_account(&latest).unwrap();
    draw.orao.fulfill_by_quorum(&mut draw.test, &replaced);
    let answered = request(&draw, stale, latest, elsewhere, stranger.pubkey());
    assert_eq!(
        draw.refused(answered.clone()),
        u32::from(RaffleError::VrfRequestFulfilled)
    );
    draw.test.svm.set_account(latest, pending.clone()).unwrap();
    draw.orao.fulfill(&mut draw.test, &replaced, 0);
    assert_eq!(
        draw.refused(answered.clone()),
        u32::from(RaffleError::VrfRequestPartlyAnswered)
    );
    draw.test.svm.set_account(latest, pending).unwrap();
    assert_eq!(
        draw.refused(answered),
        u32::from(RaffleError::SeedSlotNotRecent)
    );
    let slot = draw.newest_slot();
    let elsewhere_request = request(&draw, slot, latest, elsewhere, stranger.pubkey());
    assert_eq!(
        draw.refused_at(elsewhere_request, "vrf_request"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    // The second request's own account, which a stranger has asked ORAO
    // for.
    let seed = draw.seed_of(draw.raffle, 2, slot);
    let (own, _) = vrf::find_request_address(&seed);
    let squat = draw.orao.request_instruction(stranger.pubkey(), seed);
    draw.test.send(&[squat], &[&stranger]);
    let squatted = request(&draw, slot, latest, own, stranger.pubkey());
    assert_eq!(
        draw.refused(squatted),
        u32::from(RaffleError::VrfRequestExists)
    );
    // The next slot's seed is nobody's yet. What is left is ORAO's to
    // refuse.
    draw.test.make_blocks(1);
    let slot = draw.newest_slot();
    let (own, _) = vrf::find_request_address(&draw.seed_of(draw.raffle, 2, slot));
    let with_another_treasury = request(&draw, slot, latest, own, stranger.pubkey());
    assert_eq!(
        draw.refused_by(with_another_treasury, orao_solana_vrf::ID),
        UNKNOWN_TREASURY_GIVEN
    );
    assert_eq!(draw.stored().vrf_requests, 1);

    let right = request(&draw, slot, latest, own, draw.orao.treasury);
    draw.test.send(&[right], &[]);
    assert_eq!(draw.stored().vrf_requests, 2);
}

/// What the compute budget has to cover of a later request with both
/// request accounts found at the first try: well above what the tests see.
const AGAIN_FOUND_AT_ONCE_BAR: u64 = 50_000;

/// A later request fits a transaction too: it brings the latest request's
/// account, 32 bytes more than a first request. Its compute is a first
/// request's with one search more, for that account's address: 1,500 units
/// for each further try of it, and 3,000 for each of the new request's.
#[test]
fn a_later_request_fits_a_transaction_and_the_default_compute_budget() {
    let mut draw = Draw::ended_with(1);
    let replaced = draw.requested();
    draw.wait_for_the_retry();
    let slot = draw.newest_slot();
    let again = draw.again(slot);
    let (_, previous_bump) = vrf::find_request_address(&replaced);
    let (_, bump) = vrf::find_request_address(&draw.seed_of(draw.raffle, 2, slot));
    let [limit, price] = priority_fee(200_000, 1_000);

    let payer = draw.test.payer.pubkey();
    let size = |instructions: &[Instruction]| {
        let message = Message::new_with_blockhash(
            instructions,
            Some(&payer),
            &draw.test.svm.latest_blockhash(),
        );
        wire_size(&message)
    };
    let bytes = size(std::slice::from_ref(&again));
    let with_a_priority_fee = size(&[limit.clone(), price.clone(), again.clone()]);
    let sent = draw.test.send(&[limit, price, again], &[]);

    // The figures docs/instructions.md gives.
    assert_eq!((bytes, with_a_priority_fee), (549, 601));
    for figure in [
        format!("A later request is {bytes} bytes"),
        format!("and {with_a_priority_fee} with a priority fee"),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }

    let further_tries = 2 * u64::from(u8::MAX - bump) + u64::from(u8::MAX - previous_bump);
    let units = sent.meta.compute_units_consumed;
    let found_at_once = units - UNITS_PER_TRY * further_tries;
    println!(
        "a later request used {units} units, {found_at_once} without {further_tries} further tries"
    );
    assert!(
        found_at_once < AGAIN_FOUND_AT_ONCE_BAR,
        "{found_at_once} of {units}"
    );
    let about = (found_at_once + 50) / 100 * 100;
    let spare_tries = (FALLBACK_COMPUTE_LIMIT - AGAIN_FOUND_AT_ONCE_BAR) / (2 * UNITS_PER_TRY);
    assert_eq!(spare_tries, 16);
    for figure in [
        format!(
            "a later request used about {} compute units",
            grouped_lamports(about)
        ),
        format!("A later request has room for {spare_tries} further tries"),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
    assert_eq!(draw.stored().vrf_requests, 2);
}

// The draw's answer: `fulfill_draw`.

/// The places of `fulfill_draw`'s accounts, as section 3 of the document
/// has them.
const FULFILL_RAFFLE: usize = 0;
const FULFILL_VRF_REQUEST: usize = 1;
const FULFILL_POSITION: usize = 2;
const FULFILL_EVENT_AUTHORITY: usize = 3;
const FULFILL_PROGRAM: usize = 4;

/// Three wallets enter the raffle, with 2, 3 and 4 pigs: the entries 0 and
/// 1, 2 to 4, and 5 to 8. The wallets, in that order.
pub(crate) fn three_wallets(draw: &mut Draw) -> [Keypair; 3] {
    [draw.enter(2), draw.enter(3), draw.enter(4)]
}

/// Spec §8: once ORAO has answered, `fulfill_draw` records the winner, and
/// the raffle is Drawn. The winning entry is the first 8 bytes of ORAO's
/// randomness as a little-endian `u64`, modulo the raffle's entries, and the
/// winner is the wallet of the position that holds it. The raffle keeps the
/// randomness, the entry, the winner and the time, which the claim window
/// counts from, and nothing else of it changes. The event says the same, and
/// where the randomness was read.
///
/// Spec E-D2: anyone sends it, and pays the transaction's fee and nothing
/// else. No account signs, and no other account changes: not the position,
/// not ORAO's request, not the vault.
#[test]
fn an_answer_records_the_winner_and_moves_the_raffle_to_drawn() {
    let mut draw = Draw::new();
    let wallets = three_wallets(&mut draw);
    draw.test.set_time(END);
    let seed = draw.requested();
    // ORAO answers a few blocks on, and the answer is recorded a minute and
    // a half after the request.
    let drawn_at = END + 90;
    draw.test.set_time(drawn_at);
    draw.test.make_blocks(7);
    // Entry 3: the second wallet's second.
    let randomness = draw.answer_drawing(3);
    assert_eq!(
        u64::from_le_bytes(randomness[..8].try_into().unwrap()) % 9,
        3
    );
    let requested = draw.stored();
    assert_eq!(
        (requested.state().unwrap(), requested.total_entries),
        (RaffleState::Drawing, 9)
    );
    let (request, _) = vrf::find_request_address(&seed);
    let winner = wallets[1].pubkey();
    let position = draw.test.entry_position(&draw.raffle, &winner).unwrap();
    assert_eq!(position.ranges(), [EntryRange { start: 2, count: 3 }]);
    let answered = draw.test.svm.get_account(&request).unwrap();

    // A wallet that has nothing to do with the raffle sends it.
    let stranger = draw.test.stranger();
    draw.test.payer = stranger.insecure_clone();
    let instruction = draw.fulfill(&wallets[1]);
    assert!(instruction.accounts.iter().all(|meta| !meta.is_signer));
    let watched = [
        stranger.pubkey(),
        pda::vault(&draw.raffle).0,
        request,
        draw.deployer.pubkey(),
        winner,
        pda::entry_position(&draw.raffle, &winner).0,
        draw.orao.treasury,
    ];
    let lamports = |draw: &Draw| watched.map(|address| draw.test.lamports(&address));
    let before = lamports(&draw);

    let sent = draw.test.send(&[instruction], &[]);

    // One event, right under the instruction that anyone sent.
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<WinnerDrawn>(),
        WinnerDrawn {
            raffle: draw.raffle,
            winner,
            winner_index: 3,
            total_entries: 9,
            drawn_at,
            vrf_request: request,
            vrf_randomness: randomness,
        }
    );
    // The raffle is Drawn, with its winner. Nothing else about it moved,
    // byte for byte.
    let drawn = Raffle {
        state: RaffleState::Drawn.into(),
        vrf_randomness: randomness,
        winner_index: 3,
        winner,
        drawn_at,
        ..requested
    };
    assert_eq!(draw.stored(), drawn);
    assert_eq!(
        draw.raffle_account(),
        (stored(&drawn), rent(&draw.test, Raffle::SPACE))
    );
    // The claim window counts from the draw, and not from the raffle's end.
    assert_eq!(drawn.claim_expires_at(), Some(drawn_at + CLAIM_WINDOW_SECS));
    // The position and ORAO's answer are as they were.
    assert_eq!(
        draw.test.entry_position(&draw.raffle, &winner),
        Some(position)
    );
    assert_eq!(draw.test.svm.get_account(&request), Some(answered));
    // The sender paid its one signature's fee, and nobody else anything.
    let after = lamports(&draw);
    assert_eq!(before[0] - after[0], sent.meta.fee);
    assert_eq!(sent.meta.fee, 5_000);
    assert_eq!(before[1..], after[1..]);
}

/// Spec E-D6, the issue's acceptance: the raffle's first entry and its last
/// can each win. The position that holds the entry that ORAO's answer draws
/// is the only one that passes: the others fail with `NotWinningPosition`,
/// and leave the raffle as it was.
#[test]
fn the_first_entry_and_the_last_can_win() {
    for (index, holder) in [(0, 0), (8, 2)] {
        let mut draw = Draw::new();
        let wallets = three_wallets(&mut draw);
        draw.test.set_time(END);
        draw.requested();
        draw.answer_drawing(index);
        let drawing = draw.raffle_account();

        for (place, wallet) in wallets.iter().enumerate() {
            if place != holder {
                let instruction = draw.fulfill(wallet);
                assert_eq!(
                    draw.refused(instruction),
                    u32::from(RaffleError::NotWinningPosition),
                    "{index}: {place}"
                );
            }
        }
        assert_eq!(draw.raffle_account(), drawing);

        let instruction = draw.fulfill(&wallets[holder]);
        let event: WinnerDrawn = draw.test.send(&[instruction], &[]).event();
        assert_eq!(
            (event.winner_index, event.winner),
            (index, wallets[holder].pubkey())
        );
        assert_eq!(draw.stored().winner, wallets[holder].pubkey());
    }
}

/// The issue's acceptance: a wallet that claimed several times holds a range
/// for each claim, with other wallets' entries between them, and wins with
/// an entry of any of them. The position that holds the entries around it
/// doesn't.
#[test]
fn an_entry_of_any_of_a_wallets_ranges_wins_for_it() {
    // The first wallet's second and third range, and the second wallet's
    // two.
    for (index, winner) in [(5, 0), (10, 0), (2, 1), (7, 1)] {
        let mut draw = Draw::new();
        // The first wallet claims 2 pigs, the second 3, the first 1, the
        // second 2 and the first 3: 11 entries.
        let first = draw.enter(2);
        let second = draw.enter(3);
        draw.claim_more(&first, 1);
        draw.claim_more(&second, 2);
        draw.claim_more(&first, 3);
        let ranges = |draw: &Draw, wallet: &Keypair| {
            let position = draw.test.entry_position(&draw.raffle, &wallet.pubkey());
            position.unwrap().ranges().to_vec()
        };
        let range = |start, count| EntryRange { start, count };
        assert_eq!(
            ranges(&draw, &first),
            [range(0, 2), range(5, 1), range(8, 3)]
        );
        assert_eq!(ranges(&draw, &second), [range(2, 3), range(6, 2)]);
        draw.test.set_time(END);
        draw.requested();
        draw.answer_drawing(index);
        let wallets = [&first, &second];

        let other = draw.fulfill(wallets[1 - winner]);
        assert_eq!(
            draw.refused(other),
            u32::from(RaffleError::NotWinningPosition),
            "{index}"
        );
        let instruction = draw.fulfill(wallets[winner]);
        let event: WinnerDrawn = draw.test.send(&[instruction], &[]).event();
        assert_eq!(
            (event.winner_index, event.winner),
            (index, wallets[winner].pubkey())
        );
    }
}

/// Spec E-D6: the position passed is the raffle's own. One of another
/// raffle fails in Anchor, as an account that isn't where its seeds put it,
/// also where its ranges hold the winning entry, and so does a copy of the
/// winner's position at another address. An account that is no position
/// fails as that. Each error names `entry_position`, and leaves the raffle
/// as it was.
#[test]
fn a_position_that_is_not_the_raffles_is_refused() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let wallet = draw.enter(3);
    // The same wallet, with the same entries in the other raffle.
    let pigs = draw.claim_in(other, &wallet, 3);
    draw.test.set_time(END);
    draw.requested();
    draw.answer_drawing(1);
    let request = draw.request_account();
    let drawing = draw.raffle_account();
    let (own, _) = pda::entry_position(&draw.raffle, &wallet.pubkey());
    let copy = Keypair::new().pubkey();
    let account = draw.test.svm.get_account(&own).unwrap();
    draw.test.svm.set_account(copy, account).unwrap();
    let stranger = draw.test.stranger().pubkey();

    for (in_its_place, error) in [
        (
            pda::entry_position(&other, &wallet.pubkey()).0,
            ErrorCode::ConstraintSeeds,
        ),
        (copy, ErrorCode::ConstraintSeeds),
        (draw.raffle, ErrorCode::AccountDiscriminatorMismatch),
        (
            pda::entry_receipt(&other, &pigs[0]).0,
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (stranger, ErrorCode::AccountOwnedByWrongProgram),
        // The address that the stranger's position would have.
        (
            pda::entry_position(&draw.raffle, &stranger).0,
            ErrorCode::AccountNotInitialized,
        ),
    ] {
        let instruction = draw.fulfill_with(request, in_its_place);
        assert_eq!(
            draw.refused_at(instruction, "entry_position"),
            u32::from(error),
            "{in_its_place}"
        );
    }
    assert_eq!(draw.raffle_account(), drawing);

    let instruction = draw.fulfill(&wallet);
    draw.test.send(&[instruction], &[]);
}

/// The issue's acceptance: a raffle has one winner. Once it is Drawn, a
/// second `fulfill_draw` fails with `InvalidTransition`, with the winner's
/// position and with any other, later too, and the raffle stays as the first
/// left it.
#[test]
fn a_raffle_has_one_winner() {
    let mut draw = Draw::new();
    let wallets = three_wallets(&mut draw);
    draw.test.set_time(END);
    draw.requested();
    // Entry 4: the second wallet's last.
    draw.answer_drawing(4);
    let instruction = draw.fulfill(&wallets[1]);
    draw.test.send(std::slice::from_ref(&instruction), &[]);
    let drawn = draw.raffle_account();
    draw.test.set_time(END + DAY);

    for again in [
        instruction,
        draw.fulfill(&wallets[0]),
        draw.fulfill(&wallets[2]),
    ] {
        assert_eq!(
            draw.refused(again),
            u32::from(RaffleError::InvalidTransition)
        );
    }
    assert_eq!(draw.raffle_account(), drawn);
    assert_eq!(draw.stored().winner, wallets[1].pubkey());
}

/// Until a quorum of ORAO's authorities has answered, the request is
/// pending, and `fulfill_draw` fails with `VrfRequestNotFulfilled`: before
/// any answer, and with every answer short of the quorum. The raffle stays
/// Drawing, and the same instruction goes through once the quorum has
/// answered.
#[test]
fn a_raffle_waits_for_oraos_answer() {
    let mut draw = Draw::new();
    let wallet = draw.enter(2);
    draw.test.set_time(END);
    let seed = draw.requested();
    let drawing = draw.raffle_account();
    let instruction = draw.fulfill(&wallet);

    assert_eq!(
        draw.refused(instruction.clone()),
        u32::from(RaffleError::VrfRequestNotFulfilled)
    );
    let quorum = draw.orao.quorum();
    for authority in 0..quorum - 1 {
        draw.orao.fulfill(&mut draw.test, &seed, authority);
        assert!(Orao::request(&draw.test, &seed)
            .unwrap()
            .pending()
            .is_some());
        assert_eq!(
            draw.refused(instruction.clone()),
            u32::from(RaffleError::VrfRequestNotFulfilled),
            "{authority}"
        );
    }
    assert_eq!(draw.raffle_account(), drawing);

    draw.orao.fulfill(&mut draw.test, &seed, quorum - 1);
    let event: WinnerDrawn = draw.test.send(&[instruction], &[]).event();
    assert_eq!(event.winner, wallet.pubkey());
    assert_eq!(event.vrf_randomness, draw.orao.randomness(&seed));
}

/// Only a raffle that is Drawing takes an answer. One that is Active has no
/// request yet, live or ended, and one that is Settled or Cancelled is past
/// its draw. Each is refused with `InvalidTransition` before its request
/// account is looked at, and stays as it was.
#[test]
fn only_a_drawing_raffle_takes_an_answer() {
    // Active: live, and ended without a request.
    let mut draw = Draw::new();
    let wallet = draw.enter(1);
    let position = pda::entry_position(&draw.raffle, &wallet.pubkey()).0;
    for now in [END - 1, END] {
        draw.test.set_time(now);
        let created = draw.raffle_account();
        let without_a_request = draw.fulfill_with(Keypair::new().pubkey(), position);
        assert_eq!(
            draw.refused(without_a_request),
            u32::from(RaffleError::InvalidTransition),
            "{now}"
        );
        assert_eq!(draw.raffle_account(), created);
    }

    // Past its draw, with ORAO's answer there.
    for state in [RaffleState::Settled, RaffleState::Cancelled] {
        let mut draw = Draw::new();
        let wallet = draw.enter(1);
        draw.test.set_time(END);
        draw.requested();
        draw.answer_drawing(0);
        draw.edit_raffle(|raffle| raffle.state = state.into());
        let before = draw.raffle_account();
        let instruction = draw.fulfill(&wallet);
        assert_eq!(
            draw.refused(instruction),
            u32::from(RaffleError::InvalidTransition),
            "{state:?}"
        );
        assert_eq!(draw.raffle_account(), before);
    }

    // A state byte that the program doesn't know is no state at all.
    let mut draw = Draw::new();
    let wallet = draw.enter(1);
    draw.test.set_time(END);
    draw.requested();
    draw.answer_drawing(0);
    draw.edit_raffle(|raffle| raffle.state = 9);
    let instruction = draw.fulfill(&wallet);
    assert_eq!(
        draw.refused(instruction),
        u32::from(RaffleError::InvalidRaffleState)
    );
}

/// The answer is read from ORAO's request account for the raffle's latest
/// seed, and from no other account: the program derives the address itself.
/// Another raffle's request, answered, fails in its place, and so do a
/// stranger's request of ORAO's, the address of the next bump and any other
/// account, each with Anchor's error for an account that isn't where its
/// seeds put it, which names `vrf_request`.
///
/// At its address the account has to be ORAO's: the bytes of an answer in an
/// account of another program's are no answer.
#[test]
fn the_answer_is_read_from_the_request_of_the_raffles_latest_seed() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let wallet = draw.enter(2);
    draw.claim_in(other, &wallet, 2);
    draw.test.set_time(END);
    // The other raffle's request, answered: a request of ORAO's, fulfilled,
    // for a seed of its own.
    let slot = draw.newest_slot();
    let other_seed = draw.seed_of(other, 1, slot);
    let other_request = request_draw(&draw.accounts_of(other, slot), slot);
    draw.test.send(&[other_request], &[]);
    draw.orao.fulfill_by_quorum(&mut draw.test, &other_seed);
    // A stranger's request for a seed of its choosing, answered.
    let stranger = draw.test.stranger();
    let chosen = [7; 32];
    let squat = draw.orao.request_instruction(stranger.pubkey(), chosen);
    draw.test.send(&[squat], &[&stranger]);
    draw.orao.fulfill_by_quorum(&mut draw.test, &chosen);
    // This raffle's own, answered.
    let seed = draw.requested();
    draw.answer_drawing(0);
    let (own, bump) = vrf::find_request_address(&seed);
    let next_bump = (0..bump).rev().find_map(|bump| {
        Pubkey::create_program_address(
            &[b"orao-vrf-randomness-request", &seed, &[bump]],
            &orao_solana_vrf::ID,
        )
        .ok()
    });
    let position = pda::entry_position(&draw.raffle, &wallet.pubkey()).0;
    let drawing = draw.raffle_account();

    for in_its_place in [
        vrf::find_request_address(&other_seed).0,
        vrf::find_request_address(&chosen).0,
        next_bump.expect("no bump below the canonical one gives an address"),
        vrf::NETWORK_STATE,
        pda::vault(&draw.raffle).0,
        draw.raffle,
        Keypair::new().pubkey(),
    ] {
        assert_ne!(in_its_place, own);
        let instruction = draw.fulfill_with(in_its_place, position);
        assert_eq!(
            draw.refused_at(instruction, "vrf_request"),
            u32::from(ErrorCode::ConstraintSeeds),
            "{in_its_place}"
        );
    }
    assert_eq!(draw.raffle_account(), drawing);

    // The answer's bytes at its address, in an account that isn't ORAO's.
    let answered = draw.test.svm.get_account(&own).unwrap();
    for owner in [system_program::ID, raffles::ID] {
        let forged = solana_account::Account {
            owner,
            ..answered.clone()
        };
        draw.test.svm.set_account(own, forged).unwrap();
        let instruction = draw.fulfill(&wallet);
        assert_eq!(
            draw.refused(instruction),
            u32::from(RaffleError::VrfRequestNotFulfilled),
            "{owner}"
        );
    }
    assert_eq!(draw.raffle_account(), drawing);

    draw.test.svm.set_account(own, answered).unwrap();
    let instruction = draw.fulfill(&wallet);
    let event: WinnerDrawn = draw.test.send(&[instruction], &[]).event();
    assert_eq!(event.vrf_request, own);
}

/// Spec E-D10: a pause doesn't hold a winner back (section 5 of the
/// document). ORAO's answer is out, and anyone records it while the program
/// is paused. The claim window counts from then, so the winner loses none of
/// it to the pause. The pause still blocks a request.
#[test]
fn a_pause_does_not_hold_the_winner_back() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let wallet = draw.enter(2);
    draw.claim_in(other, &wallet, 1);
    draw.test.set_time(END);
    draw.requested();
    draw.answer_drawing(1);
    draw.pause(true);
    draw.test.set_time(END + DAY);

    let instruction = draw.fulfill(&wallet);
    let event: WinnerDrawn = draw.test.send(&[instruction], &[]).event();

    assert_eq!((event.winner, event.drawn_at), (wallet.pubkey(), END + DAY));
    assert_eq!(
        draw.stored().claim_expires_at(),
        Some(END + DAY + CLAIM_WINDOW_SECS)
    );
    // The other raffle's request waits for the pause to lift.
    let slot = draw.newest_slot();
    let request = request_draw(&draw.accounts_of(other, slot), slot);
    assert_eq!(draw.refused(request), u32::from(RaffleError::Paused));
}

/// Another account in the raffle's place fails in Anchor, before the program
/// looks at the raffle, with the error for that account by its name: a copy
/// of the raffle at another address, an account of another type, a wallet
/// and nobody. Another raffle that is Drawing has a position of its own, so
/// this raffle's fails with it. The raffle has to be passed as writable, the
/// event authority is the program's, and the program has to be there.
#[test]
fn another_account_in_the_place_of_one_of_fulfill_draws_own_is_refused() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let wallet = draw.enter(2);
    draw.claim_in(other, &wallet, 2);
    draw.test.set_time(END);
    // Both raffles are Drawing, and ORAO has answered both.
    let slot = draw.newest_slot();
    let other_seed = draw.seed_of(other, 1, slot);
    let other_request = request_draw(&draw.accounts_of(other, slot), slot);
    draw.test.send(&[other_request], &[]);
    draw.orao.fulfill_by_quorum(&mut draw.test, &other_seed);
    draw.requested();
    draw.answer_drawing(0);
    let fulfill = draw.fulfill(&wallet);
    let drawing = draw.raffle_account();
    let forged_raffle = Keypair::new().pubkey();
    let account = draw.test.svm.get_account(&draw.raffle).unwrap();
    draw.test.svm.set_account(forged_raffle, account).unwrap();
    let stranger = draw.test.stranger().pubkey();
    let nobody = Keypair::new().pubkey();

    for (place, in_its_place, name, error) in [
        (
            FULFILL_RAFFLE,
            forged_raffle,
            "raffle",
            ErrorCode::ConstraintSeeds,
        ),
        (
            FULFILL_RAFFLE,
            pda::config().0,
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            FULFILL_RAFFLE,
            pda::entry_position(&draw.raffle, &wallet.pubkey()).0,
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            FULFILL_RAFFLE,
            stranger,
            "raffle",
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (
            FULFILL_RAFFLE,
            nobody,
            "raffle",
            ErrorCode::AccountNotInitialized,
        ),
        // The other raffle, with this one's position.
        (
            FULFILL_RAFFLE,
            other,
            "entry_position",
            ErrorCode::ConstraintSeeds,
        ),
        (
            FULFILL_EVENT_AUTHORITY,
            stranger,
            "event_authority",
            ErrorCode::ConstraintAddress,
        ),
    ] {
        let mut wrong = fulfill.clone();
        assert_ne!(wrong.accounts[place].pubkey, in_its_place);
        wrong.accounts[place].pubkey = in_its_place;
        assert_eq!(
            draw.refused_at(wrong, name),
            u32::from(error),
            "{name}: {in_its_place}"
        );
    }

    // The raffle is written, so it has to be passed as writable. The
    // request account and the position are only read.
    let written: Vec<bool> = fulfill
        .accounts
        .iter()
        .map(|meta| meta.is_writable)
        .collect();
    assert_eq!(written, [true, false, false, false, false]);
    let mut read_only = fulfill.clone();
    read_only.accounts[FULFILL_RAFFLE].is_writable = false;
    assert_eq!(
        draw.refused_at(read_only, "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );

    // Without the program among its accounts the instruction can't emit,
    // and fails in the runtime.
    let mut wrong = fulfill.clone();
    assert_eq!(wrong.accounts[FULFILL_PROGRAM].pubkey, raffles::ID);
    wrong.accounts[FULFILL_PROGRAM].pubkey = mpl_core::ID;
    assert_eq!(
        draw.fail(wrong).err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );

    assert_eq!(draw.raffle_account(), drawing);
    draw.test.send(&[fulfill], &[]);
}

/// A `fulfill_draw` with several things wrong fails at the first of them, in
/// the order of section 3 of the document: Anchor's checks of the accounts,
/// then the raffle's state, the request account's address, ORAO's answer,
/// and the position.
#[test]
fn fulfill_draws_checks_come_in_the_documented_order() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let [first, second, _] = three_wallets(&mut draw);
    draw.claim_in(other, &first, 1);
    draw.test.set_time(END);
    let seed = draw.requested();
    let elsewhere = Keypair::new().pubkey();
    let position =
        |raffle: Pubkey, wallet: &Keypair| pda::entry_position(&raffle, &wallet.pubkey()).0;
    // Not Drawing, read-only, another request account, no answer yet, and
    // the position of another raffle.
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Active.into());
    let mut wrong = draw.fulfill_with(elsewhere, position(other, &first));
    wrong.accounts[FULFILL_RAFFLE].is_writable = false;

    // Anchor's checks come first: the raffle's, then the position's.
    assert_eq!(
        draw.refused_at(wrong.clone(), "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );
    wrong.accounts[FULFILL_RAFFLE].is_writable = true;
    assert_eq!(
        draw.refused_at(wrong.clone(), "entry_position"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    wrong.accounts[FULFILL_POSITION].pubkey = position(draw.raffle, &first);
    // Then the program's: the state, the request account, the answer and
    // the position.
    assert_eq!(
        draw.refused(wrong.clone()),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Drawing.into());
    assert_eq!(
        draw.refused_at(wrong.clone(), "vrf_request"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    wrong.accounts[FULFILL_VRF_REQUEST].pubkey = vrf::find_request_address(&seed).0;
    assert_eq!(
        draw.refused(wrong.clone()),
        u32::from(RaffleError::VrfRequestNotFulfilled)
    );
    // Entry 3 is the second wallet's.
    draw.answer_drawing(3);
    assert_eq!(
        draw.refused(wrong),
        u32::from(RaffleError::NotWinningPosition)
    );

    let right = draw.fulfill(&second);
    draw.test.send(&[right], &[]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawn);
}

/// What the compute budget has to cover of a `fulfill_draw` with the request
/// account found at the first try: well above what the tests see.
const FULFILL_FOUND_AT_ONCE_BAR: u64 = 30_000;
/// What a compute-unit limit has to cover of a `fulfill_draw`, where nothing
/// simulated it.
const FULFILL_FALLBACK_COMPUTE_LIMIT: u64 = 60_000;

/// `fulfill_draw` fits a transaction with room to spare, also behind the two
/// instructions that set a priority fee, and needs no more compute than an
/// instruction has by default.
///
/// Its compute is what it costs with the request account's address found at
/// the first try, and 1,500 units for each further try: the program
/// searches for that address's bump. How many tries that takes differs from
/// one seed to the next, so the test takes them out by the bump before it
/// compares anything.
#[test]
fn fulfill_draw_fits_a_transaction_and_the_default_compute_budget() {
    let mut draw = Draw::new();
    let wallet = draw.enter(1);
    draw.test.set_time(END);
    let seed = draw.requested();
    draw.answer_drawing(0);
    let fulfill = draw.fulfill(&wallet);
    let (_, bump) = vrf::find_request_address(&seed);
    let [limit, price] = priority_fee(200_000, 1_000);

    // As anyone sends it: the sender pays the fee. On its own, and with a
    // priority fee.
    let payer = draw.test.payer.pubkey();
    let size = |instructions: &[Instruction]| {
        let message = Message::new_with_blockhash(
            instructions,
            Some(&payer),
            &draw.test.svm.latest_blockhash(),
        );
        wire_size(&message)
    };
    let data = fulfill.data.len();
    let bytes = size(std::slice::from_ref(&fulfill));
    let with_a_priority_fee = size(&[limit.clone(), price.clone(), fulfill.clone()]);
    let sent = draw.test.send(&[limit, price, fulfill], &[]);

    // The figures docs/instructions.md gives.
    assert_eq!((data, bytes, with_a_priority_fee), (8, 310, 362));
    for figure in [
        format!("`fulfill_draw`'s data is {data} bytes"),
        format!("{bytes} bytes of the {}", grouped(MAX_TRANSACTION_BYTES)),
        format!("{with_a_priority_fee} with a priority fee"),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }

    // One search: the request account's.
    let further_tries = u64::from(u8::MAX - bump);
    let units = sent.meta.compute_units_consumed;
    let found_at_once = units - UNITS_PER_TRY * further_tries;
    println!(
        "fulfill_draw used {units} units, {found_at_once} without {further_tries} further tries"
    );
    assert!(
        found_at_once < FULFILL_FOUND_AT_ONCE_BAR,
        "{found_at_once} of {units}"
    );
    let about = (found_at_once + 50) / 100 * 100;
    let spare_tries = (FULFILL_FALLBACK_COMPUTE_LIMIT - FULFILL_FOUND_AT_ONCE_BAR) / UNITS_PER_TRY;
    assert_eq!(spare_tries, 20);
    for figure in [
        format!("it used about {} compute units", grouped_lamports(about)),
        format!(
            "Without a simulation, {}",
            grouped_lamports(FULFILL_FALLBACK_COMPUTE_LIMIT)
        ),
        format!("room for {spare_tries} further tries"),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawn);
}
