//! `cancel_raffle` (docs/instructions.md): the authority's cancel of a raffle
//! before its draw is requested (spec E-A1), the break-glass cancel of a draw
//! that is stuck (spec D15, E-D5), and nothing in between (spec E-D7). What
//! each writes, each way it fails, and the event it emits.
//!
//! The raffles are `draw.rs`'s: in a VM that runs ORAO's own program, whose
//! answers the tests give with keys of their own (`orao.rs`). The authority
//! sends the cancels and pays their fees, as on devnet.

use {
    crate::{
        create::{allowlist, partner, priority_fee, rent, stored, DAY, NONCE},
        draw::{three_wallets, Draw, END},
        harness::{
            accept_authority, cancel_raffle, cancel_raffle_accounts, claim_entries, create_raffle,
            create_raffle_accounts, set_authority, terms, wire_size, Nft, MAX_TRANSACTION_BYTES,
            PIGGY_GANG,
        },
        metaplex::{core_collection_asset, give, token},
        orao::Orao,
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::instruction::{error::InstructionError, Instruction},
    },
    raffles::{
        constants::BREAK_GLASS_DELAY_SECS,
        error::RaffleError,
        events::{RaffleCancelled, WinnerDrawn},
        state::{CancelReason, PrizeKind, Raffle, RaffleState},
        vrf,
    },
    raffles_client::pda,
    solana_keypair::Keypair,
    solana_message::Message,
    solana_signer::Signer,
    solana_transaction::TransactionError,
};

const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");

/// When the break-glass cancel of a raffle whose draw was requested at `END`
/// is first allowed.
const STUCK_AT: i64 = END + BREAK_GLASS_DELAY_SECS;

/// The places of `cancel_raffle`'s accounts, as section 3 of the document
/// has them.
const AUTHORITY: usize = 0;
const CONFIG: usize = 1;
const RAFFLE: usize = 2;
const VRF_REQUEST: usize = 3;
const EVENT_AUTHORITY: usize = 4;
const PROGRAM: usize = 5;

/// The reasons a raffle is cancelled for before its draw is requested.
const BEFORE_THE_REQUEST: [CancelReason; 4] = [
    CancelReason::PrizeDefect,
    CancelReason::RulesDefect,
    CancelReason::EntriesCompromised,
    CancelReason::Other,
];

/// Makes the raffle's authority, the config's, the payer of every
/// transaction from here on: it signs each cancel, and pays its fee. A test
/// calls it once it has made its NFTs and its tokens, which the first payer
/// has the authority over.
fn authority_pays(draw: &mut Draw) {
    draw.test.payer = draw.deployer.insecure_clone();
}

/// The authority's cancel of the raffle for `reason`, with `vrf_request` as
/// ORAO's request account for the raffle's `vrf_seed`, which only the
/// break-glass cancel reads.
fn cancel(draw: &Draw, vrf_request: Option<Pubkey>, reason: impl Into<u8>) -> Instruction {
    cancel_raffle(
        &cancel_raffle_accounts(draw.deployer.pubkey(), draw.raffle, vrf_request),
        reason,
    )
}

/// The break-glass cancel of the raffle: as stuck, with ORAO's account for
/// its latest request.
fn break_glass(draw: &Draw) -> Instruction {
    cancel(draw, Some(draw.request_account()), CancelReason::DrawStuck)
}

/// A raffle that a partner of the registry creates at the cluster's time,
/// a week long, with a token of its own for a prize. The partner, which
/// isn't the authority, and the raffle.
fn partners_raffle(draw: &mut Draw) -> (Keypair, Pubkey) {
    let deployer = draw.deployer.insecure_clone();
    let partner = partner(&mut draw.test, &deployer);
    let prize = token(&mut draw.test, 6);
    give(&mut draw.test, prize, partner.pubkey(), 1_000);
    allowlist(&mut draw.test, &deployer, PrizeKind::Mint, prize);
    let accounts = create_raffle_accounts(partner.pubkey(), NONCE, prize, PrizeKind::Mint, prize);
    let terms = terms(draw.test.now());
    draw.test
        .send(&[create_raffle(&accounts, NONCE, 100, &terms)], &[&partner]);
    (partner, accounts.raffle)
}

// Before the draw is requested.

/// Spec E-A1: the authority cancels a raffle that is live, with entries
/// claimed in it. The raffle is Cancelled with the reason, and nothing else
/// of it changes, byte for byte: its entries are void, and stay counted for
/// the closes of their accounts. The event names the raffle, the authority
/// and the reason. Nothing moves: the prize stays in escrow and the draw fee
/// in the vault, and the authority pays its transaction's fee and nothing
/// else.
///
/// From then on the raffle takes no claim, no request and no answer, and no
/// second cancel.
#[test]
fn the_authority_cancels_a_raffle_with_entries_before_its_draw() {
    let mut draw = Draw::new();
    let wallets = three_wallets(&mut draw);
    let late = draw.test.stranger();
    let pig = core_collection_asset(&mut draw.test, draw.collection, late.pubkey());
    authority_pays(&mut draw);
    draw.test.set_time(END - DAY);
    let live = draw.stored();
    assert_eq!(
        (live.state().unwrap(), live.total_entries),
        (RaffleState::Active, 9)
    );
    let escrow = pda::token_escrow(&draw.raffle, &live.prize_mint).0;
    let watched: Vec<Pubkey> = [
        draw.deployer.pubkey(),
        pda::vault(&draw.raffle).0,
        escrow,
        draw.orao.treasury,
    ]
    .into_iter()
    .chain(
        wallets
            .iter()
            .map(|wallet| pda::entry_position(&draw.raffle, &wallet.pubkey()).0),
    )
    .collect();
    let accounts = |draw: &Draw| {
        watched
            .iter()
            .map(|address| draw.test.svm.get_account(address).unwrap())
            .collect::<Vec<_>>()
    };
    let before = accounts(&draw);
    let tokens = draw.test.tokens(&escrow);

    let instruction = cancel(&draw, None, CancelReason::PrizeDefect);
    let sent = draw.test.send(&[instruction], &[]);

    // One event, right under the instruction the authority sent.
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<RaffleCancelled>(),
        RaffleCancelled {
            raffle: draw.raffle,
            authority: draw.deployer.pubkey(),
            cancel_reason: CancelReason::PrizeDefect.into(),
        }
    );
    // The raffle is Cancelled, with its reason, and otherwise as it was.
    let cancelled = Raffle {
        state: RaffleState::Cancelled.into(),
        cancel_reason: CancelReason::PrizeDefect.into(),
        ..live
    };
    assert_eq!(draw.stored(), cancelled);
    assert_eq!(
        draw.raffle_account(),
        (stored(&cancelled), rent(&draw.test, Raffle::SPACE))
    );
    // The authority paid its one signature's fee, and nothing else moved:
    // not the vault, the escrow, ORAO's treasury or a position.
    let after = accounts(&draw);
    assert_eq!(before[0].lamports - after[0].lamports, sent.meta.fee);
    assert_eq!(sent.meta.fee, 5_000);
    assert_eq!(before[1..], after[1..]);
    assert_eq!(draw.test.tokens(&escrow), tokens);

    // Void: no claim, at any time.
    let claim = claim_entries(late.pubkey(), draw.raffle, &[Nft::asset(PIGGY_GANG, &pig)]);
    assert_eq!(
        draw.test.send_err(&[claim], &[&late]),
        u32::from(RaffleError::RaffleNotLive)
    );
    // No request, once it would have ended, and no answer.
    draw.test.set_time(END);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    assert_eq!(
        draw.refused(request),
        u32::from(RaffleError::InvalidTransition)
    );
    let fulfill = draw.fulfill(&wallets[0]);
    assert_eq!(
        draw.refused(fulfill),
        u32::from(RaffleError::InvalidTransition)
    );
    // And no second cancel, for any reason.
    for &reason in CancelReason::ALL {
        let again = cancel(&draw, None, reason);
        assert_eq!(
            draw.refused(again),
            u32::from(RaffleError::InvalidTransition),
            "{reason:?}"
        );
    }
    assert_eq!(draw.stored(), cancelled);
}

/// Spec E-A1: the cancel window is the whole time before the draw is
/// requested: a raffle is cancelled live or once it has ended, at its end to
/// the second and long after, with or without entries. Each reason that a
/// cancel before the request can have is recorded as it was given, rules that
/// misstate the raffle among them (spec E-I7).
#[test]
fn a_raffle_is_cancelled_any_time_before_its_draw_for_any_of_four_reasons() {
    for (now, reason) in [
        (END - 1, CancelReason::RulesDefect),
        (END, CancelReason::EntriesCompromised),
        (END + 365 * DAY, CancelReason::Other),
        (END + 1, CancelReason::PrizeDefect),
    ] {
        let mut draw = Draw::new();
        if reason != CancelReason::PrizeDefect {
            draw.enter(2);
        }
        authority_pays(&mut draw);
        draw.test.set_time(now);

        let instruction = cancel(&draw, None, reason);
        let event: RaffleCancelled = draw.test.send(&[instruction], &[]).event();

        assert_eq!(event.cancel_reason, u8::from(reason));
        let raffle = draw.stored();
        assert_eq!(raffle.state().unwrap(), RaffleState::Cancelled);
        assert_eq!(raffle.cancel_reason().unwrap(), reason);
        assert_eq!(raffle.end_ts, END);
    }
    assert_eq!(
        BEFORE_THE_REQUEST.map(u8::from),
        [1, 2, 3, 255],
        "the four of section 3"
    );
}

/// Only the authority cancels (spec §3): `Config.authority` as it is when
/// the cancel runs. A stranger, the raffle's own creator, an authority that
/// is only proposed and one that has handed on are refused, and a cancel
/// that the authority didn't sign fails as that.
#[test]
fn only_the_authority_cancels_a_raffle() {
    let mut draw = Draw::new();
    let (creator, raffle) = partners_raffle(&mut draw);
    let deployer = draw.deployer.insecure_clone();
    let heir = draw.test.stranger();
    let stranger = draw.test.stranger();
    let created = draw.test.svm.get_account(&raffle).unwrap();
    let by = |signer: &Keypair| {
        cancel_raffle(
            &cancel_raffle_accounts(signer.pubkey(), raffle, None),
            CancelReason::Other,
        )
    };

    for signer in [&stranger, &creator] {
        let error = draw.test.send_err(&[by(signer)], &[signer]);
        assert_eq!(
            error,
            u32::from(RaffleError::Unauthorized),
            "{}",
            signer.pubkey()
        );
    }
    // Proposed, and not yet accepted: the authority is still the deployer.
    draw.test.send(
        &[set_authority(deployer.pubkey(), heir.pubkey())],
        &[&deployer],
    );
    let error = draw.test.send_err(&[by(&heir)], &[&heir]);
    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    // Unsigned.
    let mut unsigned = by(&deployer);
    unsigned.accounts[AUTHORITY].is_signer = false;
    let error = draw.test.send_err(&[unsigned], &[]);
    assert_eq!(error, u32::from(ErrorCode::AccountNotSigner));
    assert_eq!(draw.test.svm.get_account(&raffle).unwrap(), created);

    // Accepted: the heir cancels, and the deployer no longer does.
    draw.test.send(&[accept_authority(heir.pubkey())], &[&heir]);
    let error = draw.test.send_err(&[by(&deployer)], &[&deployer]);
    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    let event: RaffleCancelled = draw.test.send(&[by(&heir)], &[&heir]).event();
    assert_eq!((event.raffle, event.authority), (raffle, heir.pubkey()));
}

/// A pause doesn't block a cancel (spec §10): like every instruction of the
/// authority, it stays open, and a paused program's raffles can be cancelled
/// before their draw, and as stuck after it.
#[test]
fn a_pause_does_not_block_a_cancel() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    draw.enter_in(other, 1);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    draw.requested();
    draw.pause(true);

    let accounts = cancel_raffle_accounts(draw.deployer.pubkey(), other, None);
    let instruction = cancel_raffle(&accounts, CancelReason::Other);
    draw.test.send(&[instruction], &[]);
    draw.test.set_time(STUCK_AT);
    let instruction = break_glass(&draw);
    draw.test.send(&[instruction], &[]);

    assert_eq!(
        draw.test.raffle(&other).unwrap().state().unwrap(),
        RaffleState::Cancelled
    );
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Cancelled);
    assert!(draw.test.config().paused);
}

// Once the draw is requested.

/// Spec E-D7: once its draw is requested, a raffle has randomness in
/// flight, and isn't cancelled: not a second after the request, not a day
/// later, and not a second before the break-glass delay has passed, also
/// with ORAO's account for its request in hand.
///
/// Spec E-D5: from then on the authority cancels it, as stuck, while ORAO
/// hasn't answered. The raffle keeps everything of its draw but its state
/// and the reason, and ORAO keeps the request. An answer that comes after
/// the cancel returns the rent it frees to the vault, and is never read.
#[test]
fn a_drawing_raffle_is_cancelled_only_once_its_draw_has_been_stuck_for_seven_days() {
    let mut draw = Draw::new();
    let wallet = draw.enter(3);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    let seed = draw.requested();
    assert_eq!(draw.stored().break_glass_at(), Some(STUCK_AT));

    for now in [END, END + 1, END + DAY, STUCK_AT - 1] {
        draw.test.set_time(now);
        let instruction = break_glass(&draw);
        assert_eq!(
            draw.refused(instruction),
            u32::from(RaffleError::DrawNotStuck),
            "{now}"
        );
    }
    let drawing = draw.stored();
    assert_eq!(drawing.state().unwrap(), RaffleState::Drawing);

    draw.test.set_time(STUCK_AT);
    let instruction = break_glass(&draw);
    let sent = draw.test.send(&[instruction], &[]);

    assert_eq!(
        sent.event::<RaffleCancelled>(),
        RaffleCancelled {
            raffle: draw.raffle,
            authority: draw.deployer.pubkey(),
            cancel_reason: CancelReason::DrawStuck.into(),
        }
    );
    let cancelled = Raffle {
        state: RaffleState::Cancelled.into(),
        cancel_reason: CancelReason::DrawStuck.into(),
        ..drawing
    };
    assert_eq!(draw.stored(), cancelled);
    assert!(Orao::request(&draw.test, &seed)
        .unwrap()
        .pending()
        .is_some());

    // ORAO answers after all. The freed rent comes back to the vault, and
    // the answer is never read.
    let vault = draw.vault();
    draw.orao.fulfill_by_quorum(&mut draw.test, &seed);
    assert!(draw.vault() > vault);
    let fulfill = draw.fulfill(&wallet);
    assert_eq!(
        draw.refused(fulfill),
        u32::from(RaffleError::InvalidTransition)
    );
    assert_eq!(draw.stored(), cancelled);
}

/// The break-glass delay counts from the first request (spec D15, E-D5):
/// asking again, which anyone can, doesn't move it. A raffle asked for again
/// the day before the delay is up is cancelled when it would have been
/// without that, and the cancel reads the latest request.
#[test]
fn asking_again_does_not_move_the_break_glass_delay() {
    let mut draw = Draw::new();
    draw.enter(1);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    draw.requested();
    draw.test.set_time(STUCK_AT - DAY);
    draw.wait_for_the_retry();
    let asked_again = draw.ask_again();
    assert_eq!(
        (asked_again.vrf_requests, asked_again.draw_requested_at),
        (2, END)
    );
    assert_eq!(draw.stored().break_glass_at(), Some(STUCK_AT));

    draw.test.set_time(STUCK_AT - 1);
    let instruction = break_glass(&draw);
    assert_eq!(
        draw.refused(instruction),
        u32::from(RaffleError::DrawNotStuck)
    );
    draw.test.set_time(STUCK_AT);
    let instruction = break_glass(&draw);
    assert_eq!(
        instruction.accounts[VRF_REQUEST].pubkey,
        asked_again.vrf_request
    );
    draw.test.send(&[instruction], &[]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Cancelled);
}

/// Spec E-D5: an answer that is out stands. A raffle whose latest request
/// ORAO has answered has a winner that anyone can record, so the authority
/// doesn't cancel it, however long it waits: the cancel fails, the raffle
/// stays as it was, and `fulfill_draw` records the winner. Answers short of a
/// quorum are no answer, and stop no cancel.
#[test]
fn a_raffle_whose_answer_is_out_is_not_cancelled() {
    let mut draw = Draw::new();
    let wallets = three_wallets(&mut draw);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    let seed = draw.requested();
    draw.answer_drawing(4);
    draw.test.set_time(STUCK_AT + 30 * DAY);
    let drawing = draw.raffle_account();

    let instruction = break_glass(&draw);
    assert_eq!(
        draw.refused(instruction),
        u32::from(RaffleError::VrfRequestFulfilled)
    );
    assert_eq!(draw.raffle_account(), drawing);
    let fulfill = draw.fulfill(&wallets[1]);
    let event: WinnerDrawn = draw.test.send(&[fulfill], &[]).event();
    assert_eq!(
        (event.winner_index, event.vrf_request),
        (4, vrf::find_request_address(&seed).0)
    );
    let instruction = break_glass(&draw);
    assert_eq!(
        draw.refused(instruction),
        u32::from(RaffleError::InvalidTransition)
    );

    // Short of a quorum: one of ORAO's authorities answered, and no more.
    let mut draw = Draw::new();
    draw.enter(1);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    let seed = draw.requested();
    draw.orao.fulfill(&mut draw.test, &seed, 0);
    draw.test.set_time(STUCK_AT);
    let instruction = break_glass(&draw);
    draw.test.send(&[instruction], &[]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Cancelled);
}

/// The break-glass cancel reads ORAO's account for the raffle's latest
/// seed, and no other: the program derives the address itself. Without it
/// the cancel is malformed, as without any account it needs, and another
/// account in its place is refused as an account that isn't where its seeds
/// put it: an earlier request of the raffle's that ORAO did answer, after
/// the raffle had asked again, among them. Each error names `vrf_request`.
/// That earlier answer is never read, and stops no cancel. A cancel before
/// the request reads nothing in that place.
#[test]
fn the_break_glass_cancel_reads_the_latest_request_and_no_other() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    let replaced = draw.requested();
    draw.wait_for_the_retry();
    let latest = draw.ask_again();
    // ORAO answers the replaced request, late.
    draw.orao.fulfill_by_quorum(&mut draw.test, &replaced);
    draw.test.set_time(STUCK_AT);
    let drawing = draw.raffle_account();
    let (_, bump) = vrf::find_request_address(&latest.vrf_seed);
    let next_bump = (0..bump).rev().find_map(|bump| {
        Pubkey::create_program_address(
            &[b"orao-vrf-randomness-request", &latest.vrf_seed, &[bump]],
            &orao_solana_vrf::ID,
        )
        .ok()
    });

    let without = cancel(&draw, None, CancelReason::DrawStuck);
    assert_eq!(
        draw.refused_at(without, "vrf_request"),
        u32::from(ErrorCode::ConstraintAccountIsNone)
    );
    for in_its_place in [
        vrf::find_request_address(&replaced).0,
        next_bump.expect("no bump below the canonical one gives an address"),
        vrf::NETWORK_STATE,
        draw.raffle,
        Keypair::new().pubkey(),
    ] {
        let wrong = cancel(&draw, Some(in_its_place), CancelReason::DrawStuck);
        assert_eq!(
            draw.refused_at(wrong, "vrf_request"),
            u32::from(ErrorCode::ConstraintSeeds),
            "{in_its_place}"
        );
    }
    assert_eq!(draw.raffle_account(), drawing);
    let instruction = break_glass(&draw);
    assert_eq!(instruction.accounts[VRF_REQUEST].pubkey, latest.vrf_request);
    draw.test.send(&[instruction], &[]);

    // Before the request: an answered request in the place, which isn't
    // read.
    let mut accounts = cancel_raffle_accounts(draw.deployer.pubkey(), other, None);
    accounts.vrf_request = Some(vrf::find_request_address(&replaced).0);
    let instruction = cancel_raffle(&accounts, CancelReason::Other);
    draw.test.send(&[instruction], &[]);
    assert_eq!(
        draw.test.raffle(&other).unwrap().state().unwrap(),
        RaffleState::Cancelled
    );
}

/// The reason is the cancel's own. No raffle is cancelled as stuck before
/// its draw is requested, and one that is Drawing is cancelled as stuck and
/// for no other reason. `NotCancelled` cancels nothing, and a byte that is
/// no reason at all is refused as that. Each refusal leaves the raffle as it
/// was.
#[test]
fn a_cancel_takes_only_the_reasons_of_its_edge() {
    let mut draw = Draw::new();
    draw.enter(1);
    authority_pays(&mut draw);
    let created = draw.raffle_account();
    for (reason, error) in [
        (
            u8::from(CancelReason::DrawStuck),
            RaffleError::CancelReasonMismatch,
        ),
        (
            u8::from(CancelReason::NotCancelled),
            RaffleError::CancelReasonMismatch,
        ),
        (5, RaffleError::InvalidCancelReason),
        (254, RaffleError::InvalidCancelReason),
    ] {
        let instruction = cancel(&draw, None, reason);
        assert_eq!(draw.refused(instruction), u32::from(error), "{reason}");
    }
    assert_eq!(draw.raffle_account(), created);

    draw.test.set_time(END);
    draw.requested();
    draw.test.set_time(STUCK_AT);
    let stuck = draw.raffle_account();
    let latest = Some(draw.request_account());
    for reason in BEFORE_THE_REQUEST
        .into_iter()
        .chain([CancelReason::NotCancelled])
    {
        let instruction = cancel(&draw, latest, reason);
        assert_eq!(
            draw.refused(instruction),
            u32::from(RaffleError::CancelReasonMismatch),
            "{reason:?}"
        );
    }
    let instruction = cancel(&draw, latest, 7);
    assert_eq!(
        draw.refused(instruction),
        u32::from(RaffleError::InvalidCancelReason)
    );
    assert_eq!(draw.raffle_account(), stuck);
    let instruction = break_glass(&draw);
    draw.test.send(&[instruction], &[]);
}

/// Spec E-D7: only a raffle that is Active or Drawing is cancelled. One that
/// is Drawn has its winner, and one that is Settled or Cancelled is past
/// that, whatever the reason and the clock. A state byte that no instruction
/// writes is no state at all.
#[test]
fn a_raffle_past_its_draw_is_not_cancelled() {
    // Drawn, by ORAO's answer.
    let mut draw = Draw::new();
    let wallet = draw.enter(2);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    draw.requested();
    draw.answer_drawing(0);
    let fulfill = draw.fulfill(&wallet);
    draw.test.send(&[fulfill], &[]);
    draw.test.set_time(STUCK_AT + DAY);
    let drawn = draw.raffle_account();
    for reason in [CancelReason::DrawStuck, CancelReason::Other] {
        let instruction = cancel(&draw, Some(draw.request_account()), reason);
        assert_eq!(
            draw.refused(instruction),
            u32::from(RaffleError::InvalidTransition),
            "{reason:?}"
        );
    }
    assert_eq!(draw.raffle_account(), drawn);

    // Settled, and a state byte that no instruction writes.
    for (state, error) in [
        (
            u8::from(RaffleState::Settled),
            RaffleError::InvalidTransition,
        ),
        (9, RaffleError::InvalidRaffleState),
    ] {
        let mut draw = Draw::new();
        authority_pays(&mut draw);
        draw.edit_raffle(|raffle| raffle.state = state);
        let instruction = cancel(&draw, None, CancelReason::Other);
        assert_eq!(draw.refused(instruction), u32::from(error), "{state}");
    }
}

/// Another account in the place of one of the instruction's own fails in
/// Anchor, before the program looks at the raffle, with the error for that
/// account by its name. The raffle has to be passed as writable, the event
/// authority is the program's, and the program has to be among the accounts.
#[test]
fn another_account_in_the_place_of_one_of_the_cancels_own_is_refused() {
    let mut draw = Draw::new();
    authority_pays(&mut draw);
    let instruction = cancel(&draw, None, CancelReason::Other);
    let created = draw.raffle_account();
    let forged_config = draw.test.forged_config(draw.deployer.pubkey());
    let forged_raffle = Keypair::new().pubkey();
    let account = draw.test.svm.get_account(&draw.raffle).unwrap();
    draw.test.svm.set_account(forged_raffle, account).unwrap();
    let stranger = draw.test.stranger().pubkey();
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
        (RAFFLE, forged_raffle, "raffle", ErrorCode::ConstraintSeeds),
        (
            RAFFLE,
            pda::config().0,
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            RAFFLE,
            stranger,
            "raffle",
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (RAFFLE, nobody, "raffle", ErrorCode::AccountNotInitialized),
        (
            EVENT_AUTHORITY,
            stranger,
            "event_authority",
            ErrorCode::ConstraintAddress,
        ),
    ] {
        let mut wrong = instruction.clone();
        assert_ne!(wrong.accounts[place].pubkey, in_its_place);
        wrong.accounts[place].pubkey = in_its_place;
        assert_eq!(
            draw.refused_at(wrong, name),
            u32::from(error),
            "{name}: {in_its_place}"
        );
    }

    // The raffle is written, so it has to be passed as writable. Nothing
    // else is.
    let written: Vec<bool> = instruction
        .accounts
        .iter()
        .map(|meta| meta.is_writable)
        .collect();
    assert_eq!(written, [false, false, true, false, false, false]);
    let mut read_only = instruction.clone();
    read_only.accounts[RAFFLE].is_writable = false;
    assert_eq!(
        draw.refused_at(read_only, "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );

    // Without the program among its accounts the instruction can't emit,
    // and fails in the runtime: the program's address is in the request
    // account's place as well, which Anchor reads as none.
    let mut wrong = instruction.clone();
    for place in [VRF_REQUEST, PROGRAM] {
        assert_eq!(wrong.accounts[place].pubkey, raffles::ID);
        wrong.accounts[place].pubkey = mpl_core::ID;
    }
    assert_eq!(
        draw.fail(wrong).err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );

    assert_eq!(draw.raffle_account(), created);
    draw.test.send(&[instruction], &[]);
}

/// A cancel with several things wrong fails at the first of them, in the
/// order of section 3 of the document: Anchor's checks of the accounts, the
/// authority among them, then the raffle's state, for a raffle that is
/// Drawing the break-glass delay, ORAO's request account and its answer,
/// and then the reason.
#[test]
fn a_cancels_checks_come_in_the_documented_order() {
    let mut draw = Draw::new();
    draw.enter(2);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    let seed = draw.requested();
    let (latest, _) = vrf::find_request_address(&seed);
    let stranger = draw.test.stranger();
    // Signed by a stranger, the raffle read-only, Drawn, before the delay,
    // without ORAO's account, and a byte that is no reason.
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Drawn.into());
    let raffle = draw.raffle;
    let accounts = |signer: Pubkey, vrf_request: Option<Pubkey>| {
        cancel_raffle_accounts(signer, raffle, vrf_request)
    };
    let mut wrong = cancel_raffle(&accounts(stranger.pubkey(), None), 9);
    wrong.accounts[RAFFLE].is_writable = false;

    assert_eq!(
        draw.test.send_err(&[wrong.clone()], &[&stranger]),
        u32::from(RaffleError::Unauthorized)
    );
    wrong.accounts[AUTHORITY].pubkey = draw.deployer.pubkey();
    assert_eq!(
        draw.refused_at(wrong.clone(), "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );
    wrong.accounts[RAFFLE].is_writable = true;
    assert_eq!(
        draw.refused(wrong.clone()),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Drawing.into());
    assert_eq!(
        draw.refused(wrong.clone()),
        u32::from(RaffleError::DrawNotStuck)
    );
    draw.test.set_time(STUCK_AT);
    assert_eq!(
        draw.refused_at(wrong.clone(), "vrf_request"),
        u32::from(ErrorCode::ConstraintAccountIsNone)
    );
    wrong.accounts[VRF_REQUEST].pubkey = Keypair::new().pubkey();
    assert_eq!(
        draw.refused_at(wrong.clone(), "vrf_request"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    wrong.accounts[VRF_REQUEST].pubkey = latest;
    // ORAO answers, and the answer is taken away again: the account as it
    // was before.
    let pending = draw.test.svm.get_account(&latest).unwrap();
    draw.orao.fulfill_by_quorum(&mut draw.test, &seed);
    assert_eq!(
        draw.refused(wrong.clone()),
        u32::from(RaffleError::VrfRequestFulfilled)
    );
    draw.test.svm.set_account(latest, pending).unwrap();
    assert_eq!(
        draw.refused(wrong.clone()),
        u32::from(RaffleError::InvalidCancelReason)
    );
    let other_reason = cancel_raffle(
        &accounts(draw.deployer.pubkey(), Some(latest)),
        CancelReason::Other,
    );
    assert_eq!(
        draw.refused(other_reason),
        u32::from(RaffleError::CancelReasonMismatch)
    );
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawing);

    let right = break_glass(&draw);
    draw.test.send(&[right], &[]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Cancelled);
}

/// The data is the reason: one byte after the discriminator. Data that
/// stops short of it doesn't read as the argument, and fails in Anchor.
#[test]
fn a_cancel_whose_data_is_not_its_reason_is_refused() {
    let mut draw = Draw::new();
    authority_pays(&mut draw);
    let instruction = cancel(&draw, None, CancelReason::Other);
    assert_eq!(instruction.data.len(), 8 + 1);
    assert_eq!(instruction.data[8], 255);
    let created = draw.raffle_account();

    let mut cut = instruction.clone();
    cut.data.truncate(8);
    assert_eq!(
        draw.refused(cut),
        u32::from(ErrorCode::InstructionDidNotDeserialize)
    );
    assert_eq!(draw.raffle_account(), created);

    draw.test.send(&[instruction], &[]);
}

/// A cancel fits a transaction with room to spare, as the authority sends
/// it and pays its fee, also behind the two instructions of a priority fee.
/// The break-glass cancel brings ORAO's request account: 32 bytes more.
#[test]
fn a_cancel_fits_a_transaction() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    draw.enter(1);
    authority_pays(&mut draw);
    draw.test.set_time(END);
    draw.requested();
    draw.test.set_time(STUCK_AT);
    let before_the_request = cancel_raffle(
        &cancel_raffle_accounts(draw.deployer.pubkey(), other, None),
        CancelReason::Other,
    );
    let stuck = break_glass(&draw);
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

    let sizes = [&before_the_request, &stuck].map(|instruction| {
        (
            size(std::slice::from_ref(instruction)),
            size(&[limit.clone(), price.clone(), instruction.clone()]),
        )
    });
    for instruction in [before_the_request, stuck] {
        draw.test.send(&[instruction], &[]);
    }

    // The figures docs/instructions.md gives.
    assert_eq!(sizes, [(280, 332), (312, 364)]);
    for figure in [
        "`cancel_raffle`'s data is 9 bytes".to_owned(),
        format!(
            "is {} bytes of the {} a transaction has, and {} with a priority fee",
            sizes[0].0,
            crate::harness::grouped(MAX_TRANSACTION_BYTES),
            sizes[0].1
        ),
        format!(
            "The break-glass cancel is {} bytes, and {} with a priority fee",
            sizes[1].0, sizes[1].1
        ),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Cancelled);
}
