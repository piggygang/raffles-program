//! `close_raffle` and `close_core_raffle` (docs/instructions.md): a raffle
//! that is over closes, with its escrow and its vault, and every lamport they
//! held goes to its creator (spec §9, E-S9). When a raffle closes: once it is
//! Settled or Cancelled, its prize is out and every entry account is closed.
//! That the lamports go to the creator and to no other account, that tokens
//! sent to the escrow after the payout are burned, that a pause holds no
//! close back (spec D13), what a close leaves behind, each way it fails, and
//! its event.
//!
//! The raffles are `draw.rs`'s, in a VM that runs ORAO's own program, and
//! entered, drawn and settled as `close.rs` does it. Their creator is the
//! config's authority, the deployer.

use {
    crate::{
        close::{
            accounts_of, cancel, claim, close, draw_it, enter, every_account, fail, raffle_of,
            reclaim, refused, refused_at, settled, three_entrants, Entrant, BACKSTOP, DRAWN_AT,
            EXPIRY, STUCK_AT,
        },
        create::{allowlist, priority_fee, rent, DAY, NONCE, NOW},
        draw::{Draw, END},
        harness::{
            cancel_raffle, cancel_raffle_accounts, close_core_raffle, close_core_raffle_accounts,
            close_raffle, close_raffle_accounts, create_raffle, create_raffle_accounts,
            custom_error, decode_event, failed_account, failed_program, grouped, terms, wire_size,
            Test, LAMPORTS_PER_SOL, MAX_TRANSACTION_BYTES, UNITS_PER_TRY,
        },
        metaplex::{
            core_collection_asset, core_owner, core_transfer, create_associated_token_account,
            freeze, give, other_token_account, plain_token, send_tokens, token, wrapped_sol,
        },
        orao::Orao,
        prize::{claim_asset, pig_raffle, reclaim_asset, token_raffle},
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::{
            instruction::{error::InstructionError, Instruction},
            program_pack::Pack,
            system_instruction, system_program,
        },
    },
    anchor_spl::{associated_token::get_associated_token_address, token::spl_token},
    raffles::{
        constants::{
            CLAIM_WINDOW_SECS, CLOSE_GRACE_SECS, VRF_REQUEST_FEE_LAMPORTS, VRF_REQUEST_SPACE,
        },
        error::RaffleError,
        events::{RaffleClosed, RaffleCreated},
        state::{CancelReason, EscrowKind, PrizeKind, Raffle, RaffleState},
    },
    raffles_client::pda,
    solana_keypair::Keypair,
    solana_message::Message,
    solana_signer::Signer,
    solana_transaction::TransactionError,
};

const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");

/// The section of docs/instructions.md for the instruction `name`: from its
/// heading to the next one. A figure of one close's has to be in its own
/// section, where the other's can't stand in for it.
fn section_of(name: &str) -> &'static str {
    INSTRUCTIONS
        .split(format!("\n### {name}\n").as_str())
        .nth(1)
        .and_then(|rest| rest.split("\n### ").next())
        .unwrap_or_else(|| panic!("docs/instructions.md has no section for {name}"))
}

/// Bytes of ORAO's request account once it is fulfilled.
const FULFILLED_SPACE: usize = 8 + orao_solana_vrf::state::RandomnessV2::FULFILLED_SIZE;

/// The rent that ORAO's answer returns to the vault: a pending request's,
/// less a fulfilled one's.
fn answer_refund(test: &Test) -> u64 {
    rent(test, usize::from(VRF_REQUEST_SPACE)) - rent(test, FULFILLED_SPACE)
}

/// The rent of a token account, the escrow's.
fn token_account_rent(test: &Test) -> u64 {
    rent(test, spl_token::state::Account::LEN)
}

/// The close of the raffle, as a client builds it for the raffle's escrow:
/// `close_raffle` for a token, with the raffle's creator and its mint, and
/// `close_core_raffle` for a Core asset, with its creator.
fn close_it(draw: &Draw) -> Instruction {
    let raffle = draw.stored();
    match raffle.escrow_kind().unwrap() {
        EscrowKind::Token => close_raffle(&close_raffle_accounts(
            draw.raffle,
            raffle.creator,
            raffle.prize_mint,
        )),
        EscrowKind::Core => {
            close_core_raffle(&close_core_raffle_accounts(draw.raffle, raffle.creator))
        }
    }
}

/// Anyone closes every entry account of `entrants` in the raffle.
fn close_entries(draw: &mut Draw, entrants: &[Entrant]) {
    let closes = every_account(draw, entrants);
    let instruction = close(draw, &closes);
    draw.test.send(&[instruction], &[]);
    assert_eq!(draw.stored().open_entry_accounts, 0);
}

/// The raffle's escrow: its associated token account for `prize_mint`.
/// Nothing is there for a Core prize.
fn escrow_of(draw: &Draw) -> Pubkey {
    pda::token_escrow(&draw.raffle, &draw.stored().prize_mint).0
}

/// Every lamport of the raffle's three accounts: the Raffle, the escrow and
/// the vault.
fn held(draw: &Draw) -> u64 {
    draw.test.lamports(&draw.raffle) + draw.test.lamports(&escrow_of(draw)) + draw.vault()
}

/// A raffle that is over: three entrants, the draw, the winner's claim, and
/// every entry account closed. Nothing stands in the way of its close. The
/// entrants, the winner second.
fn over(draw: &mut Draw) -> [Entrant; 3] {
    let entrants = settled(draw);
    close_entries(draw, &entrants);
    entrants
}

/// `over`, for a raffle whose prize is a pig of the raffle's Core collection,
/// created at `NOW` with `nonce`: `draw`'s raffle from here on. The pig.
fn core_over(draw: &mut Draw, nonce: u64) -> Pubkey {
    draw.test.set_time(NOW);
    let pig = pig_raffle(draw, nonce);
    let entrants = three_entrants(draw);
    draw_it(draw, &entrants[1].wallet);
    let instruction = claim_asset(draw, &entrants[1].wallet);
    draw.test.send(&[instruction], &[&entrants[1].wallet]);
    close_entries(draw, &entrants);
    pig
}

/// The error of a close of a raffle that isn't over.
fn not_over() -> u32 {
    u32::from(RaffleError::RaffleNotOver)
}

// What a close does.

/// Spec §9, E-S9, the issue's acceptance: once a raffle is Settled and its
/// entry accounts are closed, anyone closes it. The Raffle, the escrow and
/// the vault are gone, and every lamport they held is the creator's: the
/// rent of the first two, and what the draw left of the fee. The event names
/// the raffle and the creator. Whoever sends the close signs nothing but its
/// transaction, and pays the fee and nothing else.
#[test]
fn anyone_closes_a_settled_raffle_and_its_creator_has_every_lamport_back() {
    let mut draw = Draw::new();
    over(&mut draw);
    let raffle = draw.stored();
    let escrow = escrow_of(&draw);
    let vault = pda::vault(&draw.raffle).0;
    // The escrow is empty: the claim took everything. The vault holds the
    // fee, less what the one request that ORAO answered cost it.
    assert_eq!(draw.test.tokens(&escrow), 0);
    let lamports = [draw.raffle, escrow, vault].map(|address| draw.test.lamports(&address));
    assert_eq!(
        lamports,
        [
            rent(&draw.test, Raffle::SPACE),
            token_account_rent(&draw.test),
            draw.test.draw_fee() - Orao::fee(&draw.test) - rent(&draw.test, FULFILLED_SPACE),
        ]
    );
    let creator = draw.test.lamports(&raffle.creator);
    // A stranger sends the close, a day after the claim, and pays its fee.
    draw.test.set_time(DRAWN_AT + DAY);
    let stranger = draw.test.stranger();
    let balance = draw.test.lamports(&stranger.pubkey());
    draw.test.payer = stranger.insecure_clone();

    let sent = draw.test.send(&[close_it(&draw)], &[]);

    // One event, right under the instruction that the stranger sent.
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<RaffleClosed>(),
        RaffleClosed {
            raffle: draw.raffle,
            creator: raffle.creator,
        }
    );
    // The three are gone, and the creator has what they held.
    for address in [draw.raffle, escrow, vault] {
        assert!(draw.test.svm.get_account(&address).is_none(), "{address}");
    }
    assert_eq!(
        draw.test.lamports(&raffle.creator),
        creator + lamports.iter().sum::<u64>()
    );
    // The stranger paid its one signature's fee, and nothing else.
    assert_eq!(sent.meta.fee, 5_000);
    assert_eq!(
        draw.test.lamports(&stranger.pubkey()),
        balance - sent.meta.fee
    );
}

/// Spec E-S9, the issue's acceptance: the creator has back the escrow's rent
/// and what the draw didn't use of the fee. At today's rent and mainnet's
/// ORAO fee a creator fronts 21,479,640 lamports for a raffle of a token, as
/// the account model has it. Once the raffle is closed it has back all of it
/// but 1,846,200: ORAO's fee for the one request that ORAO answered, and the
/// rent that the request's account keeps for good. The transactions' fees
/// are the payer's here, another key.
#[test]
fn at_todays_rent_a_creator_has_back_all_but_what_its_draw_cost() {
    let mut test = Test::new();
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let mut draw = Draw::on(test);
    Orao::set_fee(&mut draw.test, VRF_REQUEST_FEE_LAMPORTS);
    let deployer = draw.deployer.insecure_clone();
    let mint = token(&mut draw.test, 6);
    give(&mut draw.test, mint, deployer.pubkey(), 1_000);
    allowlist(&mut draw.test, &deployer, PrizeKind::Mint, mint);
    let before = draw.test.lamports(&deployer.pubkey());
    let nonce = NONCE + 1;
    let accounts = create_raffle_accounts(deployer.pubkey(), nonce, mint, PrizeKind::Mint, mint);
    let terms = terms(draw.test.now());
    draw.test.send(
        &[create_raffle(&accounts, nonce, 100, &terms)],
        &[&deployer],
    );
    draw.raffle = accounts.raffle;
    assert_eq!(before - draw.test.lamports(&deployer.pubkey()), 21_479_640);
    over(&mut draw);

    draw.test.send(&[close_it(&draw)], &[]);

    let cost = before - draw.test.lamports(&deployer.pubkey());
    assert_eq!(cost, 1_846_200);
    assert_eq!(
        cost,
        VRF_REQUEST_FEE_LAMPORTS + rent(&draw.test, FULFILLED_SPACE)
    );
    for figure in ["21,479,640", "1,846,200"] {
        assert!(section_of("close_raffle").contains(figure), "{figure}");
    }
}

/// Spec §9, E-S9: every way a raffle ends lets it close, once its prize is
/// out and every entry account is closed. The winner's claim, the reclaim at
/// claim expiry, the cancel before the draw (E-A1) and the break-glass cancel
/// (E-D5), and a raffle that ended without an entry (E-D1), which is still
/// Active until its prize goes back. Each check stands in the way in turn:
/// the state, the prize, then the entry accounts. Once nothing does, the
/// close takes everything the three accounts hold to the creator.
#[test]
fn every_way_a_raffle_ends_lets_it_close_once_its_prize_and_entry_accounts_are_out() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let stranger = draw.test.stranger();

    for way in 0..5 {
        draw.test.set_time(NOW);
        draw.raffle = draw.another_raffle(NONCE + 1 + way);
        let entrants: Vec<Entrant> = if way < 4 {
            three_entrants(&mut draw).into()
        } else {
            Vec::new()
        };
        match way {
            // The winner's claim.
            0 => {
                draw_it(&mut draw, &entrants[1].wallet);
                let instruction = claim(&draw, &entrants[1].wallet);
                draw.test.send(&[instruction], &[&entrants[1].wallet]);
            }
            // Unclaimed, and returned to its creator at claim expiry.
            1 => {
                draw_it(&mut draw, &entrants[1].wallet);
                draw.test.set_time(EXPIRY);
                let instruction = reclaim(&draw, &stranger);
                draw.test.send(&[instruction], &[&stranger]);
            }
            // Cancelled at its end, before its draw.
            2 => {
                draw.test.set_time(END);
                draw.test.send(&[cancel(&draw)], &[&deployer]);
            }
            // Cancelled as stuck, seven days after its request.
            3 => {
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
            }
            // Ended without an entry: Active, and not over until its prize
            // goes back, which settles it.
            _ => {
                draw.test.set_time(END);
                let instruction = close_it(&draw);
                assert_eq!(refused(&mut draw.test, instruction), not_over());
                let instruction = reclaim(&draw, &stranger);
                draw.test.send(&[instruction], &[&stranger]);
            }
        }
        if !draw.stored().prize_out {
            assert_eq!(draw.stored().state().unwrap(), RaffleState::Cancelled);
            let instruction = close_it(&draw);
            assert_eq!(
                refused(&mut draw.test, instruction),
                u32::from(RaffleError::PrizeInEscrow),
                "{way}"
            );
            let instruction = reclaim(&draw, &stranger);
            draw.test.send(&[instruction], &[&stranger]);
        }
        if !entrants.is_empty() {
            let instruction = close_it(&draw);
            assert_eq!(
                refused(&mut draw.test, instruction),
                u32::from(RaffleError::EntryAccountsOpen),
                "{way}"
            );
            close_entries(&mut draw, &entrants);
        }
        assert!(draw.stored().state().unwrap().is_terminal(), "{way}");
        let (creator, held) = (draw.test.lamports(&deployer.pubkey()), held(&draw));

        let sent = draw.test.send(&[close_it(&draw)], &[]);

        assert_eq!(sent.event::<RaffleClosed>().raffle, draw.raffle, "{way}");
        assert!(draw.test.raffle(&draw.raffle).is_none(), "{way}");
        assert_eq!(
            draw.test.lamports(&deployer.pubkey()),
            creator + held,
            "{way}"
        );
    }
}

// When a raffle closes.

/// Spec E-S9, the issue's acceptance: a raffle that isn't over doesn't close,
/// and the close leaves every account as it was. That is a raffle that is
/// live, one that has ended and waits for its draw, one whose draw is in
/// flight, also past the break-glass delay, and one that is Drawn: through
/// its claim window and its claim expiry, and past its backstop, also once
/// its entry accounts have closed there. A raffle that ended without an entry
/// waits for its prize's return.
#[test]
fn a_raffle_that_is_not_over_does_not_close() {
    let mut draw = Draw::new();
    let entrants = three_entrants(&mut draw);
    let early = |draw: &mut Draw, now: i64| {
        draw.test.set_time(now);
        let instruction = close_it(draw);
        assert_eq!(refused(&mut draw.test, instruction), not_over(), "{now}");
    };

    // Live, then ended, and waiting for its draw.
    for now in [NOW, END - 1, END, END + DAY] {
        early(&mut draw, now);
    }
    // In flight, also past the break-glass delay: nobody cancelled it.
    draw.test.set_time(END);
    draw.requested();
    for now in [END, STUCK_AT, STUCK_AT + DAY] {
        early(&mut draw, now);
    }
    // ORAO answers at last, and the raffle is Drawn.
    let drawn_at = STUCK_AT + DAY;
    draw.test.set_time(drawn_at);
    draw.answer_drawing(3);
    let fulfill = draw.fulfill(&entrants[1].wallet);
    draw.test.send(&[fulfill], &[]);
    let expiry = drawn_at + CLAIM_WINDOW_SECS;
    let backstop = expiry + CLOSE_GRACE_SECS;
    for now in [drawn_at, expiry - 1, expiry, backstop] {
        early(&mut draw, now);
    }
    // Its entry accounts close at its backstop, and it still doesn't.
    close_entries(&mut draw, &entrants);
    for now in [backstop, backstop + 365 * DAY] {
        early(&mut draw, now);
    }
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawn);

    // Ended without an entry.
    draw.test.set_time(NOW);
    draw.raffle = draw.another_raffle(NONCE + 1);
    for now in [END, END + 365 * DAY] {
        early(&mut draw, now);
    }
}

/// Spec E-S9, E-S10: a raffle whose prize can't move never closes, and its
/// creator, not its entrants, carries that rent. The issuer froze the escrow
/// before the winner's claim: the raffle stays Drawn, its entry accounts
/// close at its backstop, and the close is refused for as long as the prize
/// is stuck. Once the issuer thaws the escrow, anyone's reclaim settles the
/// raffle, and the close goes through.
#[test]
fn a_raffle_whose_prize_cannot_move_never_closes() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.pubkey();
    // The payer is the token's issuer, which can freeze its accounts.
    let mint = plain_token(&mut draw.test, 0, 10);
    give(&mut draw.test, mint, deployer, 1);
    raffle_of(&mut draw, NONCE + 1, mint);
    let entrants = three_entrants(&mut draw);
    draw_it(&mut draw, &entrants[1].wallet);
    let escrow = escrow_of(&draw);
    freeze(&mut draw.test, mint, escrow);
    draw.test.set_time(BACKSTOP);
    close_entries(&mut draw, &entrants);

    for now in [BACKSTOP, BACKSTOP + 365 * DAY] {
        draw.test.set_time(now);
        let instruction = close_it(&draw);
        assert_eq!(refused(&mut draw.test, instruction), not_over(), "{now}");
    }

    let thaw = spl_token::instruction::thaw_account(
        &spl_token::ID,
        &escrow,
        &mint,
        &draw.test.payer.pubkey(),
        &[],
    )
    .unwrap();
    draw.test.send(&[thaw], &[]);
    let stranger = draw.test.stranger();
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    draw.test.send(&[close_it(&draw)], &[]);
    assert!(draw.test.raffle(&draw.raffle).is_none());
    assert!(draw.test.svm.get_account(&escrow).is_none());
}

/// Spec §10, D13, the issue's acceptance: a pause holds no rent back. While
/// the program is paused, a raffle of a token and one of a Core asset close.
#[test]
fn a_pause_holds_no_close_back() {
    let mut draw = Draw::new();
    over(&mut draw);
    let token_raffle = draw.raffle;
    core_over(&mut draw, NONCE + 1);
    let core_raffle = draw.raffle;

    draw.pause(true);
    assert!(draw.test.config().paused);
    for raffle in [token_raffle, core_raffle] {
        draw.raffle = raffle;
        let sent = draw.test.send(&[close_it(&draw)], &[]);
        assert_eq!(sent.event::<RaffleClosed>().raffle, raffle);
        assert!(draw.test.raffle(&raffle).is_none());
    }
}

// What the escrow and the vault hold.

/// Decided in PIG-153 (docs/instructions.md, section 8): tokens that
/// somebody sends the escrow after the prize has left it are burned, and the
/// escrow closes. Otherwise one base unit would hold the close back for good:
/// the Token program closes no account that holds tokens. The mint's supply
/// shrinks by what was burned, no token account gains any, and the creator
/// has every lamport, as for an empty escrow.
#[test]
fn tokens_sent_to_the_escrow_after_the_payout_are_burned() {
    let mut draw = Draw::new();
    over(&mut draw);
    let raffle = draw.stored();
    let mint = raffle.prize_mint;
    let escrow = escrow_of(&draw);
    send_tokens(&mut draw.test, mint, escrow, 7);
    assert_eq!(draw.test.tokens(&escrow), 7);
    let supply = crate::metaplex::mint(&draw.test, &mint).supply;
    let creators = get_associated_token_address(&raffle.creator, &mint);
    let creator_tokens = draw.test.tokens(&creators);
    let (creator, held) = (draw.test.lamports(&raffle.creator), held(&draw));

    let sent = draw.test.send(&[close_it(&draw)], &[]);

    assert_eq!(sent.event::<RaffleClosed>().raffle, draw.raffle);
    assert!(draw.test.svm.get_account(&escrow).is_none());
    assert_eq!(crate::metaplex::mint(&draw.test, &mint).supply, supply - 7);
    assert_eq!(draw.test.tokens(&creators), creator_tokens);
    assert_eq!(draw.test.lamports(&raffle.creator), creator + held);
}

/// A wrapped SOL escrow's tokens are lamports, which its close pays to the
/// creator with its rent: nothing is burned. Half a SOL that somebody sent the
/// escrow after the reclaim, and had the Token program sync, goes to the
/// creator as lamports, and the creator's wrapped SOL stays as it was.
#[test]
fn a_wrapped_sol_escrow_closes_with_what_was_sent_to_it() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.pubkey();
    let sol = wrapped_sol(&mut draw.test, deployer, LAMPORTS_PER_SOL);
    token_raffle(&mut draw, NONCE + 1, sol, LAMPORTS_PER_SOL);
    draw.test.set_time(END);
    let stranger = draw.test.stranger();
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    let escrow = escrow_of(&draw);
    let payer = draw.test.payer.pubkey();
    draw.test.send(
        &[
            system_instruction::transfer(&payer, &escrow, LAMPORTS_PER_SOL / 2),
            spl_token::instruction::sync_native(&spl_token::ID, &escrow).unwrap(),
        ],
        &[],
    );
    assert_eq!(draw.test.tokens(&escrow), LAMPORTS_PER_SOL / 2);
    assert_eq!(
        draw.test.lamports(&escrow),
        token_account_rent(&draw.test) + LAMPORTS_PER_SOL / 2
    );
    let deployers = get_associated_token_address(&deployer, &sol);
    let wrapped = draw.test.tokens(&deployers);
    let (creator, held) = (draw.test.lamports(&deployer), held(&draw));

    draw.test.send(&[close_it(&draw)], &[]);

    assert!(draw.test.svm.get_account(&escrow).is_none());
    assert_eq!(draw.test.lamports(&deployer), creator + held);
    assert_eq!(draw.test.tokens(&deployers), wrapped);
}

/// Spec E-S10: the issuer can freeze the escrow after the payout too. An
/// escrow that is frozen and empty closes all the same: the Token program
/// closes a frozen account that holds nothing. One that holds tokens that
/// somebody sent it doesn't, since a frozen account's tokens can't be
/// burned: the close fails with the Token program's error 17, and leaves
/// everything as it was, until the issuer thaws the escrow.
#[test]
fn a_frozen_escrow_holds_the_close_back_only_while_it_holds_tokens() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.pubkey();
    let mint = plain_token(&mut draw.test, 0, 10);
    give(&mut draw.test, mint, deployer, 2);
    let stranger = draw.test.stranger();

    for (nonce, sent) in [(NONCE + 1, 0), (NONCE + 2, 3)] {
        draw.test.set_time(NOW);
        token_raffle(&mut draw, nonce, mint, 1);
        draw.test.set_time(END);
        let instruction = reclaim(&draw, &stranger);
        draw.test.send(&[instruction], &[&stranger]);
        let escrow = escrow_of(&draw);
        if sent > 0 {
            send_tokens(&mut draw.test, mint, escrow, sent);
        }
        freeze(&mut draw.test, mint, escrow);
        if sent > 0 {
            let instruction = close_it(&draw);
            let failed = fail(&mut draw.test, instruction);
            assert_eq!(failed_program(&failed), spl_token::ID);
            assert_eq!(custom_error(&failed), 17);
            let thaw = spl_token::instruction::thaw_account(
                &spl_token::ID,
                &escrow,
                &mint,
                &draw.test.payer.pubkey(),
                &[],
            )
            .unwrap();
            draw.test.send(&[thaw], &[]);
        }
        let supply = crate::metaplex::mint(&draw.test, &mint).supply;

        draw.test.send(&[close_it(&draw)], &[]);

        assert!(draw.test.svm.get_account(&escrow).is_none(), "{sent}");
        assert_eq!(
            crate::metaplex::mint(&draw.test, &mint).supply,
            supply - sent
        );
    }
}

/// Everything the three accounts hold goes to the creator, also what nobody
/// counted on: the rent that ORAO's late answer to a replaced request
/// returned to the vault, and lamports that somebody sent to the vault, the
/// Raffle and the escrow. The vault holds the fee less what each of the two
/// requests cost, ORAO's fee and the rent that its account keeps.
#[test]
fn everything_the_raffles_accounts_hold_goes_to_the_creator() {
    let mut draw = Draw::new();
    let entrants = three_entrants(&mut draw);
    draw.test.set_time(END);
    let replaced = draw.requested();
    draw.wait_for_the_retry();
    draw.ask_again();
    // ORAO answers the replaced request late, then the latest one.
    let vault = draw.vault();
    draw.orao.fulfill_by_quorum(&mut draw.test, &replaced);
    assert_eq!(draw.vault() - vault, answer_refund(&draw.test));
    draw.test.set_time(DRAWN_AT);
    draw.answer_drawing(3);
    let fulfill = draw.fulfill(&entrants[1].wallet);
    draw.test.send(&[fulfill], &[]);
    let instruction = claim(&draw, &entrants[1].wallet);
    draw.test.send(&[instruction], &[&entrants[1].wallet]);
    close_entries(&mut draw, &entrants);
    let spent = 2 * (Orao::fee(&draw.test) + rent(&draw.test, FULFILLED_SPACE));
    assert_eq!(draw.vault(), draw.test.draw_fee() - spent);
    // Lamports to each of the three, past any program.
    let raffle = draw.stored();
    let payer = draw.test.payer.pubkey();
    let gifts = [
        (pda::vault(&draw.raffle).0, 1_000_000),
        (draw.raffle, 2_000_000),
        (escrow_of(&draw), 3_000_000),
    ];
    let transfers: Vec<Instruction> = gifts
        .iter()
        .map(|&(to, lamports)| system_instruction::transfer(&payer, &to, lamports))
        .collect();
    draw.test.send(&transfers, &[]);
    let held = held(&draw);
    assert_eq!(
        held,
        rent(&draw.test, Raffle::SPACE) + token_account_rent(&draw.test) + draw.test.draw_fee()
            - spent
            + 6_000_000
    );
    let creator = draw.test.lamports(&raffle.creator);

    draw.test.send(&[close_it(&draw)], &[]);

    assert_eq!(draw.test.lamports(&raffle.creator), creator + held);
}

/// Decided in PIG-153 (docs/instructions.md, section 8): nothing returns the
/// rent of an answer that ORAO gives after the close. A raffle cancelled as
/// stuck closes while ORAO still has its request. When ORAO answers it after
/// all, the rent that the answer frees lands at the vault's address, which
/// no raffle has: a plain account of the system program's. The creator has
/// it back only with another raffle at the same nonce, whose vault holds it
/// on top of its fee, and whose close returns both.
#[test]
fn an_answer_after_the_close_returns_its_rent_to_the_vaults_address() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let entrant = enter(&mut draw, 1);
    draw.test.set_time(END);
    let seed = draw.requested();
    draw.test.set_time(STUCK_AT);
    let stuck = cancel_raffle(
        &cancel_raffle_accounts(deployer.pubkey(), draw.raffle, Some(draw.request_account())),
        CancelReason::DrawStuck,
    );
    draw.test.send(&[stuck], &[&deployer]);
    let stranger = draw.test.stranger();
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    close_entries(&mut draw, std::slice::from_ref(&entrant));
    let mint = draw.stored().prize_mint;
    draw.test.send(&[close_it(&draw)], &[]);
    let vault = pda::vault(&draw.raffle).0;
    assert!(draw.test.svm.get_account(&vault).is_none());

    // ORAO answers after all.
    draw.orao.fulfill_by_quorum(&mut draw.test, &seed);

    let refund = answer_refund(&draw.test);
    let account = draw.test.svm.get_account(&vault).unwrap();
    assert_eq!(
        (account.lamports, account.owner, account.data.len()),
        (refund, system_program::ID, 0)
    );
    assert!(draw.test.raffle(&draw.raffle).is_none());

    // The same creator and nonce: the next raffle's vault holds the refund
    // on top of the fee, and its close returns both.
    let accounts = create_raffle_accounts(deployer.pubkey(), NONCE, mint, PrizeKind::Mint, mint);
    assert_eq!(accounts.raffle, draw.raffle);
    let terms = terms(draw.test.now());
    draw.test.send(
        &[create_raffle(&accounts, NONCE, 100, &terms)],
        &[&deployer],
    );
    assert_eq!(draw.vault(), draw.test.draw_fee() + refund);
    draw.test.set_time(terms.end_ts);
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    let (creator, held) = (draw.test.lamports(&deployer.pubkey()), held(&draw));
    draw.test.send(&[close_it(&draw)], &[]);
    assert_eq!(draw.test.lamports(&deployer.pubkey()), creator + held);
    assert!(draw.test.svm.get_account(&vault).is_none());
}

// What a close leaves.

/// A raffle closes once. A second close finds nothing at the raffle's
/// address: Anchor's `AccountNotInitialized`, naming `raffle`. In the
/// transaction of the first, it fails the whole transaction, which leaves
/// everything as it was. After it, the same.
#[test]
fn a_raffle_closes_once() {
    let mut draw = Draw::new();
    over(&mut draw);
    let instruction = close_it(&draw);
    let before = accounts_of(&draw.test, &instruction);

    let failed = draw
        .test
        .try_send(&[instruction.clone(), instruction.clone()], &[])
        .unwrap_err();
    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::AccountNotInitialized)
    );
    assert_eq!(failed_account(&failed).as_deref(), Some("raffle"));
    assert_eq!(accounts_of(&draw.test, &instruction), before);

    draw.test.send(std::slice::from_ref(&instruction), &[]);
    assert_eq!(
        refused_at(&mut draw.test, instruction, "raffle"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
}

/// Docs/events.md, section 5: once a raffle closes, its address is free. Its
/// creator creates another raffle there with the same nonce, also in the
/// close's own transaction, which emits the close's event and then the
/// create's. Nothing of the first raffle is left: the second is Active,
/// with nothing entered or requested, its vault holds its own fee and its
/// escrow its own prize. The creator had the first raffle's lamports back,
/// and paid the second's rent and fee.
#[test]
fn a_raffles_address_is_free_again_once_it_closes() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    over(&mut draw);
    let mint = draw.stored().prize_mint;
    let accounts = create_raffle_accounts(deployer.pubkey(), NONCE, mint, PrizeKind::Mint, mint);
    assert_eq!(accounts.raffle, draw.raffle);
    let terms = terms(draw.test.now());
    let (creator, held) = (draw.test.lamports(&deployer.pubkey()), held(&draw));

    let sent = draw.test.send(
        &[
            close_it(&draw),
            create_raffle(&accounts, NONCE, 100, &terms),
        ],
        &[&deployer],
    );

    let events = sent.events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        decode_event::<RaffleClosed>(&events[0].data).raffle,
        draw.raffle
    );
    assert_eq!(
        decode_event::<RaffleCreated>(&events[1].data).raffle,
        draw.raffle
    );
    let second = draw.stored();
    assert_eq!(
        (
            second.state().unwrap(),
            second.total_entries,
            second.open_entry_accounts,
            second.vrf_requests,
            second.prize_out,
        ),
        (RaffleState::Active, 0, 0, 0, false)
    );
    assert_eq!(draw.vault(), draw.test.draw_fee());
    assert_eq!(draw.test.tokens(&escrow_of(&draw)), 100);
    let paid =
        rent(&draw.test, Raffle::SPACE) + token_account_rent(&draw.test) + draw.test.draw_fee();
    assert_eq!(
        draw.test.lamports(&deployer.pubkey()),
        creator + held - paid
    );
}

// A raffle of a Core asset.

/// Spec D22, E-S9: a raffle of a Core asset closes with `close_core_raffle`,
/// once its winner has the asset and its entry accounts are closed. It has no
/// escrow account: the Raffle and its vault are gone, and the creator has
/// every lamport of both. The asset stays the winner's. Whoever sends the
/// close pays its fee and nothing else.
#[test]
fn anyone_closes_a_settled_core_raffle_and_its_creator_has_every_lamport_back() {
    let mut draw = Draw::new();
    let pig = core_over(&mut draw, NONCE + 1);
    let raffle = draw.stored();
    let winner = raffle.winner;
    let vault = pda::vault(&draw.raffle).0;
    let lamports = [draw.raffle, vault].map(|address| draw.test.lamports(&address));
    assert_eq!(lamports[0], rent(&draw.test, Raffle::SPACE));
    let creator = draw.test.lamports(&raffle.creator);
    let stranger = draw.test.stranger();
    let balance = draw.test.lamports(&stranger.pubkey());
    draw.test.payer = stranger.insecure_clone();

    let sent = draw.test.send(&[close_it(&draw)], &[]);

    assert_eq!(sent.events()[0].stack_height, 2);
    assert_eq!(
        sent.event::<RaffleClosed>(),
        RaffleClosed {
            raffle: draw.raffle,
            creator: raffle.creator,
        }
    );
    for address in [draw.raffle, vault] {
        assert!(draw.test.svm.get_account(&address).is_none(), "{address}");
    }
    assert_eq!(
        draw.test.lamports(&raffle.creator),
        creator + lamports.iter().sum::<u64>()
    );
    assert_eq!(core_owner(&draw.test, &pig), winner);
    assert_eq!(
        draw.test.lamports(&stranger.pubkey()),
        balance - sent.meta.fee
    );
}

/// Prize escrow §6 and §7: a cancelled raffle of a Core asset doesn't close
/// while it owns the asset, which only the Raffle can sign out: a close would
/// lose it for good. Once anyone has returned the asset to the creator, the
/// raffle closes, and the asset stays the creator's.
#[test]
fn a_cancelled_core_raffle_closes_only_once_its_asset_is_back() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let pig = pig_raffle(&mut draw, NONCE + 1);
    draw.test.send(&[cancel(&draw)], &[&deployer]);

    let instruction = close_it(&draw);
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(RaffleError::PrizeInEscrow)
    );
    assert_eq!(core_owner(&draw.test, &pig), draw.raffle);

    let stranger = draw.test.stranger();
    let instruction = reclaim_asset(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    draw.test.send(&[close_it(&draw)], &[]);
    assert!(draw.test.raffle(&draw.raffle).is_none());
    assert_eq!(core_owner(&draw.test, &pig), deployer.pubkey());
}

/// Docs/instructions.md, section 8: the close takes nothing of the Raffle's
/// but the raffle's own accounts. A pig that somebody sent a raffle of a Core
/// asset, and a token account of another mint that somebody made for a
/// raffle of a token, stay where they are, owned by the Raffle's address, as
/// they were while the raffle existed: the program signs the prize out, and
/// nothing else.
#[test]
fn what_is_not_the_raffles_own_stays_at_its_address() {
    let mut draw = Draw::new();
    over(&mut draw);
    let token_raffle = draw.raffle;
    let other = token(&mut draw.test, 6);
    let create = create_associated_token_account(&draw.test, &other, &token_raffle);
    draw.test.send(&[create], &[]);
    let account = get_associated_token_address(&token_raffle, &other);
    send_tokens(&mut draw.test, other, account, 5);
    draw.test.send(&[close_it(&draw)], &[]);
    let held = draw.test.token_account(&account).unwrap();
    assert_eq!((held.owner, held.amount), (token_raffle, 5));

    core_over(&mut draw, NONCE + 1);
    let deployer = draw.deployer.pubkey();
    let gift = core_collection_asset(&mut draw.test, draw.collection, deployer);
    let transfer = core_transfer(&draw.test, gift, draw.collection, deployer, draw.raffle);
    let signer = draw.deployer.insecure_clone();
    draw.test.send(&[transfer], &[&signer]);
    draw.test.send(&[close_it(&draw)], &[]);
    assert!(draw.test.raffle(&draw.raffle).is_none());
    assert_eq!(core_owner(&draw.test, &gift), draw.raffle);
}

/// Each close takes the raffles of its own escrow. `close_core_raffle`
/// refuses a raffle of a token with `EscrowKindMismatch`: it would leave the
/// token escrow and its rent behind for good. `close_raffle` fails on a
/// raffle of a Core asset before that, in Anchor: the account at the raffle's
/// `prize_mint` is an asset, which no mint is. Each closes its own.
#[test]
fn each_close_takes_the_raffles_of_its_own_escrow() {
    let mut draw = Draw::new();
    over(&mut draw);
    let token_raffle = draw.raffle;
    let creator = draw.deployer.pubkey();
    let pig = core_over(&mut draw, NONCE + 1);
    let core_raffle = draw.raffle;

    let instruction = close_core_raffle(&close_core_raffle_accounts(token_raffle, creator));
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(RaffleError::EscrowKindMismatch)
    );
    let instruction = close_raffle(&close_raffle_accounts(core_raffle, creator, pig));
    assert_eq!(
        refused_at(&mut draw.test, instruction, "prize_mint"),
        u32::from(ErrorCode::AccountOwnedByWrongProgram)
    );

    for raffle in [token_raffle, core_raffle] {
        draw.raffle = raffle;
        draw.test.send(&[close_it(&draw)], &[]);
        assert!(draw.test.raffle(&raffle).is_none());
    }
}

// Where the lamports go, and which accounts a close takes.

/// Spec E-S9: the lamports go to the raffle's creator, and to no other
/// account. A close that names another account in the creator's place is
/// refused with Anchor's `ConstraintAddress`, naming `creator`, and moves
/// nothing, for either close: the stranger that sends it, the winner, the
/// raffle itself, its vault, and an address with nothing at it. With the
/// creator in its place the same close goes through.
#[test]
fn the_lamports_go_to_the_creator_and_to_no_other() {
    let mut draw = Draw::new();
    let entrants = over(&mut draw);
    let token_raffle = draw.raffle;
    core_over(&mut draw, NONCE + 1);
    let core_raffle = draw.raffle;
    let stranger = draw.test.stranger();
    draw.test.payer = stranger.insecure_clone();

    for raffle in [token_raffle, core_raffle] {
        draw.raffle = raffle;
        let instruction = close_it(&draw);
        for other in [
            stranger.pubkey(),
            entrants[1].key(),
            raffle,
            pda::vault(&raffle).0,
            Keypair::new().pubkey(),
        ] {
            let mut wrong = instruction.clone();
            wrong.accounts[1].pubkey = other;
            assert_eq!(
                refused_at(&mut draw.test, wrong, "creator"),
                u32::from(ErrorCode::ConstraintAddress),
                "{raffle}: {other}"
            );
        }
        draw.test.send(&[instruction], &[]);
    }
}

/// The places of `close_raffle`'s accounts, as section 3 of the document has
/// them.
const RAFFLE: usize = 0;
const CREATOR: usize = 1;
const VAULT: usize = 2;
const PRIZE_MINT: usize = 3;
const ESCROW: usize = 4;
const TOKEN_PROGRAM: usize = 5;
const SYSTEM_PROGRAM: usize = 6;
const EVENT_AUTHORITY: usize = 7;
const PROGRAM: usize = 8;

/// The places of `close_core_raffle`'s, where they differ.
const CORE_SYSTEM_PROGRAM: usize = 3;
const CORE_EVENT_AUTHORITY: usize = 4;
const CORE_PROGRAM: usize = 5;

/// A copy of the account at `address`, at an address of its own.
fn copy_of(test: &mut Test, address: &Pubkey) -> Pubkey {
    let copy = Keypair::new().pubkey();
    let account = test.svm.get_account(address).unwrap();
    test.svm.set_account(copy, account).unwrap();
    copy
}

/// Another account in the place of one of `close_raffle`'s own fails in
/// Anchor, with the error for that account by its name, and moves nothing:
/// the raffle has to be one of the program's raffles, at the address of its
/// own creator and nonce; the vault the raffle's own; the mint the raffle's
/// `prize_mint`; the escrow the Raffle's associated token account for it;
/// each of them, and the creator, passed as writable; and each program the
/// one its row names. Without the program among its accounts the close can't
/// emit, and fails in the runtime.
#[test]
fn another_account_in_the_place_of_one_of_close_raffles_own_is_refused() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    over(&mut draw);
    let raffle = draw.raffle;
    let stored = draw.stored();
    let mint = stored.prize_mint;
    let instruction = close_it(&draw);
    let copy = copy_of(&mut draw.test, &raffle);
    // The creator's own token account for the prize, and a token account of
    // the Raffle's for it that isn't the associated one.
    let creators = get_associated_token_address(&stored.creator, &mint);
    let not_associated = other_token_account(&mut draw.test, mint, raffle);
    let other_mint = draw.test.raffle(&other).unwrap().prize_mint;

    let with = |place: usize, address: Pubkey| {
        let mut wrong = instruction.clone();
        wrong.accounts[place].pubkey = address;
        wrong
    };
    let read_only = |place: usize| {
        let mut wrong = instruction.clone();
        wrong.accounts[place].is_writable = false;
        wrong
    };
    for (wrong, account, error) in [
        (
            with(RAFFLE, pda::config().0),
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            with(RAFFLE, pda::vault(&raffle).0),
            "raffle",
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (
            with(RAFFLE, Keypair::new().pubkey()),
            "raffle",
            ErrorCode::AccountNotInitialized,
        ),
        (with(RAFFLE, copy), "raffle", ErrorCode::ConstraintSeeds),
        (read_only(RAFFLE), "raffle", ErrorCode::ConstraintMut),
        (read_only(CREATOR), "creator", ErrorCode::ConstraintMut),
        (
            with(VAULT, pda::vault(&other).0),
            "vault",
            ErrorCode::ConstraintSeeds,
        ),
        (
            with(VAULT, creators),
            "vault",
            ErrorCode::AccountNotSystemOwned,
        ),
        (read_only(VAULT), "vault", ErrorCode::ConstraintMut),
        (
            with(PRIZE_MINT, other_mint),
            "prize_mint",
            ErrorCode::ConstraintAddress,
        ),
        (
            read_only(PRIZE_MINT),
            "prize_mint",
            ErrorCode::ConstraintMut,
        ),
        (
            with(ESCROW, creators),
            "escrow",
            ErrorCode::ConstraintTokenOwner,
        ),
        (
            with(ESCROW, not_associated),
            "escrow",
            ErrorCode::ConstraintAssociated,
        ),
        (
            with(ESCROW, Keypair::new().pubkey()),
            "escrow",
            ErrorCode::AccountNotInitialized,
        ),
        (read_only(ESCROW), "escrow", ErrorCode::ConstraintMut),
        (
            with(TOKEN_PROGRAM, mpl_core::ID),
            "token_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            with(SYSTEM_PROGRAM, spl_token::ID),
            "system_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            with(EVENT_AUTHORITY, raffle),
            "event_authority",
            ErrorCode::ConstraintAddress,
        ),
    ] {
        assert_eq!(
            refused_at(&mut draw.test, wrong, account),
            u32::from(error),
            "{account}"
        );
    }
    assert_eq!(
        fail(&mut draw.test, with(PROGRAM, mpl_core::ID)).err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );

    draw.test.send(&[instruction], &[]);
}

/// The same for `close_core_raffle`'s own: the raffle, the vault and the
/// creator, each where its row puts it and writable, and the programs.
#[test]
fn another_account_in_the_place_of_one_of_close_core_raffles_own_is_refused() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    core_over(&mut draw, NONCE + 2);
    let raffle = draw.raffle;
    let instruction = close_it(&draw);
    let copy = copy_of(&mut draw.test, &raffle);

    let with = |place: usize, address: Pubkey| {
        let mut wrong = instruction.clone();
        wrong.accounts[place].pubkey = address;
        wrong
    };
    let read_only = |place: usize| {
        let mut wrong = instruction.clone();
        wrong.accounts[place].is_writable = false;
        wrong
    };
    for (wrong, account, error) in [
        (
            with(RAFFLE, pda::config().0),
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            with(RAFFLE, Keypair::new().pubkey()),
            "raffle",
            ErrorCode::AccountNotInitialized,
        ),
        (with(RAFFLE, copy), "raffle", ErrorCode::ConstraintSeeds),
        (read_only(RAFFLE), "raffle", ErrorCode::ConstraintMut),
        (read_only(CREATOR), "creator", ErrorCode::ConstraintMut),
        (
            with(VAULT, pda::vault(&other).0),
            "vault",
            ErrorCode::ConstraintSeeds,
        ),
        (read_only(VAULT), "vault", ErrorCode::ConstraintMut),
        (
            with(CORE_SYSTEM_PROGRAM, spl_token::ID),
            "system_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            with(CORE_EVENT_AUTHORITY, raffle),
            "event_authority",
            ErrorCode::ConstraintAddress,
        ),
    ] {
        assert_eq!(
            refused_at(&mut draw.test, wrong, account),
            u32::from(error),
            "{account}"
        );
    }
    assert_eq!(
        fail(&mut draw.test, with(CORE_PROGRAM, mpl_core::ID)).err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );

    draw.test.send(&[instruction], &[]);
}

/// docs/instructions.md, section 3: a close with several things wrong gets
/// the error of the first, in the documented order. Anchor's checks of the
/// accounts, the raffle's, the creator's, the vault's, the mint's and the
/// escrow's, then the program's own: the escrow kind, the state, the prize
/// and the entry accounts, and then the Token program's, which refuses to
/// burn what a frozen escrow holds.
#[test]
fn a_closes_checks_come_in_the_documented_order() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let deployer = draw.deployer.pubkey();
    // The payer is the token's issuer, which can freeze its accounts.
    let mint = plain_token(&mut draw.test, 0, 10);
    give(&mut draw.test, mint, deployer, 1);
    raffle_of(&mut draw, NONCE + 2, mint);
    let entrants = three_entrants(&mut draw);
    let raffle = draw.raffle;
    let escrow = escrow_of(&draw);
    let instruction = close_it(&draw);
    let creators = get_associated_token_address(&deployer, &mint);
    let other_mint = draw.test.raffle(&other).unwrap().prize_mint;
    // Each account in a wrong place in turn, from the first.
    let wrong = |places: &[(usize, Pubkey)], read_only: &[usize]| {
        let mut wrong = instruction.clone();
        for &(place, address) in places {
            wrong.accounts[place].pubkey = address;
        }
        for &place in read_only {
            wrong.accounts[place].is_writable = false;
        }
        wrong
    };
    let everything = [
        (VAULT, creators),
        (PRIZE_MINT, pda::config().0),
        (ESCROW, Keypair::new().pubkey()),
    ];
    for (instruction, account, error) in [
        (
            wrong(&[(RAFFLE, pda::config().0)], &[]),
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            wrong(&everything, &[RAFFLE]),
            "vault",
            ErrorCode::AccountNotSystemOwned,
        ),
        (
            wrong(&everything[1..], &[RAFFLE]),
            "prize_mint",
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (
            wrong(&everything[2..], &[RAFFLE]),
            "escrow",
            ErrorCode::AccountNotInitialized,
        ),
        (
            wrong(&[(ESCROW, creators)], &[RAFFLE, CREATOR]),
            "raffle",
            ErrorCode::ConstraintMut,
        ),
        (
            wrong(&[(CREATOR, raffle), (VAULT, pda::vault(&other).0)], &[]),
            "creator",
            ErrorCode::ConstraintAddress,
        ),
        (
            wrong(
                &[(VAULT, pda::vault(&other).0), (PRIZE_MINT, other_mint)],
                &[],
            ),
            "vault",
            ErrorCode::ConstraintSeeds,
        ),
        (
            wrong(&[(PRIZE_MINT, other_mint), (ESCROW, creators)], &[]),
            "prize_mint",
            ErrorCode::ConstraintAddress,
        ),
        (
            wrong(&[(ESCROW, creators)], &[]),
            "escrow",
            ErrorCode::ConstraintTokenOwner,
        ),
    ] {
        assert_eq!(
            refused_at(&mut draw.test, instruction, account),
            u32::from(error),
            "{account}"
        );
    }

    // The program's own: a raffle written as a Core asset's, which no create
    // writes with a mint, that is live, with its prize in escrow and twelve
    // entry accounts open.
    draw.edit_raffle(|raffle| raffle.escrow_kind = EscrowKind::Core.into());
    let instruction = close_it_as_a_token(&draw);
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(RaffleError::EscrowKindMismatch)
    );
    draw.edit_raffle(|raffle| raffle.escrow_kind = EscrowKind::Token.into());
    let instruction = close_it(&draw);
    assert_eq!(refused(&mut draw.test, instruction), not_over());
    let deployer = draw.deployer.insecure_clone();
    draw.test.send(&[cancel(&draw)], &[&deployer]);
    let instruction = close_it(&draw);
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(RaffleError::PrizeInEscrow)
    );
    let stranger = draw.test.stranger();
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    let instruction = close_it(&draw);
    assert_eq!(
        refused(&mut draw.test, instruction),
        u32::from(RaffleError::EntryAccountsOpen)
    );
    close_entries(&mut draw, &entrants);
    // Then the Token program's: a frozen escrow that holds tokens.
    send_tokens(&mut draw.test, mint, escrow, 1);
    freeze(&mut draw.test, mint, escrow);
    let instruction = close_it(&draw);
    let failed = fail(&mut draw.test, instruction);
    assert_eq!(
        (failed_program(&failed), custom_error(&failed)),
        (spl_token::ID, 17)
    );
}

/// `close_raffle` of the raffle, whatever its escrow kind says: what a client
/// builds for a raffle of a token.
fn close_it_as_a_token(draw: &Draw) -> Instruction {
    let raffle = draw.stored();
    close_raffle(&close_raffle_accounts(
        draw.raffle,
        raffle.creator,
        raffle.prize_mint,
    ))
}

// What a close costs.

/// What each close has to stay under with its address found at the first
/// try: well above what the tests see. An instruction has 200,000 units by
/// default.
const FOUND_AT_ONCE_BAR: u64 = 50_000;

/// Each close fits a transaction with room to spare, as anyone sends it and
/// pays its fee, also behind the two instructions of a priority fee, and the
/// compute an instruction has by default.
///
/// `close_raffle` searches for the escrow's address once: 1,500 units for
/// each further try (`UNITS_PER_TRY`), which differ from one raffle and one
/// prize to the next. So the test takes them out by the escrow's bump before
/// it compares anything. It measures a close that burns nothing, and one that
/// burns what somebody sent the escrow. `close_core_raffle` searches for
/// nothing.
#[test]
fn each_close_fits_a_transaction_and_the_default_compute_budget() {
    let [limit, price] = priority_fee(200_000, 1_000);
    let size = |test: &Test, instructions: &[Instruction]| {
        let message = Message::new_with_blockhash(
            instructions,
            Some(&test.payer.pubkey()),
            &test.svm.latest_blockhash(),
        );
        wire_size(&message)
    };
    // The close's size alone and behind a priority fee, and the compute it
    // used, sent with that fee: a stranger sends it.
    let measure = |draw: &mut Draw| {
        let stranger = draw.test.stranger();
        draw.test.payer = stranger;
        let instruction = close_it(draw);
        let sizes = (
            instruction.data.len(),
            size(&draw.test, std::slice::from_ref(&instruction)),
            size(
                &draw.test,
                &[limit.clone(), price.clone(), instruction.clone()],
            ),
        );
        let sent = draw
            .test
            .send(&[limit.clone(), price.clone(), instruction], &[]);
        (sizes, sent.meta.compute_units_consumed)
    };
    // The further tries of the escrow's address.
    let tries = |draw: &Draw| {
        let (_, bump) = pda::token_escrow(&draw.raffle, &draw.stored().prize_mint);
        u64::from(u8::MAX - bump)
    };

    let mut draw = Draw::new();
    over(&mut draw);
    let further = tries(&draw);
    let (token_sizes, units) = measure(&mut draw);
    let token_units = units - UNITS_PER_TRY * further;
    // One that burns what somebody sent.
    let mut draw = Draw::new();
    over(&mut draw);
    let mint = draw.stored().prize_mint;
    let escrow = escrow_of(&draw);
    send_tokens(&mut draw.test, mint, escrow, 7);
    let further = tries(&draw);
    let (burn_sizes, units) = measure(&mut draw);
    let burn_units = units - UNITS_PER_TRY * further;
    assert_eq!(burn_sizes, token_sizes);
    // A Core asset's.
    let mut draw = Draw::new();
    core_over(&mut draw, NONCE + 1);
    let (core_sizes, core_units) = measure(&mut draw);

    println!(
        "close_raffle {token_sizes:?} {token_units} units, {burn_units} when it burns; \
         close_core_raffle {core_sizes:?} {core_units} units; found at once"
    );
    let about = |units: u64| grouped(usize::try_from((units + 50) / 100 * 100).unwrap());
    for (name, sizes, units) in [
        ("close_raffle", token_sizes, token_units),
        ("close_core_raffle", core_sizes, core_units),
    ] {
        assert!(units < FOUND_AT_ONCE_BAR, "{name}: {units}");
        for figure in [
            format!("`{name}`'s data is {} bytes", sizes.0),
            format!(
                "{} bytes of the {} a transaction has, and {} with a priority fee",
                sizes.1,
                grouped(MAX_TRANSACTION_BYTES),
                sizes.2
            ),
            format!("about {} compute units", about(units)),
        ] {
            assert!(section_of(name).contains(&figure), "{name}: {figure}");
        }
    }
    assert!(burn_units < FOUND_AT_ONCE_BAR, "{burn_units}");
    let figure = format!("about {} when it burns", about(burn_units));
    assert!(section_of("close_raffle").contains(&figure), "{figure}");
    let spare = (200_000 - FOUND_AT_ONCE_BAR) / UNITS_PER_TRY;
    assert_eq!(spare, 100);
    let figure = format!("room for {spare} further tries");
    assert!(section_of("close_raffle").contains(&figure), "{figure}");
}
