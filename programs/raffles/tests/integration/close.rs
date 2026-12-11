//! `close_entry_accounts` (docs/instructions.md): the rent of a raffle's
//! entry accounts back to the wallets that paid it (spec §9). When a raffle
//! lets them close: once it is Settled or Cancelled, and from its backstop on
//! while it is still Drawn (spec R2, E-S8). That the rent goes to its wallet
//! and to no other (spec E-S6), that a pause holds none of it back (spec
//! D13), what a close writes, each way it fails, and its event.
//!
//! The raffles are `draw.rs`'s, in a VM that runs ORAO's own program, whose
//! answers the tests give with keys of their own (`orao.rs`). Their creator
//! is the config's authority, the deployer, and their entrants enter pigs of
//! the raffle's Core collection.

use {
    crate::{
        create::{allowlist, priority_fee, rent, stored, DAY, NONCE, NOW},
        draw::{Draw, END},
        harness::{
            cancel_raffle, cancel_raffle_accounts, claim_entries, claim_prize,
            claim_prize_accounts, close_entry_accounts, create_raffle, create_raffle_accounts,
            custom_error, entry_accounts, failed_account, failed_program, grouped, reclaim_prize,
            reclaim_prize_accounts, terms, wire_size, Nft, Test, CLOSE_ACCOUNTS,
            MAX_TRANSACTION_BYTES, PIGGY_GANG,
        },
        metaplex::{core_collection_asset, freeze, give, plain_token},
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::{
            instruction::{error::InstructionError, Instruction},
            system_instruction, system_program,
        },
    },
    anchor_spl::token::spl_token,
    litesvm::types::FailedTransactionMetadata,
    raffles::{
        constants::{BREAK_GLASS_DELAY_SECS, CLAIM_WINDOW_SECS, CLOSE_GRACE_SECS},
        error::RaffleError,
        events::EntryAccountsClosed,
        state::{CancelReason, EntryPosition, EntryReceipt, PrizeKind, Raffle, RaffleState},
    },
    raffles_client::pda,
    solana_account::Account,
    solana_keypair::Keypair,
    solana_message::Message,
    solana_signer::Signer,
    solana_transaction::TransactionError,
};

const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");

/// The section of docs/instructions.md for `close_entry_accounts`: from its
/// heading to the next one.
fn section() -> &'static str {
    INSTRUCTIONS
        .split("\n### close_entry_accounts\n")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("docs/instructions.md has no section for close_entry_accounts")
}

/// When the raffles here are drawn: ORAO answers, and the winner is
/// recorded, a minute and a half after the raffle's end.
pub(crate) const DRAWN_AT: i64 = END + 90;
/// Their claim expiry, which ends the winner's claim window.
pub(crate) const EXPIRY: i64 = DRAWN_AT + CLAIM_WINDOW_SECS;
/// Their backstop: from here on a raffle of theirs that is still Drawn lets
/// its entry accounts close.
pub(crate) const BACKSTOP: i64 = EXPIRY + CLOSE_GRACE_SECS;
/// When the break-glass cancel of a raffle whose draw was requested at `END`
/// is first allowed.
pub(crate) const STUCK_AT: i64 = END + BREAK_GLASS_DELAY_SECS;

/// A wallet that entered a raffle, and the pigs it entered there.
pub(crate) struct Entrant {
    pub(crate) wallet: Keypair,
    pub(crate) pigs: Vec<Pubkey>,
}

impl Entrant {
    pub(crate) fn key(&self) -> Pubkey {
        self.wallet.pubkey()
    }

    /// Its entry accounts in `raffle`, each with itself as their wallet: its
    /// position, then the receipt of each of its pigs.
    pub(crate) fn accounts(&self, raffle: &Pubkey) -> Vec<(Pubkey, Pubkey)> {
        entry_accounts(raffle, &self.key(), &self.pigs)
    }
}

/// A wallet enters `pigs` pigs of its own in the raffle: a position and a
/// receipt each.
pub(crate) fn enter(draw: &mut Draw, pigs: usize) -> Entrant {
    let wallet = draw.test.stranger();
    let raffle = draw.raffle;
    let pigs = draw.claim_in(raffle, &wallet, pigs);
    Entrant { wallet, pigs }
}

/// Three wallets enter the raffle, with 2, 3 and 4 pigs: 3 positions and 9
/// receipts.
pub(crate) fn three_entrants(draw: &mut Draw) -> [Entrant; 3] {
    [enter(draw, 2), enter(draw, 3), enter(draw, 4)]
}

/// The entry accounts of `entrants` in the raffle, entrant by entrant.
pub(crate) fn every_account(draw: &Draw, entrants: &[Entrant]) -> Vec<(Pubkey, Pubkey)> {
    entrants
        .iter()
        .flat_map(|entrant| entrant.accounts(&draw.raffle))
        .collect()
}

/// The raffle's draw: requested at its end, and answered with entry 3, which
/// `winner` holds. Anyone records the winner at `DRAWN_AT`.
pub(crate) fn draw_it(draw: &mut Draw, winner: &Keypair) {
    draw.test.set_time(END);
    draw.requested();
    draw.test.set_time(DRAWN_AT);
    draw.answer_drawing(3);
    let fulfill = draw.fulfill(winner);
    draw.test.send(&[fulfill], &[]);
    assert_eq!(draw.stored().winner, winner.pubkey());
}

/// The winner's claim of the raffle's token prize, which settles it.
pub(crate) fn claim(draw: &Draw, winner: &Keypair) -> Instruction {
    let raffle = draw.stored();
    claim_prize(&claim_prize_accounts(
        winner.pubkey(),
        draw.raffle,
        raffle.prize_mint,
    ))
}

/// `caller`'s reclaim of the raffle's token prize, for its creator.
pub(crate) fn reclaim(draw: &Draw, caller: &Keypair) -> Instruction {
    let raffle = draw.stored();
    reclaim_prize(&reclaim_prize_accounts(
        caller.pubkey(),
        draw.raffle,
        raffle.creator,
        raffle.prize_mint,
    ))
}

/// The authority's cancel of the raffle before its draw is requested.
pub(crate) fn cancel(draw: &Draw) -> Instruction {
    cancel_raffle(
        &cancel_raffle_accounts(draw.deployer.pubkey(), draw.raffle, None),
        CancelReason::Other,
    )
}

/// Three entrants, the draw, and the winner's claim at `DRAWN_AT`: a raffle
/// that is Settled, with 12 entry accounts open. The entrants, the winner
/// second.
pub(crate) fn settled(draw: &mut Draw) -> [Entrant; 3] {
    let entrants = three_entrants(draw);
    draw_it(draw, &entrants[1].wallet);
    let instruction = claim(draw, &entrants[1].wallet);
    draw.test.send(&[instruction], &[&entrants[1].wallet]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Settled);
    entrants
}

/// A raffle of the deployer's with `nonce`, created at the cluster's time and
/// a week long, whose prize is one token of `mint`, which the deployer holds:
/// `draw`'s raffle from here on.
pub(crate) fn raffle_of(draw: &mut Draw, nonce: u64, mint: Pubkey) {
    let deployer = draw.deployer.insecure_clone();
    allowlist(&mut draw.test, &deployer, PrizeKind::Mint, mint);
    let accounts = create_raffle_accounts(deployer.pubkey(), nonce, mint, PrizeKind::Mint, mint);
    let terms = terms(draw.test.now());
    draw.test
        .send(&[create_raffle(&accounts, nonce, 1, &terms)], &[&deployer]);
    draw.raffle = accounts.raffle;
}

/// The close of `closes` in the raffle.
pub(crate) fn close(draw: &Draw, closes: &[(Pubkey, Pubkey)]) -> Instruction {
    close_entry_accounts(draw.raffle, closes)
}

/// The accounts that `instruction` names, as they are in the VM: what a
/// failed instruction has to leave as it found it. The transaction's payer
/// is left out: a failed transaction still costs it the fee.
pub(crate) fn accounts_of(test: &Test, instruction: &Instruction) -> Vec<Option<Account>> {
    instruction
        .accounts
        .iter()
        .filter(|meta| meta.pubkey != test.payer.pubkey())
        .map(|meta| test.svm.get_account(&meta.pubkey))
        .collect()
}

/// The failure of `instruction`, which mustn't go through, with nothing
/// signing but the payer. Nothing that it names changes.
pub(crate) fn fail(test: &mut Test, instruction: Instruction) -> FailedTransactionMetadata {
    let before = accounts_of(test, &instruction);
    let failed = match test.try_send(std::slice::from_ref(&instruction), &[]) {
        Ok(sent) => panic!("it went through:\n{}", sent.meta.pretty_logs()),
        Err(failed) => *failed,
    };
    assert_eq!(accounts_of(test, &instruction), before);
    failed
}

/// The error with which the program refuses `instruction`, which names no
/// account: one of the program's own, or Anchor's for an account short.
pub(crate) fn refused(test: &mut Test, instruction: Instruction) -> u32 {
    let failed = fail(test, instruction);
    let logs = failed.meta.pretty_logs();
    assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
    assert_eq!(failed_account(&failed), None, "{logs}");
    custom_error(&failed)
}

/// The error of Anchor's with which the program refuses `instruction` for
/// the account in `account`'s place. The number alone could be about another
/// account.
pub(crate) fn refused_at(test: &mut Test, instruction: Instruction, account: &str) -> u32 {
    let failed = fail(test, instruction);
    let logs = failed.meta.pretty_logs();
    assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
    assert_eq!(failed_account(&failed).as_deref(), Some(account), "{logs}");
    custom_error(&failed)
}

/// The error of a close before the raffle lets its entry accounts close.
fn too_early() -> u32 {
    u32::from(RaffleError::CloseTooEarly)
}

// What a close does.

/// Spec §9, E-S6, E-S7: once a raffle is Settled, anyone closes its entry
/// accounts, every position and every receipt, in one transaction. Each
/// account's lamports go to the wallet it names, every one of them, and the
/// account is gone. The raffle counts none open any more, and nothing else
/// of it changes. The event names the raffle, the wallets of the positions
/// and the NFTs of the receipts, in the close's order. Whoever sends it
/// signs nothing but its transaction, and pays the fee and nothing else.
#[test]
fn anyone_closes_a_settled_raffles_entry_accounts_and_each_wallet_has_its_rent_back() {
    let mut draw = Draw::new();
    let entrants = settled(&mut draw);
    let closes = every_account(&draw, &entrants);
    assert_eq!(closes.len(), 12);
    let before = draw.stored();
    assert_eq!(before.open_entry_accounts, 12);
    // What each account holds: its rent, a position's or a receipt's.
    let held: Vec<u64> = closes
        .iter()
        .map(|(entry, _)| draw.test.lamports(entry))
        .collect();
    let (position_rent, receipt_rent) = (
        rent(&draw.test, EntryPosition::SPACE),
        rent(&draw.test, EntryReceipt::SPACE),
    );
    assert_eq!(held[..3], [position_rent, receipt_rent, receipt_rent]);
    let balances: Vec<u64> = entrants
        .iter()
        .map(|entrant| draw.test.lamports(&entrant.key()))
        .collect();
    let (_, raffle_lamports) = draw.raffle_account();
    let vault = draw.vault();
    // A stranger sends the close, a day after the claim, and pays its fee.
    draw.test.set_time(DRAWN_AT + DAY);
    let stranger = draw.test.stranger();
    let balance = draw.test.lamports(&stranger.pubkey());
    draw.test.payer = stranger.insecure_clone();

    let sent = draw.test.send(&[close(&draw, &closes)], &[]);

    // One event, right under the instruction that the stranger sent.
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<EntryAccountsClosed>(),
        EntryAccountsClosed {
            raffle: draw.raffle,
            open_entry_accounts: 0,
            wallets: entrants.iter().map(Entrant::key).collect(),
            nfts: entrants
                .iter()
                .flat_map(|entrant| entrant.pigs.clone())
                .collect(),
        }
    );
    // Every account is gone, and each wallet has what its accounts held.
    for (entry, _) in &closes {
        assert!(draw.test.svm.get_account(entry).is_none(), "{entry}");
    }
    for (entrant, balance) in entrants.iter().zip(balances) {
        let own: u64 = closes
            .iter()
            .zip(&held)
            .filter(|((_, wallet), _)| *wallet == entrant.key())
            .map(|(_, lamports)| lamports)
            .sum();
        assert_eq!(draw.test.lamports(&entrant.key()), balance + own);
        let pigs = u64::try_from(entrant.pigs.len()).unwrap();
        assert_eq!(own, position_rent + pigs * receipt_rent);
    }
    // The raffle counts none open, and is otherwise as it was, byte for
    // byte. The vault holds what it held.
    let closed = Raffle {
        open_entry_accounts: 0,
        ..before
    };
    assert_eq!(draw.stored(), closed);
    assert_eq!(draw.raffle_account(), (stored(&closed), raffle_lamports));
    assert_eq!(draw.vault(), vault);
    // The stranger paid its one signature's fee, and nothing else.
    assert_eq!(sent.meta.fee, 5_000);
    assert_eq!(
        draw.test.lamports(&stranger.pubkey()),
        balance - sent.meta.fee
    );
}

/// Spec §2, Invariant 1: an entry costs a wallet nothing once its accounts
/// close. At today's rent a wallet fronts 2,504,440 lamports for its first
/// pig in a raffle and 1,183,640 for each further one, as the account model
/// has it, and has every lamport back: its balance is what it was before it
/// claimed. The transactions' fees are the payer's here, another key.
#[test]
fn at_todays_rent_an_entrant_has_back_every_lamport_it_fronted() {
    let mut test = Test::new();
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let mut draw = Draw::on(test);
    let (one, ten) = (draw.test.stranger(), draw.test.stranger());
    let before = [&one, &ten].map(|wallet| draw.test.lamports(&wallet.pubkey()));
    let raffle = draw.raffle;
    let one_pig = draw.claim_in(raffle, &one, 1);
    let ten_pigs = draw.claim_in(raffle, &ten, 10);
    let fronted = [&one, &ten].map(|wallet| draw.test.lamports(&wallet.pubkey()));
    assert_eq!(
        [before[0] - fronted[0], before[1] - fronted[1]],
        [2_504_440, 13_157_200]
    );
    for figure in ["2,504,440", "13,157,200"] {
        assert!(section().contains(figure), "{figure}");
    }
    // The authority cancels the raffle, and anyone closes the 13 accounts.
    let deployer = draw.deployer.insecure_clone();
    draw.test.send(&[cancel(&draw)], &[&deployer]);
    let closes = [
        entry_accounts(&raffle, &one.pubkey(), &one_pig),
        entry_accounts(&raffle, &ten.pubkey(), &ten_pigs),
    ]
    .concat();
    draw.test.send(&[close(&draw, &closes)], &[]);

    let after = [&one, &ten].map(|wallet| draw.test.lamports(&wallet.pubkey()));
    assert_eq!(after, before);
}

/// Spec §9, R2: every way a raffle with entries ends lets its entry accounts
/// close at once, in the second it ends: the winner's claim, the reclaim at
/// claim expiry, the cancel before the draw (E-A1), and the break-glass
/// cancel (E-D5). A close of all of them takes the raffle's count to zero,
/// and leaves its state as it was.
#[test]
fn every_way_a_raffle_with_entries_ends_lets_its_entry_accounts_close_at_once() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let stranger = draw.test.stranger();

    for way in 0..4 {
        draw.test.set_time(NOW);
        draw.raffle = draw.another_raffle(NONCE + 1 + way);
        let entrants = three_entrants(&mut draw);
        let state = match way {
            // The winner's claim.
            0 => {
                draw_it(&mut draw, &entrants[1].wallet);
                let instruction = claim(&draw, &entrants[1].wallet);
                draw.test.send(&[instruction], &[&entrants[1].wallet]);
                RaffleState::Settled
            }
            // Unclaimed, and returned to its creator at claim expiry.
            1 => {
                draw_it(&mut draw, &entrants[1].wallet);
                draw.test.set_time(EXPIRY);
                let instruction = reclaim(&draw, &stranger);
                draw.test.send(&[instruction], &[&stranger]);
                RaffleState::Settled
            }
            // Cancelled at its end, before its draw.
            2 => {
                draw.test.set_time(END);
                draw.test.send(&[cancel(&draw)], &[&deployer]);
                RaffleState::Cancelled
            }
            // Cancelled as stuck, seven days after its request.
            _ => {
                draw.test.set_time(END);
                draw.requested();
                draw.test.set_time(STUCK_AT);
                let stuck = cancel_raffle(
                    &cancel_raffle_accounts(
                        deployer.pubkey(),
                        draw.raffle,
                        Some(draw.request_account()),
                    ),
                    CancelReason::DrawStuck,
                );
                draw.test.send(&[stuck], &[&deployer]);
                RaffleState::Cancelled
            }
        };
        let ended = draw.stored();
        assert_eq!(ended.state().unwrap(), state, "{way}");

        let closes = every_account(&draw, &entrants);
        let sent = draw.test.send(&[close(&draw, &closes)], &[]);

        assert_eq!(
            sent.event::<EntryAccountsClosed>().open_entry_accounts,
            0,
            "{way}"
        );
        assert_eq!(
            draw.stored(),
            Raffle {
                open_entry_accounts: 0,
                ..ended
            },
            "{way}"
        );
    }
}

// When a raffle lets its entry accounts close.

/// Spec E-S6, the issue's acceptance: a close before a raffle allows it is
/// refused, whoever sends it, and leaves every account as it was. That is a
/// raffle that is live, one that has ended and waits for its draw, one
/// whose draw is in flight, also past the break-glass delay without a
/// cancel, and one that is Drawn: from its draw to the last second before its
/// backstop, through the claim window and the grace after it, where its
/// prize is the creator's to take back. At the backstop the same close goes
/// through.
#[test]
fn an_early_close_is_refused() {
    let mut draw = Draw::new();
    let entrants = three_entrants(&mut draw);
    let closes = every_account(&draw, &entrants);
    let early = |draw: &mut Draw, now: i64| {
        draw.test.set_time(now);
        let instruction = close(draw, &closes);
        assert_eq!(refused(&mut draw.test, instruction), too_early(), "{now}");
    };

    // Live, then ended, and waiting for its draw.
    for now in [NOW, END - 1, END, END + DAY] {
        early(&mut draw, now);
    }
    // In flight, also past the break-glass delay: nobody cancelled it.
    draw.test.set_time(END + DAY);
    draw.requested();
    let stuck = END + DAY + BREAK_GLASS_DELAY_SECS;
    for now in [END + DAY, stuck, stuck + DAY] {
        early(&mut draw, now);
    }
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawing);
    // ORAO answers at last, and the raffle is Drawn.
    let drawn_at = stuck + DAY;
    draw.test.set_time(drawn_at);
    draw.answer_drawing(3);
    let fulfill = draw.fulfill(&entrants[1].wallet);
    draw.test.send(&[fulfill], &[]);
    let expiry = drawn_at + CLAIM_WINDOW_SECS;
    let backstop = expiry + CLOSE_GRACE_SECS;
    for now in [drawn_at, expiry - 1, expiry, expiry + DAY, backstop - 1] {
        early(&mut draw, now);
    }

    draw.test.set_time(backstop);
    draw.test.send(&[close(&draw, &closes)], &[]);
    assert_eq!(draw.stored().open_entry_accounts, 0);
}

/// Spec R2, E-S8, E-S10, the issue's acceptance: a raffle whose prize can't
/// move stays Drawn, and its entry accounts close at its backstop all the
/// same, to the second: 60 days after its draw. The issuer froze the escrow,
/// so the winner's claim and the creator's reclaim both fail. The close
/// leaves the raffle Drawn, with its prize in escrow, and counts its entry
/// accounts closed. Once the issuer thaws the escrow, a reclaim settles the
/// raffle without them (prize escrow §7), and the raffle has its prize out
/// and no entry account open: all that `close_raffle` waits for.
#[test]
fn a_raffle_whose_prize_cannot_move_closes_its_entry_accounts_at_the_backstop() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.pubkey();
    // The payer is the token's issuer, which can freeze its accounts.
    let mint = plain_token(&mut draw.test, 0, 10);
    give(&mut draw.test, mint, deployer, 1);
    raffle_of(&mut draw, NONCE + 1, mint);
    let entrants = three_entrants(&mut draw);
    draw_it(&mut draw, &entrants[1].wallet);
    let escrow = pda::token_escrow(&draw.raffle, &mint).0;
    freeze(&mut draw.test, mint, escrow);
    let stuck = |draw: &mut Draw, instruction: Instruction| {
        let failed = fail(&mut draw.test, instruction);
        assert_eq!(failed_program(&failed), spl_token::ID);
        assert_eq!(custom_error(&failed), 17);
    };
    // The winner signs its claim, and pays for it: the prize doesn't move.
    let winner = entrants[1].wallet.insecure_clone();
    let payer = std::mem::replace(&mut draw.test.payer, winner.insecure_clone());
    let instruction = claim(&draw, &winner);
    stuck(&mut draw, instruction);
    draw.test.payer = payer;
    // Nor does the reclaim, once the window has closed.
    draw.test.set_time(EXPIRY);
    let stranger = draw.test.stranger();
    let payer = std::mem::replace(&mut draw.test.payer, stranger.insecure_clone());
    let instruction = reclaim(&draw, &stranger);
    stuck(&mut draw, instruction);
    draw.test.payer = payer;

    let closes = every_account(&draw, &entrants);
    draw.test.set_time(BACKSTOP - 1);
    let instruction = close(&draw, &closes);
    assert_eq!(refused(&mut draw.test, instruction), too_early());
    draw.test.set_time(BACKSTOP);
    let drawn = draw.stored();
    let sent = draw.test.send(&[close(&draw, &closes)], &[]);

    assert_eq!(sent.event::<EntryAccountsClosed>().open_entry_accounts, 0);
    assert_eq!(
        draw.stored(),
        Raffle {
            open_entry_accounts: 0,
            ..drawn
        }
    );
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawn);
    assert_eq!(draw.test.tokens(&escrow), 1);

    // The issuer thaws the escrow, and anyone's reclaim settles the raffle.
    let thaw = spl_token::instruction::thaw_account(
        &spl_token::ID,
        &escrow,
        &mint,
        &draw.test.payer.pubkey(),
        &[],
    )
    .unwrap();
    draw.test.send(&[thaw], &[]);
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    let settled = draw.stored();
    assert_eq!(
        (
            settled.state().unwrap(),
            settled.prize_out,
            settled.open_entry_accounts
        ),
        (RaffleState::Settled, true, 0)
    );
    assert_eq!(draw.test.tokens(&escrow), 0);
}

/// Prize escrow §6 and §7: the backstop counts from the draw, and not from
/// the raffle's end. Nobody requests this raffle's draw until five days after
/// its end, so it is Drawn five days late. A close fails where the backstop
/// of a raffle drawn at its end would be, and a second before its own, and
/// goes through at its own.
#[test]
fn the_backstop_counts_from_the_draw_and_not_from_the_end() {
    let mut draw = Draw::new();
    let entrants = three_entrants(&mut draw);
    let late = END + 5 * DAY;
    draw.test.set_time(late);
    draw.requested();
    let drawn_at = late + 90;
    draw.test.set_time(drawn_at);
    draw.answer_drawing(3);
    let fulfill = draw.fulfill(&entrants[1].wallet);
    draw.test.send(&[fulfill], &[]);
    let backstop = drawn_at + CLAIM_WINDOW_SECS + CLOSE_GRACE_SECS;
    assert_eq!(draw.stored().backstop_at(), Some(backstop));
    assert_eq!(backstop, BACKSTOP + 5 * DAY);

    let closes = every_account(&draw, &entrants);
    for now in [BACKSTOP, backstop - 1] {
        draw.test.set_time(now);
        let instruction = close(&draw, &closes);
        assert_eq!(refused(&mut draw.test, instruction), too_early(), "{now}");
    }
    draw.test.set_time(backstop);
    draw.test.send(&[close(&draw, &closes)], &[]);
    let closed = draw.stored();
    assert_eq!(
        (closed.state().unwrap(), closed.open_entry_accounts),
        (RaffleState::Drawn, 0)
    );
}

/// Spec §10, D13, the issue's acceptance: a pause holds no rent back. While
/// the program is paused, a Settled raffle's entry accounts close, and so do
/// those of a raffle that is Drawn past its backstop.
#[test]
fn a_pause_holds_no_rent_back() {
    let mut draw = Draw::new();
    let first = settled(&mut draw);
    let settled_raffle = draw.raffle;
    draw.test.set_time(NOW);
    draw.raffle = draw.another_raffle(NONCE + 1);
    let second = three_entrants(&mut draw);
    draw_it(&mut draw, &second[1].wallet);
    let drawn_raffle = draw.raffle;

    draw.test.set_time(BACKSTOP);
    draw.pause(true);
    assert!(draw.test.config().paused);
    for (raffle, entrants) in [(settled_raffle, &first), (drawn_raffle, &second)] {
        draw.raffle = raffle;
        let closes = every_account(&draw, entrants);
        let sent = draw.test.send(&[close(&draw, &closes)], &[]);
        assert_eq!(sent.event::<EntryAccountsClosed>().open_entry_accounts, 0);
    }
}

/// Spec E-S7: a raffle's entry accounts close in as many closes as it takes,
/// in any order, and whoever sends each: a wallet its own, the crank the
/// rest. Each close counts down from what the one before it left, and its
/// event says what is still open: the last one zero. A cancelled raffle's
/// closes and its prize's return wait for each other in no order.
#[test]
fn entry_accounts_close_in_as_many_closes_as_it_takes() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let entrants = three_entrants(&mut draw);
    draw.test.set_time(END);
    draw.test.send(&[cancel(&draw)], &[&deployer]);
    let raffle = draw.raffle;
    let closed = |sent: crate::harness::Sent| -> EntryAccountsClosed { sent.event() };

    // The first entrant closes its own, its receipts first, and pays its
    // own fee.
    let own = entrants[0].accounts(&raffle);
    let payer = std::mem::replace(&mut draw.test.payer, entrants[0].wallet.insecure_clone());
    let receipts = closed(draw.test.send(&[close(&draw, &own[1..])], &[]));
    assert_eq!(
        receipts,
        EntryAccountsClosed {
            raffle,
            open_entry_accounts: 10,
            wallets: vec![],
            nfts: entrants[0].pigs.clone(),
        }
    );
    let position = closed(draw.test.send(&[close(&draw, &own[..1])], &[]));
    assert_eq!(
        position,
        EntryAccountsClosed {
            raffle,
            open_entry_accounts: 9,
            wallets: vec![entrants[0].key()],
            nfts: vec![],
        }
    );
    draw.test.payer = payer;
    // The prize goes back to its creator in between: the raffle stays
    // Cancelled.
    let stranger = draw.test.stranger();
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    // The crank closes the rest in one go, the third entrant's first.
    let rest = [entrants[2].accounts(&raffle), entrants[1].accounts(&raffle)].concat();
    let last = closed(draw.test.send(&[close(&draw, &rest)], &[]));
    assert_eq!(
        (last.open_entry_accounts, last.wallets),
        (0, vec![entrants[2].key(), entrants[1].key()])
    );
    let stored = draw.stored();
    assert_eq!(
        (
            stored.state().unwrap(),
            stored.prize_out,
            stored.open_entry_accounts
        ),
        (RaffleState::Cancelled, true, 0)
    );
}

// Where the rent goes.

/// Spec E-S6, the issue's acceptance: the rent goes to the wallet that paid
/// it, and to no other. A close that names another account in a wallet's
/// place is refused, and moves nothing, for a position and for a receipt:
/// the stranger that sends it, the raffle's creator, another entrant, the
/// raffle, its vault, and an address with nothing at it. A batch with one
/// wallet wrong among right ones is refused whole. With every wallet its own
/// the same batch closes.
#[test]
fn the_rent_goes_to_the_wallet_that_paid_it_and_to_no_other() {
    let mut draw = Draw::new();
    let entrants = settled(&mut draw);
    let raffle = draw.raffle;
    let stranger = draw.test.stranger();
    draw.test.payer = stranger.insecure_clone();
    let own = entrants[0].accounts(&raffle);
    let others = [
        stranger.pubkey(),
        draw.deployer.pubkey(),
        entrants[1].key(),
        raffle,
        pda::vault(&raffle).0,
        Keypair::new().pubkey(),
    ];

    for (entry, _) in &own[..2] {
        for other in others {
            let instruction = close(&draw, &[(*entry, other)]);
            assert_eq!(
                refused_at(&mut draw.test, instruction, "wallet"),
                u32::from(ErrorCode::ConstraintAddress),
                "{entry}: {other}"
            );
        }
    }
    let mut closes = every_account(&draw, &entrants);
    // The second entrant's position, with the first entrant as its wallet.
    assert_eq!(
        closes[3].0,
        pda::entry_position(&raffle, &entrants[1].key()).0
    );
    closes[3].1 = entrants[0].key();
    let instruction = close(&draw, &closes);
    assert_eq!(
        refused_at(&mut draw.test, instruction, "wallet"),
        u32::from(ErrorCode::ConstraintAddress)
    );

    let closes = every_account(&draw, &entrants);
    draw.test.send(&[close(&draw, &closes)], &[]);
    assert_eq!(draw.stored().open_entry_accounts, 0);
}

/// Every lamport an entry account holds goes to its wallet, what somebody
/// else sent it too: to a receipt's address before the claim, which the
/// claim keeps as part of the receipt (docs/instructions.md, section 3),
/// and to the position after it.
#[test]
fn lamports_sent_to_an_entry_account_go_to_its_wallet_too() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let wallet = draw.test.stranger();
    let raffle = draw.raffle;
    let pig = core_collection_asset(&mut draw.test, draw.collection, wallet.pubkey());
    let (receipt, position) = (
        pda::entry_receipt(&raffle, &pig).0,
        pda::entry_position(&raffle, &wallet.pubkey()).0,
    );
    let payer = draw.test.payer.pubkey();
    draw.test.send(
        &[system_instruction::transfer(&payer, &receipt, 7_000_000)],
        &[],
    );
    let before = draw.test.lamports(&wallet.pubkey());
    draw.test.send(
        &[claim_entries(
            wallet.pubkey(),
            raffle,
            &[Nft::asset(PIGGY_GANG, &pig)],
        )],
        &[&wallet],
    );
    draw.test.send(
        &[system_instruction::transfer(&payer, &position, 3_000_000)],
        &[],
    );
    draw.test.set_time(END);
    draw.test.send(&[cancel(&draw)], &[&deployer]);

    let closes = entry_accounts(&raffle, &wallet.pubkey(), &[pig]);
    draw.test.send(&[close(&draw, &closes)], &[]);

    // The wallet paid what the receipt was short of, and has back that, and
    // what somebody sent each account.
    assert_eq!(
        draw.test.lamports(&wallet.pubkey()),
        before + 7_000_000 + 3_000_000
    );
}

/// A wallet that has emptied its account since its claim has its rent back
/// all the same: the close pays its address, and the account is there again,
/// with the rent.
#[test]
fn a_wallet_that_emptied_its_account_has_its_rent_back() {
    let mut draw = Draw::new();
    let entrants = settled(&mut draw);
    let wallet = &entrants[2].wallet;
    let payer = draw.test.payer.pubkey();
    let balance = draw.test.lamports(&wallet.pubkey());
    draw.test.send(
        &[system_instruction::transfer(
            &wallet.pubkey(),
            &payer,
            balance,
        )],
        &[wallet],
    );
    assert!(draw.test.svm.get_account(&wallet.pubkey()).is_none());
    let closes = entrants[2].accounts(&draw.raffle);
    let held: u64 = closes
        .iter()
        .map(|(entry, _)| draw.test.lamports(entry))
        .sum();

    draw.test.send(&[close(&draw, &closes)], &[]);

    let account = draw.test.svm.get_account(&wallet.pubkey()).unwrap();
    assert_eq!(
        (account.lamports, account.owner, account.data.len()),
        (held, system_program::ID, 0)
    );
}

/// Docs/account-model.md, section 9: a close leaves nothing of an account
/// behind. A transaction that sends lamports to a position's and a receipt's
/// address right after their close leaves each a plain account of the system
/// program's, without data: no position and no receipt survives it.
#[test]
fn a_closed_account_is_gone_also_where_it_is_funded_again() {
    let mut draw = Draw::new();
    let entrants = settled(&mut draw);
    let raffle = draw.raffle;
    let closes = entrants[0].accounts(&raffle)[..2].to_vec();
    let payer = draw.test.payer.pubkey();
    let lamports = rent(&draw.test, 0);
    let fund = |address: Pubkey| system_instruction::transfer(&payer, &address, lamports);

    let sent = draw.test.send(
        &[close(&draw, &closes), fund(closes[0].0), fund(closes[1].0)],
        &[],
    );

    assert_eq!(
        sent.event::<EntryAccountsClosed>(),
        EntryAccountsClosed {
            raffle,
            open_entry_accounts: 10,
            wallets: vec![entrants[0].key()],
            nfts: vec![entrants[0].pigs[0]],
        }
    );
    for (entry, _) in &closes {
        let account = draw.test.svm.get_account(entry).unwrap();
        assert_eq!(
            (account.owner, account.data.len(), account.lamports),
            (system_program::ID, 0, lamports)
        );
    }
    assert!(draw
        .test
        .entry_position(&raffle, &entrants[0].key())
        .is_none());
    assert!(draw
        .test
        .entry_receipt(&raffle, &entrants[0].pigs[0])
        .is_none());
}

// Which accounts a close takes.

/// An account that is no open entry account of this raffle is refused as
/// Anchor refuses an account of the wrong kind, and names `entry_account`:
/// - another raffle's position and receipt of the same wallet, which entered
///   there too: `ConstraintSeeds`
/// - the raffle itself and `Config`, the program's own of other types:
///   `AccountDiscriminatorMismatch`
/// - an account of the program's too short for a discriminator, which no
///   instruction writes: `AccountDiscriminatorNotFound`
/// - the raffle's vault, its escrow, and a copy of a position that another
///   program owns: `AccountOwnedByWrongProgram`
/// - an address with nothing at it, an entry account that a close closed,
///   and the same entry account twice in one close: `AccountNotInitialized`
///
/// None of them moves a lamport.
#[test]
fn an_account_that_is_no_open_entry_account_of_the_raffle_is_refused() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let entrants = three_entrants(&mut draw);
    let elsewhere = draw.claim_in(other, &entrants[0].wallet, 1);
    draw_it(&mut draw, &entrants[1].wallet);
    let instruction = claim(&draw, &entrants[1].wallet);
    draw.test.send(&[instruction], &[&entrants[1].wallet]);
    let raffle = draw.raffle;
    let wallet = entrants[0].key();
    let own = entrants[0].accounts(&raffle);
    // An account of the program's too short to have a discriminator, and a
    // copy of the wallet's position that another program owns.
    let short = Keypair::new().pubkey();
    let mut account = draw.test.svm.get_account(&own[0].0).unwrap();
    let position_bytes = account.data.clone();
    account.data = vec![1; 7];
    draw.test.svm.set_account(short, account.clone()).unwrap();
    let copy = Keypair::new().pubkey();
    account.data = position_bytes;
    account.owner = Keypair::new().pubkey();
    draw.test.svm.set_account(copy, account).unwrap();
    // A receipt of the second entrant's, which a close closes.
    let gone = entrants[1].accounts(&raffle)[1];
    draw.test.send(&[close(&draw, &[gone])], &[]);

    for (entry, error) in [
        (
            pda::entry_position(&other, &wallet).0,
            ErrorCode::ConstraintSeeds,
        ),
        (
            pda::entry_receipt(&other, &elsewhere[0]).0,
            ErrorCode::ConstraintSeeds,
        ),
        (raffle, ErrorCode::AccountDiscriminatorMismatch),
        (pda::config().0, ErrorCode::AccountDiscriminatorMismatch),
        (short, ErrorCode::AccountDiscriminatorNotFound),
        (pda::vault(&raffle).0, ErrorCode::AccountOwnedByWrongProgram),
        (
            pda::token_escrow(&raffle, &draw.stored().prize_mint).0,
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (copy, ErrorCode::AccountOwnedByWrongProgram),
        (Keypair::new().pubkey(), ErrorCode::AccountNotInitialized),
        (gone.0, ErrorCode::AccountNotInitialized),
    ] {
        let instruction = close(&draw, &[(entry, wallet)]);
        assert_eq!(
            refused_at(&mut draw.test, instruction, "entry_account"),
            u32::from(error),
            "{entry}"
        );
    }
    // The same position twice: the second finds it closed, and the first
    // close goes with the transaction.
    let instruction = close(&draw, &[own[0], own[1], own[0]]);
    assert_eq!(
        refused_at(&mut draw.test, instruction, "entry_account"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
    assert!(draw.test.entry_position(&raffle, &wallet).is_some());
    // Another raffle's accounts stay open, and this raffle's close.
    draw.test.send(&[close(&draw, &own)], &[]);
    assert!(draw.test.entry_position(&other, &wallet).is_some());
}

/// A close writes each entry account and each wallet, which have to be
/// passed as writable: Anchor's `ConstraintMut`, for the account by its
/// name.
#[test]
fn an_entry_account_or_a_wallet_passed_read_only_is_refused() {
    let mut draw = Draw::new();
    let entrants = settled(&mut draw);
    let own = entrants[0].accounts(&draw.raffle);

    for (place, name) in [
        (CLOSE_ACCOUNTS, "entry_account"),
        (CLOSE_ACCOUNTS + 1, "wallet"),
    ] {
        let mut instruction = close(&draw, &own[..1]);
        instruction.accounts[place].is_writable = false;
        assert_eq!(
            refused_at(&mut draw.test, instruction, name),
            u32::from(ErrorCode::ConstraintMut),
            "{name}"
        );
    }
    draw.test.send(&[close(&draw, &own[..1])], &[]);
}

/// A close takes its accounts in pairs, and at least one: a close without an
/// entry account is refused with `EmptyClose`, and one whose last entry
/// account has no wallet after it with Anchor's `AccountNotEnoughKeys`, which
/// names no account.
#[test]
fn a_close_takes_an_entry_account_and_its_wallet_and_at_least_one_of_them() {
    let mut draw = Draw::new();
    let entrants = settled(&mut draw);
    let own = entrants[0].accounts(&draw.raffle);

    let instruction = close(&draw, &[]);
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(RaffleError::EmptyClose)
    );
    for pairs in [0, 1] {
        let mut instruction = close(&draw, &own[..=pairs]);
        instruction.accounts.pop();
        assert_eq!(
            refused(&mut draw.test, instruction),
            u32::from(ErrorCode::AccountNotEnoughKeys),
            "{pairs}"
        );
    }
}

/// Another account in the place of one of the close's own fails in Anchor,
/// with the error for that account by its name: the raffle has to be one of
/// the program's raffles, at the address of its own creator and nonce, and
/// passed as writable. Another raffle that lets its entry accounts close
/// takes none of this raffle's: they name this one. Without the program
/// among its accounts the close can't emit, and fails in the runtime.
#[test]
fn another_account_in_the_place_of_one_of_the_closes_own_is_refused() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let other = draw.another_raffle(NONCE + 1);
    let entrants = settled(&mut draw);
    let raffle = draw.raffle;
    let own = entrants[0].accounts(&raffle);
    let instruction = close(&draw, &own);
    // A copy of the raffle, away from its seeds.
    let copy = Keypair::new().pubkey();
    let account = draw.test.svm.get_account(&raffle).unwrap();
    draw.test.svm.set_account(copy, account).unwrap();
    // The other raffle, cancelled: it lets its own entry accounts close.
    draw.raffle = other;
    draw.test.send(&[cancel(&draw)], &[&deployer]);
    draw.raffle = raffle;

    let with = |place: usize, address: Pubkey| {
        let mut wrong = instruction.clone();
        wrong.accounts[place].pubkey = address;
        wrong
    };
    for (address, error) in [
        (pda::config().0, ErrorCode::AccountDiscriminatorMismatch),
        (own[0].0, ErrorCode::AccountDiscriminatorMismatch),
        (pda::vault(&raffle).0, ErrorCode::AccountOwnedByWrongProgram),
        (Keypair::new().pubkey(), ErrorCode::AccountNotInitialized),
        (copy, ErrorCode::ConstraintSeeds),
    ] {
        assert_eq!(
            refused_at(&mut draw.test, with(0, address), "raffle"),
            u32::from(error),
            "{address}"
        );
    }
    let mut read_only = instruction.clone();
    read_only.accounts[0].is_writable = false;
    assert_eq!(
        refused_at(&mut draw.test, read_only, "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );
    assert_eq!(
        refused_at(&mut draw.test, with(0, other), "entry_account"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    assert_eq!(
        refused_at(&mut draw.test, with(1, raffle), "event_authority"),
        u32::from(ErrorCode::ConstraintAddress)
    );
    assert_eq!(
        fail(&mut draw.test, with(2, mpl_core::ID)).err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );

    draw.test.send(&[instruction], &[]);
}

/// docs/instructions.md, section 3: a close with several things wrong gets
/// the error of the first, in the documented order. Anchor's checks of the
/// raffle, the raffle's gate, an entry account at all, and then for each
/// entry account in turn: that its wallet follows it, its type, its raffle,
/// that it is writable, its wallet's address, and that the wallet is
/// writable.
#[test]
fn a_closes_checks_come_in_the_documented_order() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let entrants = three_entrants(&mut draw);
    let elsewhere = draw.claim_in(other, &entrants[0].wallet, 1);
    let wallet = entrants[0].key();
    let own = entrants[0].accounts(&draw.raffle);
    let stranger = Keypair::new().pubkey();
    // `entry`, then `wallet_in_place` after it, each read-only where its
    // flag says so, and an entry account without its wallet behind them.
    let build = |draw: &Draw,
                 entry: Pubkey,
                 entry_writable: bool,
                 wallet_in_place: Pubkey,
                 wallet_writable: bool| {
        let mut instruction = close(draw, &[(entry, wallet_in_place), own[2]]);
        instruction.accounts[CLOSE_ACCOUNTS].is_writable = entry_writable;
        instruction.accounts[CLOSE_ACCOUNTS + 1].is_writable = wallet_writable;
        instruction.accounts.pop();
        instruction
    };

    // The raffle read-only, and live.
    let mut instruction = close(&draw, &[]);
    instruction.accounts[0].is_writable = false;
    assert_eq!(
        refused_at(&mut draw.test, instruction, "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );
    let instruction = build(&draw, pda::config().0, false, stranger, false);
    assert_eq!(refused(&mut draw.test, instruction), too_early());
    // Settled: the raffle lets its entry accounts close.
    draw_it(&mut draw, &entrants[1].wallet);
    let instruction = claim(&draw, &entrants[1].wallet);
    draw.test.send(&[instruction], &[&entrants[1].wallet]);
    let instruction = close(&draw, &[]);
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(RaffleError::EmptyClose)
    );
    // An account without its wallet, which is no entry account either.
    let mut instruction = close(&draw, &[(pda::config().0, stranger)]);
    instruction.accounts.pop();
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(ErrorCode::AccountNotEnoughKeys)
    );
    let other_receipt = pda::entry_receipt(&other, &elsewhere[0]).0;
    for (instruction, account, error) in [
        (
            build(&draw, pda::config().0, false, stranger, false),
            "entry_account",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            build(&draw, other_receipt, false, stranger, false),
            "entry_account",
            ErrorCode::ConstraintSeeds,
        ),
        (
            build(&draw, own[1].0, false, stranger, false),
            "entry_account",
            ErrorCode::ConstraintMut,
        ),
        (
            build(&draw, own[1].0, true, stranger, false),
            "wallet",
            ErrorCode::ConstraintAddress,
        ),
        (
            build(&draw, own[1].0, true, wallet, false),
            "wallet",
            ErrorCode::ConstraintMut,
        ),
    ] {
        assert_eq!(
            refused_at(&mut draw.test, instruction, account),
            u32::from(error),
            "{account}"
        );
    }
    let instruction = build(&draw, own[1].0, true, wallet, true);
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(ErrorCode::AccountNotEnoughKeys)
    );
    draw.test.send(&[close(&draw, &own[1..2])], &[]);
}

// What a close costs.

/// A close's bytes, as anyone sends it and pays its fee.
fn size(test: &Test, instructions: &[Instruction]) -> usize {
    let message = Message::new_with_blockhash(
        instructions,
        Some(&test.payer.pubkey()),
        &test.svm.latest_blockhash(),
    );
    wire_size(&message)
}

/// What a close has to stay under, with the most entry accounts that fit a
/// transaction: well above what the tests see. An instruction has 200,000
/// units by default.
const LARGEST_BAR: u64 = 100_000;

/// A close fits a transaction, as anyone sends it and pays its fee, also
/// behind the two instructions of a priority fee: so many bytes before its
/// first entry account, 34 for each entry account, its address and the
/// places of it and its wallet, and 32 for each wallet. Three wallets' 26
/// entry accounts fit one, and 24 behind a priority fee.
///
/// Its compute is far below the default budget: a close searches for no
/// address, and the event authority's search costs the same every time. So
/// it is the same for the same accounts in every run.
#[test]
fn a_close_fits_a_transaction_and_the_default_compute_budget() {
    let mut draw = Draw::new();
    // A wallet's first pig, a wallet at the cap, and three wallets with as
    // many entry accounts as fit a transaction.
    let single = enter(&mut draw, 1);
    let capped = enter(&mut draw, 10);
    let most = [
        enter(&mut draw, 10),
        enter(&mut draw, 10),
        enter(&mut draw, 4),
    ];
    draw.test.set_time(END);
    let deployer = draw.deployer.insecure_clone();
    draw.test.send(&[cancel(&draw)], &[&deployer]);
    let raffle = draw.raffle;
    let [limit, price] = priority_fee(200_000, 1_000);
    let with_fee = |instruction: Instruction| [limit.clone(), price.clone(), instruction];

    // The bytes, by entry accounts and wallets.
    let one = single.accounts(&raffle);
    let cap = capped.accounts(&raffle);
    let most = every_account(&draw, &most);
    assert_eq!((one.len(), cap.len(), most.len()), (2, 11, 27));
    let bytes = |closes: &[(Pubkey, Pubkey)]| size(&draw.test, &[close(&draw, closes)]);
    let base = bytes(&one) - 2 * 34 - 32;
    let fee = size(&draw.test, &with_fee(close(&draw, &one))) - bytes(&one);
    assert_eq!(bytes(&cap), base + 11 * 34 + 32);
    for (accounts, wallets) in [(26, 3), (24, 3), (22, 2)] {
        assert_eq!(
            bytes(&most[..accounts]),
            base + accounts * 34 + wallets * 32
        );
    }
    assert!(bytes(&most[..26]) <= MAX_TRANSACTION_BYTES);
    assert!(bytes(&most[..27]) > MAX_TRANSACTION_BYTES);
    assert!(bytes(&most[..24]) + fee <= MAX_TRANSACTION_BYTES);
    assert!(bytes(&most[..25]) + fee > MAX_TRANSACTION_BYTES);

    // The compute, with a priority fee: each close closes what it names.
    let mut units = |closes: &[(Pubkey, Pubkey)]| {
        let sent = draw.test.send(&with_fee(close(&draw, closes)), &[]);
        sent.meta.compute_units_consumed
    };
    let one_units = units(&one);
    let cap_units = units(&cap);
    let most_units = units(&most[..24]);
    println!(
        "close_entry_accounts: {base} bytes before the first entry account, {fee} more with a \
         priority fee; {one_units} units for a position and a receipt, {cap_units} for a \
         position and ten receipts, {most_units} for 24 accounts of three wallets"
    );
    assert!(most_units < LARGEST_BAR, "{most_units}");
    let about = |units: u64| grouped(usize::try_from((units + 50) / 100 * 100).unwrap());
    let per_account = (cap_units - one_units) / 9;

    // What the formula gives for a wallet's whole entry, a position and
    // twelve receipts at the most, and for wallets with one NFT each: nine
    // fit, with a priority fee or without.
    let whole = base + 13 * 34 + 32;
    let singles = |wallets: usize| base + wallets * (2 * 34 + 32);
    assert!(singles(9) + fee <= MAX_TRANSACTION_BYTES);
    assert!(singles(10) > MAX_TRANSACTION_BYTES);

    // The figures docs/instructions.md gives.
    let section = section();
    for figure in [
        "`close_entry_accounts`'s data is 8 bytes".to_owned(),
        format!("{base} bytes before its first entry account"),
        format!("and {} with a priority fee", base + fee),
        format!(
            "`{base} + 34 × accounts + 32 × wallets ≤ {}`",
            grouped(MAX_TRANSACTION_BYTES)
        ),
        format!("is {whole} bytes"),
        "Three wallets' 26 entry accounts fit one transaction, and 24 behind a priority fee"
            .to_owned(),
        "Nine wallets that entered one NFT each fit one either way".to_owned(),
        format!("used about {} compute units", about(one_units)),
        format!("adds about {}", about(per_account)),
        format!("used about {}.", about(most_units)),
    ] {
        assert!(section.contains(&figure), "{figure}");
    }
}
