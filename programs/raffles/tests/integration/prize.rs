//! `claim_prize`, `claim_core_prize`, `reclaim_prize` and
//! `reclaim_core_prize` (docs/instructions.md): the prize's way out of
//! escrow (spec §9). The winner's claim within the claim window, and the
//! return to the creator that anyone can ask for, of a token and of a Core
//! asset. What each writes and moves, each way it fails, and the events.
//!
//! The raffles are `draw.rs`'s, in a VM that runs ORAO's own program, whose
//! answers the tests give with keys of their own (`orao.rs`). Their creator
//! is the config's authority, the deployer, unless a test makes a partner's.

use {
    crate::{
        create::{allowlist, partner, priority_fee, rent, stored, DAY, NONCE, NOW},
        create_core::{oracle_at, set_oracle, INVALID_AUTHORITY, REFUSES},
        draw::{three_wallets, Draw, END},
        harness::{
            cancel_raffle, cancel_raffle_accounts, claim_core_prize, claim_core_prize_accounts,
            claim_prize, claim_prize_accounts, create_core_raffle, create_core_raffle_accounts,
            create_raffle, create_raffle_accounts, creator_remove, custom_error, failed_account,
            failed_program, grouped, reclaim_core_prize, reclaim_core_prize_accounts,
            reclaim_prize, reclaim_prize_accounts, terms, wire_size, Test, LAMPORTS_PER_SOL,
            MAX_TRANSACTION_BYTES, UNITS_PER_TRY,
        },
        metaplex::{
            core_add_external_plugin, core_asset_at, core_collection, core_collection_asset,
            core_owner, freeze, give, mainnet_pig, nft, other_token_account, plain_token,
            send_tokens, token, wrapped_sol,
        },
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::{
            instruction::{error::InstructionError, AccountMeta, Instruction},
            program_pack::Pack,
            system_instruction, system_program,
        },
    },
    anchor_spl::{associated_token::get_associated_token_address, token::spl_token},
    litesvm::types::FailedTransactionMetadata,
    mpl_core::{
        errors::MplCoreError,
        instructions::UpdateV2Builder,
        types::{ExternalValidationResult, UpdateAuthority},
    },
    raffles::{
        constants::CLAIM_WINDOW_SECS,
        error::RaffleError,
        events::{PrizeClaimed, PrizeReclaimed},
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
/// heading to the next one. A figure of an instruction's has to be in its own
/// section, where another instruction's can't stand in for it.
fn section_of(name: &str) -> &'static str {
    INSTRUCTIONS
        .split(format!("\n### {name}\n").as_str())
        .nth(1)
        .and_then(|rest| rest.split("\n### ").next())
        .unwrap_or_else(|| panic!("docs/instructions.md has no section for {name}"))
}

/// When the raffles here are drawn: ORAO answers, and the winner is
/// recorded, a minute and a half after the raffle's end.
const DRAWN_AT: i64 = END + 90;
/// Their claim expiry, which ends the winner's claim window.
const EXPIRY: i64 = DRAWN_AT + CLAIM_WINDOW_SECS;

/// The rent of a token account, the winner's or the creator's.
fn token_account_rent(test: &Test) -> u64 {
    rent(test, spl_token::state::Account::LEN)
}

/// Three wallets enter the raffle, with 2, 3 and 4 pigs, ORAO's answer draws
/// entry 3, the second wallet's, and anyone records the winner at
/// `DRAWN_AT`. The wallets, the winner second.
fn drawn(draw: &mut Draw) -> [Keypair; 3] {
    let wallets = three_wallets(draw);
    draw.test.set_time(END);
    draw.requested();
    draw.test.set_time(DRAWN_AT);
    draw.answer_drawing(3);
    let fulfill = draw.fulfill(&wallets[1]);
    draw.test.send(&[fulfill], &[]);
    assert_eq!(draw.stored().winner, wallets[1].pubkey());
    wallets
}

/// A raffle of the deployer's with `nonce`, created at the cluster's time
/// and a week long, whose prize is `amount` of `mint`, which the deployer
/// holds in its associated token account. The allowlist lists the mint
/// here, unless it does already. From here on it is `draw`'s raffle.
pub(crate) fn token_raffle(draw: &mut Draw, nonce: u64, mint: Pubkey, amount: u64) -> Pubkey {
    let deployer = draw.deployer.insecure_clone();
    if draw.test.prize_entry(PrizeKind::Mint, &mint).is_none() {
        allowlist(&mut draw.test, &deployer, PrizeKind::Mint, mint);
    }
    let accounts = create_raffle_accounts(deployer.pubkey(), nonce, mint, PrizeKind::Mint, mint);
    let terms = terms(draw.test.now());
    draw.test.send(
        &[create_raffle(&accounts, nonce, amount, &terms)],
        &[&deployer],
    );
    draw.raffle = accounts.raffle;
    accounts.raffle
}

/// A raffle of the deployer's with `nonce`, like `token_raffle`, whose prize
/// is `asset`, of `collection`, which the deployer owns. The allowlist lists
/// the collection here, unless it does already. From here on it is
/// `draw`'s raffle.
pub(crate) fn core_raffle(
    draw: &mut Draw,
    nonce: u64,
    asset: Pubkey,
    collection: Pubkey,
) -> Pubkey {
    let deployer = draw.deployer.insecure_clone();
    if draw
        .test
        .prize_entry(PrizeKind::CoreCollection, &collection)
        .is_none()
    {
        allowlist(
            &mut draw.test,
            &deployer,
            PrizeKind::CoreCollection,
            collection,
        );
    }
    let accounts = create_core_raffle_accounts(deployer.pubkey(), nonce, asset, collection);
    let terms = terms(draw.test.now());
    draw.test.send(
        &[create_core_raffle(&accounts, nonce, &terms)],
        &[&deployer],
    );
    assert_eq!(core_owner(&draw.test, &asset), accounts.raffle);
    draw.raffle = accounts.raffle;
    accounts.raffle
}

/// A raffle whose prize is a pig of the raffle's own Core collection, which
/// the deployer owns: `draw`'s raffle from here on. The pig.
pub(crate) fn pig_raffle(draw: &mut Draw, nonce: u64) -> Pubkey {
    let deployer = draw.deployer.pubkey();
    let collection = draw.collection;
    let pig = core_collection_asset(&mut draw.test, collection, deployer);
    core_raffle(draw, nonce, pig, collection);
    pig
}

/// `Draw`, at mainnet's rent, with a raffle of the deployer's whose prize is
/// Piggy Gang's pig among the fixtures: its raffle from here on. The
/// collection and the pig, which hold the rent that mainnet asks of them.
fn mainnet_pig_raffle() -> (Draw, Pubkey, Pubkey) {
    let mut test = Test::new();
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let mut draw = Draw::on(test);
    let deployer = draw.deployer.pubkey();
    let (collection, pig) = mainnet_pig(&mut draw.test, deployer);
    core_raffle(&mut draw, NONCE + 1, pig, collection);
    (draw, collection, pig)
}

/// The winner's claim of the raffle's token prize.
fn claim(draw: &Draw, winner: &Keypair) -> Instruction {
    let raffle = draw.stored();
    claim_prize(&claim_prize_accounts(
        winner.pubkey(),
        draw.raffle,
        raffle.prize_mint,
    ))
}

/// `caller`'s reclaim of the raffle's token prize, for its creator.
fn reclaim(draw: &Draw, caller: &Keypair) -> Instruction {
    let raffle = draw.stored();
    reclaim_prize(&reclaim_prize_accounts(
        caller.pubkey(),
        draw.raffle,
        raffle.creator,
        raffle.prize_mint,
    ))
}

/// The winner's claim of the raffle's Core prize, with the collection that
/// the asset names now.
pub(crate) fn claim_asset(draw: &Draw, winner: &Keypair) -> Instruction {
    let raffle = draw.stored();
    let collection = collection_of(&draw.test, &raffle.prize_mint);
    claim_core_prize(&claim_core_prize_accounts(
        winner.pubkey(),
        draw.raffle,
        raffle.prize_mint,
        collection,
    ))
}

/// `caller`'s reclaim of the raffle's Core prize, for its creator, with the
/// collection that the asset names now.
pub(crate) fn reclaim_asset(draw: &Draw, caller: &Keypair) -> Instruction {
    let raffle = draw.stored();
    let collection = collection_of(&draw.test, &raffle.prize_mint);
    reclaim_core_prize(&reclaim_core_prize_accounts(
        caller.pubkey(),
        draw.raffle,
        raffle.creator,
        raffle.prize_mint,
        collection,
    ))
}

/// The collection that the Core asset at `asset` names, if it names one:
/// what a client reads before it builds a claim or a reclaim.
pub(crate) fn collection_of(test: &Test, asset: &Pubkey) -> Option<Pubkey> {
    match core_asset_at(test, asset).base.update_authority {
        UpdateAuthority::Collection(collection) => Some(collection),
        UpdateAuthority::None | UpdateAuthority::Address(_) => None,
    }
}

/// The accounts that `instruction` names, as they are in the VM: what a
/// failed instruction has to leave as it found it. The transaction's payer
/// is left out: a failed transaction still costs it the fee.
fn accounts_of(test: &Test, instruction: &Instruction) -> Vec<Option<solana_account::Account>> {
    instruction
        .accounts
        .iter()
        .filter(|meta| meta.pubkey != test.payer.pubkey())
        .map(|meta| test.svm.get_account(&meta.pubkey))
        .collect()
}

/// The failure of `instruction`, which mustn't go through, signed by
/// `signers` besides the payer. Nothing that it names changes.
fn fail(
    test: &mut Test,
    instruction: Instruction,
    signers: &[&Keypair],
) -> FailedTransactionMetadata {
    let before = accounts_of(test, &instruction);
    let failed = match test.try_send(std::slice::from_ref(&instruction), signers) {
        Ok(sent) => panic!("it went through:\n{}", sent.meta.pretty_logs()),
        Err(failed) => *failed,
    };
    assert_eq!(accounts_of(test, &instruction), before);
    failed
}

/// The error of the program's own with which it refuses `instruction`, which
/// names no account.
fn refused(test: &mut Test, instruction: Instruction, signers: &[&Keypair]) -> u32 {
    let failed = fail(test, instruction, signers);
    let logs = failed.meta.pretty_logs();
    assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
    assert_eq!(failed_account(&failed), None, "{logs}");
    custom_error(&failed)
}

/// The error of Anchor's with which the program refuses `instruction` for
/// the account in `account`'s place.
fn refused_at(
    test: &mut Test,
    instruction: Instruction,
    signers: &[&Keypair],
    account: &str,
) -> u32 {
    let failed = fail(test, instruction, signers);
    let logs = failed.meta.pretty_logs();
    assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
    assert_eq!(failed_account(&failed).as_deref(), Some(account), "{logs}");
    custom_error(&failed)
}

/// The error with which `program` refuses what `instruction` asks of it: the
/// Token program, the system program or mpl-core.
fn refused_by(
    test: &mut Test,
    instruction: Instruction,
    signers: &[&Keypair],
    program: Pubkey,
) -> u32 {
    let failed = fail(test, instruction, signers);
    let logs = failed.meta.pretty_logs();
    assert_eq!(failed_program(&failed), program, "{logs}");
    custom_error(&failed)
}

/// The places of `claim_prize`'s accounts, as section 3 of the document has
/// them.
const CLAIM_WINNER: usize = 0;
const CLAIM_RAFFLE: usize = 1;
const CLAIM_PRIZE_MINT: usize = 2;
const CLAIM_ESCROW: usize = 3;
const CLAIM_WINNER_TOKEN: usize = 4;
const CLAIM_TOKEN_PROGRAM: usize = 5;
const CLAIM_ASSOCIATED_TOKEN_PROGRAM: usize = 6;
const CLAIM_SYSTEM_PROGRAM: usize = 7;
const CLAIM_EVENT_AUTHORITY: usize = 8;
const CLAIM_PROGRAM: usize = 9;

/// The places of `reclaim_prize`'s.
const RECLAIM_CALLER: usize = 0;
const RECLAIM_RAFFLE: usize = 1;
const RECLAIM_CREATOR: usize = 2;
const RECLAIM_PRIZE_MINT: usize = 3;
const RECLAIM_ESCROW: usize = 4;
const RECLAIM_CREATOR_TOKEN: usize = 5;
const RECLAIM_EVENT_AUTHORITY: usize = 9;
const RECLAIM_PROGRAM: usize = 10;

/// The places of `claim_core_prize`'s.
const CORE_CLAIM_RAFFLE: usize = 1;
const CORE_CLAIM_PRIZE_ASSET: usize = 2;
const CORE_CLAIM_PRIZE_COLLECTION: usize = 3;
const CORE_CLAIM_MPL_CORE_PROGRAM: usize = 4;
const CORE_CLAIM_EVENT_AUTHORITY: usize = 6;
const CORE_CLAIM_PROGRAM: usize = 7;

/// The places of `reclaim_core_prize`'s.
const CORE_RECLAIM_RAFFLE: usize = 1;
const CORE_RECLAIM_CREATOR: usize = 2;
const CORE_RECLAIM_PRIZE_ASSET: usize = 3;
const CORE_RECLAIM_PRIZE_COLLECTION: usize = 4;
const CORE_RECLAIM_PROGRAM: usize = 8;

// The winner's claim of a token.

/// Spec §9, E-S5: the winner claims the prize within its claim window, and
/// the raffle is Settled with its prize out. Everything in the escrow goes to
/// the winner's associated token account, which the claim creates at the
/// winner's cost: the prize, and the tokens that somebody else sent the
/// escrow on top. The escrow stays, empty, for `close_raffle`. The event says
/// who took what, and nothing else moves: not the vault, not a position, and
/// not the creator's tokens.
#[test]
fn the_winner_claims_the_prize_and_the_raffle_is_settled() {
    let mut draw = Draw::new();
    let wallets = drawn(&mut draw);
    let winner = wallets[1].insecure_clone();
    let drawn = draw.stored();
    let mint = drawn.prize_mint;
    let escrow = pda::token_escrow(&draw.raffle, &mint).0;
    let winner_token = get_associated_token_address(&winner.pubkey(), &mint);
    // Somebody sends the escrow more of the prize's token.
    send_tokens(&mut draw.test, mint, escrow, 7);
    assert_eq!(draw.test.tokens(&escrow), 107);
    assert!(draw.test.svm.get_account(&winner_token).is_none());
    let creator_token = get_associated_token_address(&draw.deployer.pubkey(), &mint);
    let creators_tokens = draw.test.tokens(&creator_token);
    // The winner sends its claim a week into the window, and pays its fee.
    draw.test.set_time(DRAWN_AT + 7 * DAY);
    draw.test.payer = winner.insecure_clone();
    let watched: Vec<Pubkey> = [
        winner.pubkey(),
        escrow,
        pda::vault(&draw.raffle).0,
        draw.deployer.pubkey(),
        creator_token,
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

    let instruction = claim(&draw, &winner);
    let sent = draw.test.send(&[instruction], &[]);

    // One event, right under the instruction that the winner sent.
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<PrizeClaimed>(),
        PrizeClaimed {
            raffle: draw.raffle,
            winner: winner.pubkey(),
            prize_mint: mint,
            amount: 107,
        }
    );
    // The raffle is Settled with its prize out, and otherwise as it was:
    // its winner among the rest.
    let settled = Raffle {
        state: RaffleState::Settled.into(),
        prize_out: true,
        ..drawn
    };
    assert_eq!(draw.stored(), settled);
    assert_eq!(
        draw.raffle_account(),
        (stored(&settled), rent(&draw.test, Raffle::SPACE))
    );
    // The winner's associated token account holds the whole escrow, and the
    // escrow is the Raffle's still, empty.
    let account = draw.test.token_account(&winner_token).unwrap();
    assert_eq!(
        (account.mint, account.owner, account.amount),
        (mint, winner.pubkey(), 107)
    );
    let account = draw.test.token_account(&escrow).unwrap();
    assert_eq!(
        (account.mint, account.owner, account.amount),
        (mint, draw.raffle, 0)
    );
    // The winner paid its one signature's fee and its token account's rent,
    // and nothing else moved: not the vault, the creator or a position.
    let after = accounts(&draw);
    assert_eq!(
        before[0].lamports - after[0].lamports,
        sent.meta.fee + token_account_rent(&draw.test)
    );
    assert_eq!(sent.meta.fee, 5_000);
    assert_eq!(before[1].lamports, after[1].lamports);
    assert_eq!(before[2..], after[2..]);
    assert_eq!(draw.test.tokens(&creator_token), creators_tokens);
}

/// At today's rent a winner without a token account for the prize fronts
/// what the documents say for one: 1,488,440 lamports, the account's own,
/// which it has back when it closes the account once it is empty. A caller
/// that recreates a creator's account pays the same.
#[test]
fn at_todays_rent_a_winner_fronts_its_token_accounts_rent() {
    let mut test = Test::new();
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let mut draw = Draw::on(test);
    let wallets = drawn(&mut draw);
    let winner = &wallets[1];
    let before = draw.test.lamports(&winner.pubkey());

    let instruction = claim(&draw, winner);
    draw.test.send(&[instruction], &[winner]);

    let fronted = before - draw.test.lamports(&winner.pubkey());
    assert_eq!(fronted, 1_488_440);
    assert_eq!(fronted, token_account_rent(&draw.test));
    // The figure the sections of both say.
    for name in ["claim_prize", "reclaim_prize"] {
        assert!(section_of(name).contains("1,488,440 lamports"), "{name}");
    }
}

/// A token prize of each kind reaches its winner: a 1/1, a fungible token,
/// and wrapped SOL, whose lamports the winner has once it closes its
/// account. A winner that holds the token already pays nothing but its fee:
/// its account is there.
#[test]
fn each_kind_of_token_prize_reaches_its_winner() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.pubkey();
    let one_of_one = nft(&mut draw.test);
    give(&mut draw.test, one_of_one, deployer, 1);
    let fungible = plain_token(&mut draw.test, 9, 5_000_000_000);
    give(&mut draw.test, fungible, deployer, 2_500_000_000);
    let sol = wrapped_sol(&mut draw.test, deployer, 3 * LAMPORTS_PER_SOL);

    for (place, (mint, amount, held)) in [
        (one_of_one, 1, false),
        (fungible, 2_500_000_000, true),
        (sol, 2 * LAMPORTS_PER_SOL, false),
    ]
    .into_iter()
    .enumerate()
    {
        let nonce = 1 + u64::try_from(place).unwrap();
        draw.test.set_time(NOW);
        token_raffle(&mut draw, nonce, mint, amount);
        let wallets = drawn(&mut draw);
        let winner = wallets[1].insecure_clone();
        let winner_token = get_associated_token_address(&winner.pubkey(), &mint);
        if held {
            give(&mut draw.test, mint, winner.pubkey(), 3);
        }
        let had = draw.test.tokens(&winner_token);
        let before = draw.test.lamports(&winner.pubkey());

        let instruction = claim(&draw, &winner);
        let event: PrizeClaimed = draw.test.send(&[instruction], &[&winner]).event();

        assert_eq!((event.prize_mint, event.amount), (mint, amount));
        assert_eq!(draw.test.tokens(&winner_token), had + amount, "{mint}");
        let rent_paid = if held {
            0
        } else {
            token_account_rent(&draw.test)
        };
        assert_eq!(
            before - draw.test.lamports(&winner.pubkey()),
            rent_paid,
            "{mint}"
        );
        assert_eq!(draw.stored().state().unwrap(), RaffleState::Settled);
    }

    // Wrapped SOL is lamports in the winner's token account, on top of its
    // rent. The winner closes the account, and has them.
    let winner = draw.test.raffle(&draw.raffle).unwrap().winner;
    let account = draw
        .test
        .token_account(&get_associated_token_address(&winner, &sol))
        .unwrap();
    assert!(account.is_native());
    assert_eq!(account.amount, 2 * LAMPORTS_PER_SOL);
}

/// A wrapped SOL escrow's tokens are the lamports it holds on top of its
/// rent. Lamports that somebody sends it directly, past the Token program,
/// count only once the Token program syncs the account, and the claim and the
/// reclaim sync it first: they leave with the prize, as wrapped SOL that
/// somebody sent through the Token program does. The escrow keeps its rent
/// and no token, and the event's amount is all that left it.
#[test]
fn a_wrapped_sol_escrow_goes_whole_with_what_was_sent_to_it() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let sol = wrapped_sol(&mut draw.test, deployer.pubkey(), 3 * LAMPORTS_PER_SOL);
    let deployers = get_associated_token_address(&deployer.pubkey(), &sol);
    // Half a SOL to the raffle's escrow past the Token program, and a
    // quarter of the deployer's wrapped SOL through it.
    let top_up = |draw: &mut Draw| {
        let escrow = pda::token_escrow(&draw.raffle, &sol).0;
        let payer = draw.test.payer.pubkey();
        let instructions = [
            system_instruction::transfer(&payer, &escrow, LAMPORTS_PER_SOL / 2),
            spl_token::instruction::transfer_checked(
                &spl_token::ID,
                &deployers,
                &sol,
                &escrow,
                &deployer.pubkey(),
                &[],
                LAMPORTS_PER_SOL / 4,
                spl_token::native_mint::DECIMALS,
            )
            .unwrap(),
        ];
        draw.test.send(&instructions, &[&deployer]);
        escrow
    };
    let all = LAMPORTS_PER_SOL + LAMPORTS_PER_SOL / 2 + LAMPORTS_PER_SOL / 4;

    for (nonce, claims) in [(1, true), (2, false)] {
        draw.test.set_time(NOW);
        token_raffle(&mut draw, nonce, sol, LAMPORTS_PER_SOL);
        let escrow = top_up(&mut draw);
        // What came through the Token program counts, and what came past it
        // doesn't yet.
        assert_eq!(
            draw.test.tokens(&escrow),
            LAMPORTS_PER_SOL + LAMPORTS_PER_SOL / 4
        );
        assert_eq!(
            draw.test.lamports(&escrow),
            token_account_rent(&draw.test) + all
        );
        let (instruction, signer, to) = if claims {
            let wallets = drawn(&mut draw);
            let to = get_associated_token_address(&wallets[1].pubkey(), &sol);
            (claim(&draw, &wallets[1]), wallets[1].insecure_clone(), to)
        } else {
            draw.test.set_time(END);
            let stranger = draw.test.stranger();
            (reclaim(&draw, &stranger), stranger, deployers)
        };
        let had = draw.test.tokens(&to);

        let sent = draw.test.send(&[instruction], &[&signer]);

        let amount = if claims {
            sent.event::<PrizeClaimed>().amount
        } else {
            sent.event::<PrizeReclaimed>().amount
        };
        assert_eq!(amount, all, "{nonce}");
        assert_eq!(draw.test.tokens(&to), had + all, "{nonce}");
        assert_eq!(draw.test.tokens(&escrow), 0, "{nonce}");
        assert_eq!(
            draw.test.lamports(&escrow),
            token_account_rent(&draw.test),
            "{nonce}"
        );
    }
}

/// Spec E-S4: only the winner claims the prize. Another entrant, a stranger,
/// the raffle's creator and the config's authority are each refused, and
/// leave everything as it was: nobody claims the prize for a winner that
/// can't sign (spec E-S2). Without the winner's signature the claim is
/// malformed.
#[test]
fn only_the_winner_claims_the_prize() {
    let mut draw = Draw::new();
    let wallets = drawn(&mut draw);
    let stranger = draw.test.stranger();
    let creator = draw.deployer.insecure_clone();
    let drawn = draw.stored();

    for claimer in [&wallets[0], &wallets[2], &stranger, &creator] {
        let instruction = claim(&draw, claimer);
        assert_eq!(
            refused(&mut draw.test, instruction, &[claimer]),
            u32::from(RaffleError::NotWinner),
            "{}",
            claimer.pubkey()
        );
    }
    let mut unsigned = claim(&draw, &wallets[1]);
    unsigned.accounts[CLAIM_WINNER].is_signer = false;
    let failed = fail(&mut draw.test, unsigned, &[]);
    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::AccountNotSigner)
    );
    assert_eq!(draw.stored(), drawn);

    let instruction = claim(&draw, &wallets[1]);
    draw.test.send(&[instruction], &[&wallets[1]]);
}

/// Spec D5, E-S1: the winner claims until its claim window closes,
/// `CLAIM_WINDOW_SECS` after the draw, to the second. From then on the claim
/// is refused, and the prize is the reclaim's. The window counts from the
/// draw and not from the raffle's end: a draw that finished a week late
/// leaves its winner the whole window.
#[test]
fn the_winner_claims_within_30_days_of_the_draw() {
    let mut draw = Draw::new();
    let wallets = drawn(&mut draw);
    assert_eq!(draw.stored().claim_expires_at(), Some(EXPIRY));
    let drawn_raffle = draw.raffle;

    draw.test.set_time(EXPIRY);
    let instruction = claim(&draw, &wallets[1]);
    assert_eq!(
        refused(&mut draw.test, instruction, &[&wallets[1]]),
        u32::from(RaffleError::ClaimWindowClosed)
    );
    draw.test.set_time(EXPIRY - 1);
    let instruction = claim(&draw, &wallets[1]);
    draw.test.send(&[instruction], &[&wallets[1]]);

    // A raffle whose draw is recorded a week after its end.
    let mint = token(&mut draw.test, 6);
    give(&mut draw.test, mint, draw.deployer.pubkey(), 100);
    draw.test.set_time(NOW);
    token_raffle(&mut draw, 1, mint, 100);
    assert_ne!(draw.raffle, drawn_raffle);
    let late = draw.enter(1);
    draw.test.set_time(END);
    draw.requested();
    draw.answer_drawing(0);
    draw.test.set_time(END + 7 * DAY);
    let fulfill = draw.fulfill(&late);
    draw.test.send(&[fulfill], &[]);
    let expiry = END + 7 * DAY + CLAIM_WINDOW_SECS;
    assert_eq!(draw.stored().claim_expires_at(), Some(expiry));
    draw.test.set_time(expiry - 1);
    let instruction = claim(&draw, &late);
    draw.test.send(&[instruction], &[&late]);
}

/// Spec E-S3: a prize is claimed once. A second claim finds the raffle
/// Settled, and so does one in the same transaction, which fails whole:
/// nothing of the first claim stands, its payout included. A reclaim finds the
/// prize out.
#[test]
fn a_prize_is_claimed_once() {
    let mut draw = Draw::new();
    let wallets = drawn(&mut draw);
    let winner = &wallets[1];
    let mint = draw.stored().prize_mint;
    let winner_token = get_associated_token_address(&winner.pubkey(), &mint);
    let twice = [claim(&draw, winner), claim(&draw, winner)];
    // What the claim names: the winner, the raffle, the escrow and the
    // winner's token account, which doesn't exist yet, among them.
    let before = accounts_of(&draw.test, &twice[0]);
    assert!(draw.test.svm.get_account(&winner_token).is_none());
    let failed = draw.test.try_send(&twice, &[winner]).unwrap_err();
    assert_eq!(
        failed.err,
        TransactionError::InstructionError(
            1,
            InstructionError::Custom(u32::from(RaffleError::InvalidTransition))
        )
    );
    // Nothing of the first claim stands: the escrow has the prize, and the
    // winner neither the token account nor the rent it paid for one.
    assert_eq!(accounts_of(&draw.test, &twice[0]), before);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawn);

    let instruction = claim(&draw, winner);
    let event: PrizeClaimed = draw.test.send(&[instruction], &[winner]).event();
    assert_eq!(event.amount, 100);
    assert_eq!(draw.test.tokens(&winner_token), 100);
    let settled = draw.raffle_account();

    let again = claim(&draw, winner);
    assert_eq!(
        refused(&mut draw.test, again, &[winner]),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.test.set_time(EXPIRY);
    let stranger = draw.test.stranger();
    let instruction = reclaim(&draw, &stranger);
    assert_eq!(
        refused(&mut draw.test, instruction, &[&stranger]),
        u32::from(RaffleError::PrizeOut)
    );
    assert_eq!(draw.raffle_account(), settled);
}

/// Only a raffle that is Drawn pays its winner. One that is Active has no
/// winner yet, live or ended, and one that is Drawing has none recorded,
/// with ORAO's answer out or not. A cancelled raffle's entries win nothing:
/// its wallet whose entry ORAO's answer drew is refused like anyone. A
/// state byte that no instruction writes is no state at all.
#[test]
fn only_a_drawn_raffle_pays_its_winner() {
    let mut draw = Draw::new();
    let wallets = three_wallets(&mut draw);
    // The second wallet holds entry 3.
    let holder = &wallets[1];
    let refused_now = |draw: &mut Draw| {
        let instruction = claim(draw, holder);
        refused(&mut draw.test, instruction, &[holder])
    };

    for now in [END - 1, END] {
        draw.test.set_time(now);
        assert_eq!(
            refused_now(&mut draw),
            u32::from(RaffleError::InvalidTransition),
            "{now}"
        );
    }
    draw.requested();
    assert_eq!(
        refused_now(&mut draw),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.answer_drawing(3);
    assert_eq!(
        refused_now(&mut draw),
        u32::from(RaffleError::InvalidTransition)
    );

    // Cancelled as stuck, a week on, with the answer withheld from it.
    let mut draw = Draw::new();
    let wallets = three_wallets(&mut draw);
    let holder = wallets[1].insecure_clone();
    draw.test.set_time(END);
    draw.requested();
    draw.test.set_time(END + 7 * DAY);
    let deployer = draw.deployer.insecure_clone();
    let request = Some(draw.request_account());
    draw.test.send(
        &[cancel_raffle(
            &cancel_raffle_accounts(deployer.pubkey(), draw.raffle, request),
            CancelReason::DrawStuck,
        )],
        &[&deployer],
    );
    let cancelled = draw.raffle_account();
    let instruction = claim(&draw, &holder);
    assert_eq!(
        refused(&mut draw.test, instruction, &[&holder]),
        u32::from(RaffleError::InvalidTransition)
    );
    assert_eq!(draw.raffle_account(), cancelled);

    let mut draw = Draw::new();
    let wallets = drawn(&mut draw);
    draw.edit_raffle(|raffle| raffle.state = 9);
    let instruction = claim(&draw, &wallets[1]);
    assert_eq!(
        refused(&mut draw.test, instruction, &[&wallets[1]]),
        u32::from(RaffleError::InvalidRaffleState)
    );
}

/// Spec §10, D13: a pause holds no prize back. Under one the winner claims,
/// and anyone reclaims what nobody claimed.
#[test]
fn a_pause_holds_no_prize_back() {
    let mut draw = Draw::new();
    let first = draw.raffle;
    let wallets = drawn(&mut draw);
    let mint = token(&mut draw.test, 6);
    give(&mut draw.test, mint, draw.deployer.pubkey(), 100);
    draw.test.set_time(NOW);
    let empty = token_raffle(&mut draw, 1, mint, 100);
    draw.pause(true);
    assert!(draw.test.config().paused);

    draw.raffle = first;
    draw.test.set_time(DRAWN_AT);
    let instruction = claim(&draw, &wallets[1]);
    draw.test.send(&[instruction], &[&wallets[1]]);
    draw.raffle = empty;
    let stranger = draw.test.stranger();
    draw.test.set_time(END);
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);

    for raffle in [first, empty] {
        let raffle = draw.test.raffle(&raffle).unwrap();
        assert_eq!(
            (raffle.state().unwrap(), raffle.prize_out),
            (RaffleState::Settled, true)
        );
    }
}

/// Spec E-S10: a token's issuer can freeze the escrow, and the prize is
/// stuck until it thaws it. The claim fails in the Token program while the
/// escrow is frozen, and the claim window keeps running. Once thawed, the
/// same claim goes through. A creator's token account that the issuer froze
/// holds a reclaim back the same way.
#[test]
fn a_frozen_account_holds_the_prize_back_until_it_is_thawed() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.pubkey();
    // The payer is the token's issuer, which can freeze its accounts.
    let mint = plain_token(&mut draw.test, 0, 10);
    give(&mut draw.test, mint, deployer, 2);
    token_raffle(&mut draw, 1, mint, 1);
    let wallets = drawn(&mut draw);
    let escrow = pda::token_escrow(&draw.raffle, &mint).0;
    let thaw = |test: &mut Test, account: Pubkey| {
        let payer = test.payer.pubkey();
        let thaw =
            spl_token::instruction::thaw_account(&spl_token::ID, &account, &mint, &payer, &[])
                .unwrap();
        test.send(&[thaw], &[]);
    };

    freeze(&mut draw.test, mint, escrow);
    let instruction = claim(&draw, &wallets[1]);
    assert_eq!(
        refused_by(&mut draw.test, instruction, &[&wallets[1]], spl_token::ID),
        17
    );
    thaw(&mut draw.test, escrow);
    let instruction = claim(&draw, &wallets[1]);
    draw.test.send(&[instruction], &[&wallets[1]]);

    // An empty raffle, whose creator's account the issuer froze.
    draw.test.set_time(NOW);
    token_raffle(&mut draw, 2, mint, 1);
    let creator_token = get_associated_token_address(&deployer, &mint);
    freeze(&mut draw.test, mint, creator_token);
    draw.test.set_time(END);
    let stranger = draw.test.stranger();
    let instruction = reclaim(&draw, &stranger);
    assert_eq!(
        refused_by(&mut draw.test, instruction, &[&stranger], spl_token::ID),
        17
    );
    thaw(&mut draw.test, creator_token);
    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    assert_eq!(draw.test.tokens(&creator_token), 1);
}

// The return of a token to its creator.

/// Spec E-D1, E-S11: a raffle that ends without an entry returns its prize to
/// its creator, and anyone can ask for that from its end on. Everything in
/// the escrow goes to the creator's associated token account, and the
/// raffle is Settled, with its prize out and no winner. The event names the
/// stranger that asked, who paid its fee and nothing else, and gained
/// nothing.
#[test]
fn a_raffle_without_an_entry_returns_its_prize_to_its_creator() {
    let mut draw = Draw::new();
    let created = draw.stored();
    let mint = created.prize_mint;
    let escrow = pda::token_escrow(&draw.raffle, &mint).0;
    let creator_token = get_associated_token_address(&created.creator, &mint);
    send_tokens(&mut draw.test, mint, escrow, 7);
    let stranger = draw.test.stranger();
    draw.test.payer = stranger.insecure_clone();

    draw.test.set_time(END - 1);
    let early = reclaim(&draw, &stranger);
    assert_eq!(
        refused(&mut draw.test, early, &[]),
        u32::from(RaffleError::RaffleNotEnded)
    );
    draw.test.set_time(END);
    let tokens = draw.test.tokens(&creator_token);
    let (before, vault) = (draw.test.lamports(&stranger.pubkey()), draw.vault());
    let instruction = reclaim(&draw, &stranger);
    let sent = draw.test.send(&[instruction], &[]);

    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<PrizeReclaimed>(),
        PrizeReclaimed {
            raffle: draw.raffle,
            creator: created.creator,
            caller: stranger.pubkey(),
            state: RaffleState::Settled.into(),
            prize_mint: mint,
            amount: 107,
        }
    );
    let settled = Raffle {
        state: RaffleState::Settled.into(),
        prize_out: true,
        ..created
    };
    assert_eq!(draw.stored(), settled);
    assert_eq!(settled.winner, Pubkey::default());
    assert_eq!(draw.test.tokens(&creator_token), tokens + 107);
    assert_eq!(draw.test.tokens(&escrow), 0);
    assert_eq!(
        before - draw.test.lamports(&stranger.pubkey()),
        sent.meta.fee
    );
    assert_eq!(draw.vault(), vault);
}

/// Spec R17: a raffle that ends with an entry has its prize drawn, and never
/// reclaimed. Before its end it takes entries, and its prize isn't
/// reclaimed then either. From its end on its draw is requested instead.
#[test]
fn a_raffle_with_an_entry_keeps_its_prize_for_its_draw() {
    let mut draw = Draw::new();
    draw.enter(1);
    let stranger = draw.test.stranger();

    for (now, error) in [
        (END - 1, RaffleError::RaffleNotEnded),
        (END, RaffleError::RaffleHasEntries),
        (END + 365 * DAY, RaffleError::RaffleHasEntries),
    ] {
        draw.test.set_time(now);
        let instruction = reclaim(&draw, &stranger);
        assert_eq!(
            refused(&mut draw.test, instruction, &[&stranger]),
            u32::from(error),
            "{now}"
        );
    }
    draw.requested();
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Drawing);
}

/// Spec E-S1, E-S2: a prize that its winner doesn't claim goes back to the
/// creator once the claim window has closed, and not a second before:
/// until then it is the winner's, and nobody takes it back, the creator
/// included. Anyone asks for it then. The raffle is Settled and keeps its
/// winner, whose claim it refuses from then on: only the events tell this
/// reclaim from a claim.
#[test]
fn an_unclaimed_prize_returns_once_the_claim_window_has_closed() {
    let mut draw = Draw::new();
    let wallets = drawn(&mut draw);
    let creator = draw.deployer.insecure_clone();
    let stranger = draw.test.stranger();
    let drawn = draw.stored();

    for now in [DRAWN_AT, EXPIRY - 1] {
        draw.test.set_time(now);
        for caller in [&stranger, &creator] {
            let instruction = reclaim(&draw, caller);
            assert_eq!(
                refused(&mut draw.test, instruction, &[caller]),
                u32::from(RaffleError::ClaimWindowOpen),
                "{now}"
            );
        }
    }
    draw.test.set_time(EXPIRY);
    let instruction = reclaim(&draw, &stranger);
    let event: PrizeReclaimed = draw.test.send(&[instruction], &[&stranger]).event();

    assert_eq!(
        (event.caller, event.state, event.amount),
        (stranger.pubkey(), RaffleState::Settled.into(), 100)
    );
    assert_eq!(
        draw.stored(),
        Raffle {
            state: RaffleState::Settled.into(),
            prize_out: true,
            ..drawn
        }
    );
    let instruction = claim(&draw, &wallets[1]);
    assert_eq!(
        refused(&mut draw.test, instruction, &[&wallets[1]]),
        u32::from(RaffleError::InvalidTransition)
    );
}

/// Spec E-A1: a cancelled raffle's prize goes back to its creator, and the
/// raffle stays Cancelled with its reason. Its prize is out: a second
/// reclaim finds it so, and the event says that the raffle is Cancelled.
#[test]
fn a_cancelled_raffles_prize_returns_and_the_raffle_stays_cancelled() {
    let mut draw = Draw::new();
    draw.enter(3);
    let deployer = draw.deployer.insecure_clone();
    draw.test.set_time(END - DAY);
    draw.test.send(
        &[cancel_raffle(
            &cancel_raffle_accounts(deployer.pubkey(), draw.raffle, None),
            CancelReason::PrizeDefect,
        )],
        &[&deployer],
    );
    let cancelled = draw.stored();
    let stranger = draw.test.stranger();

    let instruction = reclaim(&draw, &stranger);
    let event: PrizeReclaimed = draw.test.send(&[instruction], &[&stranger]).event();

    assert_eq!(
        (event.state, event.amount),
        (RaffleState::Cancelled.into(), 100)
    );
    assert_eq!(
        draw.stored(),
        Raffle {
            prize_out: true,
            ..cancelled
        }
    );
    let again = reclaim(&draw, &stranger);
    assert_eq!(
        refused(&mut draw.test, again, &[&stranger]),
        u32::from(RaffleError::PrizeOut)
    );
}

/// A raffle that is Drawing has randomness in flight, and keeps its prize:
/// for the draw, or for the break-glass cancel.
#[test]
fn a_drawing_raffle_keeps_its_prize() {
    let mut draw = Draw::new();
    draw.enter(1);
    draw.test.set_time(END);
    draw.requested();
    let stranger = draw.test.stranger();

    for now in [END, END + 365 * DAY] {
        draw.test.set_time(now);
        let instruction = reclaim(&draw, &stranger);
        assert_eq!(
            refused(&mut draw.test, instruction, &[&stranger]),
            u32::from(RaffleError::InvalidTransition),
            "{now}"
        );
    }
}

/// Spec D21, E-S11, prize escrow §2: the prize goes to the creator's
/// associated token account, whoever asks. A creator that closed that account
/// has it back: the caller pays its rent. A creator removed from the registry
/// since the create gets its prize back like any other (spec E-C6).
#[test]
fn the_caller_pays_for_a_creators_token_account_that_is_gone() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let creator = partner(&mut draw.test, &deployer);
    let mint = token(&mut draw.test, 6);
    give(&mut draw.test, mint, creator.pubkey(), 100);
    allowlist(&mut draw.test, &deployer, PrizeKind::Mint, mint);
    let accounts = create_raffle_accounts(creator.pubkey(), 1, mint, PrizeKind::Mint, mint);
    let terms = terms(draw.test.now());
    draw.test
        .send(&[create_raffle(&accounts, 1, 100, &terms)], &[&creator]);
    draw.raffle = accounts.raffle;
    // The creator closes its account, emptied by the create, and is removed
    // from the registry.
    let creator_token = get_associated_token_address(&creator.pubkey(), &mint);
    let close = spl_token::instruction::close_account(
        &spl_token::ID,
        &creator_token,
        &creator.pubkey(),
        &creator.pubkey(),
        &[],
    )
    .unwrap();
    draw.test.send(
        &[close, creator_remove(deployer.pubkey(), creator.pubkey())],
        &[&creator, &deployer],
    );
    assert!(draw.test.svm.get_account(&creator_token).is_none());
    draw.test.set_time(END);
    let stranger = draw.test.stranger();
    let before = draw.test.lamports(&stranger.pubkey());

    let instruction = reclaim(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);

    let account = draw.test.token_account(&creator_token).unwrap();
    assert_eq!((account.owner, account.amount), (creator.pubkey(), 100));
    // The stranger paid the account's rent. The payer paid the fee.
    assert_eq!(
        before - draw.test.lamports(&stranger.pubkey()),
        token_account_rent(&draw.test)
    );
}

/// Spec D21 and E-S11: the prize goes to the raffle's creator and to nobody
/// else, whoever asks. A caller that names itself, or anyone, as the creator
/// is refused, and so is one that names another wallet's token account, or
/// one of the creator's that isn't its associated one.
#[test]
fn the_prize_goes_to_its_creator_and_to_nobody_else() {
    let mut draw = Draw::new();
    let stranger = draw.test.stranger();
    let created = draw.stored();
    let mint = created.prize_mint;
    give(&mut draw.test, mint, stranger.pubkey(), 1);
    let elsewhere = other_token_account(&mut draw.test, mint, created.creator);
    draw.test.set_time(END);
    let instruction = reclaim(&draw, &stranger);

    let mut to_the_caller = instruction.clone();
    to_the_caller.accounts[RECLAIM_CREATOR].pubkey = stranger.pubkey();
    to_the_caller.accounts[RECLAIM_CREATOR_TOKEN].pubkey =
        get_associated_token_address(&stranger.pubkey(), &mint);
    assert_eq!(
        refused_at(&mut draw.test, to_the_caller, &[&stranger], "creator"),
        u32::from(ErrorCode::ConstraintAddress)
    );
    let mut to_the_callers_account = instruction.clone();
    to_the_callers_account.accounts[RECLAIM_CREATOR_TOKEN].pubkey =
        get_associated_token_address(&stranger.pubkey(), &mint);
    let error = refused_at(
        &mut draw.test,
        to_the_callers_account,
        &[&stranger],
        "creator_token",
    );
    assert_eq!(error, u32::from(ErrorCode::ConstraintTokenOwner));
    let mut not_associated = instruction.clone();
    not_associated.accounts[RECLAIM_CREATOR_TOKEN].pubkey = elsewhere;
    let error = refused_at(
        &mut draw.test,
        not_associated,
        &[&stranger],
        "creator_token",
    );
    assert_eq!(
        error,
        u32::from(ErrorCode::AccountNotAssociatedTokenAccount)
    );

    draw.test.send(&[instruction], &[&stranger]);
    assert_eq!(draw.test.tokens(&elsewhere), 0);
    assert_eq!(
        draw.test
            .tokens(&get_associated_token_address(&stranger.pubkey(), &mint)),
        1
    );
}

/// The instruction that takes the raffle's prize out of escrow, by the
/// kind of the escrow: the winner's claim when `claims`, and otherwise
/// `signer`'s reclaim for the creator.
fn take_out(draw: &Draw, kind: EscrowKind, signer: &Keypair, claims: bool) -> Instruction {
    match (kind, claims) {
        (EscrowKind::Token, true) => claim(draw, signer),
        (EscrowKind::Token, false) => reclaim(draw, signer),
        (EscrowKind::Core, true) => claim_asset(draw, signer),
        (EscrowKind::Core, false) => reclaim_asset(draw, signer),
    }
}

/// The issue's acceptance: no way out of escrow strands a prize, a token or
/// a Core asset. There are five: the winner's claim, and a stranger's
/// reclaim (spec E-S11) once the claim window has closed (E-S1), of a raffle
/// without an entry (E-D1), and of one cancelled before its draw (E-A1) or
/// as stuck (E-D5). A raffle that took each ends
/// with its prize where it belongs and `prize_out` set, which `close_raffle`
/// waits for, and nothing moves the prize again.
#[test]
fn every_way_out_of_escrow_moves_the_prize_once() {
    let mut draw = Draw::new();
    let deployer = draw.deployer.insecure_clone();
    let stranger = draw.test.stranger();
    // Each raffle, its prize, and who has to hold the prize at the end.
    let mut ends = Vec::new();

    for kind in [EscrowKind::Token, EscrowKind::Core] {
        for way in 0..5 {
            draw.test.set_time(NOW);
            let nonce = 10 * u64::from(u8::from(kind)) + way;
            let prize = match kind {
                EscrowKind::Token => {
                    let mint = token(&mut draw.test, 0);
                    give(&mut draw.test, mint, deployer.pubkey(), 1);
                    token_raffle(&mut draw, nonce, mint, 1);
                    mint
                }
                EscrowKind::Core => pig_raffle(&mut draw, nonce),
            };
            let owner = match way {
                // Claimed.
                0 => {
                    let wallets = drawn(&mut draw);
                    let instruction = take_out(&draw, kind, &wallets[1], true);
                    draw.test.send(&[instruction], &[&wallets[1]]);
                    wallets[1].pubkey()
                }
                // Unclaimed, and reclaimed once the window has closed.
                1 => {
                    drawn(&mut draw);
                    draw.test.set_time(EXPIRY);
                    let instruction = take_out(&draw, kind, &stranger, false);
                    draw.test.send(&[instruction], &[&stranger]);
                    deployer.pubkey()
                }
                // Without an entry.
                2 => {
                    draw.test.set_time(END);
                    let instruction = take_out(&draw, kind, &stranger, false);
                    draw.test.send(&[instruction], &[&stranger]);
                    deployer.pubkey()
                }
                // Cancelled before its draw, and as stuck.
                _ => {
                    draw.enter(2);
                    draw.test.set_time(END);
                    let (request, reason) = if way == 4 {
                        draw.requested();
                        draw.test.set_time(END + 7 * DAY);
                        (Some(draw.request_account()), CancelReason::DrawStuck)
                    } else {
                        (None, CancelReason::Other)
                    };
                    draw.test.send(
                        &[cancel_raffle(
                            &cancel_raffle_accounts(deployer.pubkey(), draw.raffle, request),
                            reason,
                        )],
                        &[&deployer],
                    );
                    let instruction = take_out(&draw, kind, &stranger, false);
                    draw.test.send(&[instruction], &[&stranger]);
                    deployer.pubkey()
                }
            };
            ends.push((kind, draw.raffle, prize, owner));
        }
    }

    for (kind, raffle, prize, owner) in ends {
        assert!(draw.test.raffle(&raffle).unwrap().prize_out, "{raffle}");
        match kind {
            EscrowKind::Token => {
                let escrow = pda::token_escrow(&raffle, &prize).0;
                assert_eq!(draw.test.tokens(&escrow), 0, "{raffle}");
                let account = get_associated_token_address(&owner, &prize);
                assert_eq!(draw.test.tokens(&account), 1, "{raffle}");
            }
            EscrowKind::Core => assert_eq!(core_owner(&draw.test, &prize), owner, "{raffle}"),
        }
        // Nothing moves it again: no reclaim, at any time.
        draw.raffle = raffle;
        draw.test.set_time(i64::MAX);
        let instruction = take_out(&draw, kind, &stranger, false);
        assert_eq!(
            refused(&mut draw.test, instruction, &[&stranger]),
            u32::from(RaffleError::PrizeOut),
            "{raffle}"
        );
    }
}

// A Core asset's claim and reclaim.

/// Prize escrow §7, spec E-S5: a pig from create to claim, on the clone of
/// Piggy Gang's pig and its collection that the fixtures hold, at mainnet's
/// rent. The winner comes to own the pig, which mpl-core moves and leaves
/// otherwise as it was, byte for byte, and the collection with it. The raffle
/// is Settled with its prize out, and the event's amount is 1. The winner
/// signs mpl-core's transfer as its payer, and pays its fee and nothing else.
#[test]
fn the_winner_claims_a_mainnet_pig() {
    let (mut draw, collection, pig) = mainnet_pig_raffle();
    let wallets = drawn(&mut draw);
    let winner = wallets[1].insecure_clone();
    let drawn = draw.stored();
    assert_eq!(drawn.prize_mint, pig);
    let escrowed = draw.test.svm.get_account(&pig).unwrap();
    let listed = draw.test.svm.get_account(&collection).unwrap();
    draw.test.payer = winner.insecure_clone();
    let (before, vault) = (draw.test.lamports(&winner.pubkey()), draw.vault());

    let instruction = claim_asset(&draw, &winner);
    assert_eq!(
        instruction.accounts[CORE_CLAIM_PRIZE_COLLECTION].pubkey,
        collection
    );
    let sent = draw.test.send(&[instruction], &[]);

    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<PrizeClaimed>(),
        PrizeClaimed {
            raffle: draw.raffle,
            winner: winner.pubkey(),
            prize_mint: pig,
            amount: 1,
        }
    );
    let settled = Raffle {
        state: RaffleState::Settled.into(),
        prize_out: true,
        ..drawn
    };
    assert_eq!(draw.stored(), settled);
    assert_eq!(
        draw.raffle_account(),
        (stored(&settled), rent(&draw.test, Raffle::SPACE))
    );
    // The pig is the winner's, and otherwise as it was.
    let mut claimed = escrowed;
    claimed.data[1..33].copy_from_slice(winner.pubkey().as_ref());
    assert_eq!(draw.test.svm.get_account(&pig).unwrap(), claimed);
    assert_eq!(core_owner(&draw.test, &pig), winner.pubkey());
    assert_eq!(draw.test.svm.get_account(&collection).unwrap(), listed);
    assert_eq!(before - draw.test.lamports(&winner.pubkey()), sent.meta.fee);
    assert_eq!(draw.vault(), vault);
}

/// Prize escrow §7, spec E-S11: a pig from create to reclaim. A raffle of
/// Piggy Gang's pig that nobody entered returns it to its creator at its end,
/// and a stranger asks for that: it signs mpl-core's transfer as its payer,
/// and pays nothing. The raffle is Settled, and the event names the asset and
/// the stranger.
#[test]
fn a_mainnet_pig_returns_to_its_creator() {
    let (mut draw, collection, pig) = mainnet_pig_raffle();
    let created = draw.stored();
    let stranger = draw.test.stranger();
    let listed = draw.test.svm.get_account(&collection).unwrap();
    draw.test.set_time(END);
    let before = draw.test.lamports(&stranger.pubkey());

    let instruction = reclaim_asset(&draw, &stranger);
    let event: PrizeReclaimed = draw.test.send(&[instruction], &[&stranger]).event();

    assert_eq!(
        event,
        PrizeReclaimed {
            raffle: draw.raffle,
            creator: created.creator,
            caller: stranger.pubkey(),
            state: RaffleState::Settled.into(),
            prize_mint: pig,
            amount: 1,
        }
    );
    assert_eq!(core_owner(&draw.test, &pig), created.creator);
    assert_eq!(
        draw.stored(),
        Raffle {
            state: RaffleState::Settled.into(),
            prize_out: true,
            ..created
        }
    );
    assert_eq!(draw.test.lamports(&stranger.pubkey()), before);
    assert_eq!(draw.test.svm.get_account(&collection).unwrap(), listed);
}

/// The collection that a claim passes is the one the asset names when the
/// claim runs, or none. The update authority of the collection can have
/// moved the asset since the create, into another collection or out of any
/// (prize escrow §5), and the Raffle doesn't store it: mpl-core checks it.
/// With another collection than the one the asset names the claim fails in
/// mpl-core, and so does one without a collection where the asset names
/// one. With the one it names, or none for an asset of no collection, the
/// claim goes through.
#[test]
fn the_collection_is_the_one_the_asset_names_when_it_moves() {
    const MISSING_COLLECTION: u32 = MplCoreError::MissingCollection as u32;
    const INVALID_COLLECTION: u32 = MplCoreError::InvalidCollection as u32;
    let mut draw = Draw::new();
    // The payer is the collection's update authority.
    let me = draw.test.payer.pubkey();
    let original = draw.collection;
    let other = core_collection(&mut draw.test);
    let update = |asset: Pubkey, new_authority: UpdateAuthority| {
        let mut update = UpdateV2Builder::new();
        update
            .asset(asset)
            .collection(Some(original))
            .payer(me)
            .authority(Some(me))
            .new_update_authority(new_authority.clone());
        if let UpdateAuthority::Collection(collection) = new_authority {
            update.new_collection(Some(collection));
        }
        update.instruction()
    };

    for (nonce, (moved_to, refused_with, right)) in [
        (
            UpdateAuthority::Collection(other),
            vec![
                (Some(original), INVALID_COLLECTION),
                (None, MISSING_COLLECTION),
            ],
            Some(other),
        ),
        (
            UpdateAuthority::Address(me),
            vec![(Some(original), INVALID_COLLECTION)],
            None,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        draw.test.set_time(NOW);
        let pig = pig_raffle(&mut draw, 1 + u64::try_from(nonce).unwrap());
        let wallets = drawn(&mut draw);
        let winner = &wallets[1];
        draw.test.send(&[update(pig, moved_to.clone())], &[]);
        assert_eq!(collection_of(&draw.test, &pig), right);
        let with = |draw: &Draw, collection: Option<Pubkey>| {
            claim_core_prize(&claim_core_prize_accounts(
                winner.pubkey(),
                draw.raffle,
                pig,
                collection,
            ))
        };

        for (collection, error) in refused_with {
            let instruction = with(&draw, collection);
            assert_eq!(
                refused_by(&mut draw.test, instruction, &[winner], mpl_core::ID),
                error,
                "{moved_to:?}: {collection:?}"
            );
        }
        let instruction = with(&draw, right);
        draw.test.send(&[instruction], &[winner]);
        assert_eq!(core_owner(&draw.test, &pig), winner.pubkey());
    }
}

/// Spec E-S10, prize escrow §5: the update authority of the collection can
/// block an escrowed asset with an oracle, and the prize is stuck while the
/// oracle refuses its transfer, as a token's while its issuer freezes the
/// escrow. The claim window runs on meanwhile.
///
/// mpl-core hears an oracle only with the oracle's account, and refuses a
/// transfer without it. The caller appends it, and the claim passes it on.
/// So an oracle that lets the asset go doesn't hold the prize back.
#[test]
fn an_oracle_holds_a_core_prize_back_while_it_refuses() {
    let mut draw = Draw::new();
    let pig = pig_raffle(&mut draw, 1);
    let wallets = drawn(&mut draw);
    let winner = &wallets[1];
    let oracle = Keypair::new().pubkey();
    set_oracle(&mut draw.test, oracle, ExternalValidationResult::Rejected);
    // The payer is the collection's update authority.
    let add =
        core_add_external_plugin(&draw.test, pig, draw.collection, oracle_at(oracle, REFUSES));
    draw.test.send(&[add], &[]);
    let with_the_oracle = |draw: &Draw| {
        let mut instruction = claim_asset(draw, winner);
        instruction
            .accounts
            .push(AccountMeta::new_readonly(oracle, false));
        instruction
    };

    let instruction = with_the_oracle(&draw);
    assert_eq!(
        refused_by(&mut draw.test, instruction, &[winner], mpl_core::ID),
        INVALID_AUTHORITY
    );
    set_oracle(&mut draw.test, oracle, ExternalValidationResult::Pass);
    let without = claim_asset(&draw, winner);
    assert_eq!(
        refused_by(&mut draw.test, without, &[winner], mpl_core::ID),
        MplCoreError::MissingExternalPluginAdapterAccount as u32
    );
    assert_eq!(core_owner(&draw.test, &pig), draw.raffle);

    let instruction = with_the_oracle(&draw);
    draw.test.send(&[instruction], &[winner]);
    assert_eq!(core_owner(&draw.test, &pig), winner.pubkey());
}

/// Spec E-S10: an oracle holds the reclaim back the same way, and the claim
/// window runs on while it refuses. Here the window closes with the asset
/// still stuck: from then on the winner's claim is too late, and a
/// stranger's reclaim fails in mpl-core for as long as the oracle refuses.
/// Once the oracle lets the asset go, the same reclaim returns it to its
/// creator.
#[test]
fn an_oracle_holds_a_core_reclaim_back_while_the_window_runs_on() {
    let mut draw = Draw::new();
    let pig = pig_raffle(&mut draw, 1);
    let wallets = drawn(&mut draw);
    let winner = &wallets[1];
    let stranger = draw.test.stranger();
    let oracle = Keypair::new().pubkey();
    set_oracle(&mut draw.test, oracle, ExternalValidationResult::Rejected);
    // The payer is the collection's update authority.
    let add =
        core_add_external_plugin(&draw.test, pig, draw.collection, oracle_at(oracle, REFUSES));
    draw.test.send(&[add], &[]);
    let with_the_oracle = |mut instruction: Instruction| {
        instruction
            .accounts
            .push(AccountMeta::new_readonly(oracle, false));
        instruction
    };

    draw.test.set_time(EXPIRY);
    let late = with_the_oracle(claim_asset(&draw, winner));
    assert_eq!(
        refused(&mut draw.test, late, &[winner]),
        u32::from(RaffleError::ClaimWindowClosed)
    );
    let reclaim = with_the_oracle(reclaim_asset(&draw, &stranger));
    assert_eq!(
        refused_by(&mut draw.test, reclaim.clone(), &[&stranger], mpl_core::ID),
        INVALID_AUTHORITY
    );
    assert_eq!(core_owner(&draw.test, &pig), draw.raffle);

    set_oracle(&mut draw.test, oracle, ExternalValidationResult::Pass);
    draw.test.send(&[reclaim], &[&stranger]);
    assert_eq!(core_owner(&draw.test, &pig), draw.deployer.pubkey());
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Settled);
}

/// A Raffle can own assets besides its prize: anyone can make its address an
/// asset's owner. Only the asset that the raffle names is its prize, and the
/// claim and the reclaim move no other: another asset in the prize's place
/// is refused, as an account that isn't at its address. Nothing returns an
/// asset that isn't the prize, and it stays the Raffle's.
#[test]
fn only_the_prize_leaves_the_raffle() {
    let mut draw = Draw::new();
    let pig = pig_raffle(&mut draw, 1);
    let wallets = drawn(&mut draw);
    let stray = core_collection_asset(&mut draw.test, draw.collection, draw.raffle);
    assert_eq!(core_owner(&draw.test, &stray), draw.raffle);
    let stranger = draw.test.stranger();

    let mut claimed = claim_asset(&draw, &wallets[1]);
    claimed.accounts[CORE_CLAIM_PRIZE_ASSET].pubkey = stray;
    assert_eq!(
        refused_at(&mut draw.test, claimed, &[&wallets[1]], "prize_asset"),
        u32::from(ErrorCode::ConstraintAddress)
    );
    draw.test.set_time(EXPIRY);
    let mut reclaimed = reclaim_asset(&draw, &stranger);
    reclaimed.accounts[CORE_RECLAIM_PRIZE_ASSET].pubkey = stray;
    assert_eq!(
        refused_at(&mut draw.test, reclaimed, &[&stranger], "prize_asset"),
        u32::from(ErrorCode::ConstraintAddress)
    );

    let instruction = reclaim_asset(&draw, &stranger);
    draw.test.send(&[instruction], &[&stranger]);
    assert_eq!(core_owner(&draw.test, &pig), draw.deployer.pubkey());
    assert_eq!(core_owner(&draw.test, &stray), draw.raffle);
}

/// Each prize moves by the instructions of its escrow. A Core claim or
/// reclaim of a token's raffle is refused by the program, before mpl-core
/// is asked. A token's claim or reclaim of a Core raffle fails in Anchor: the
/// account at the raffle's `prize_mint` is an asset, and no mint.
#[test]
fn a_prize_moves_by_the_instructions_of_its_escrow() {
    // A token's raffle.
    let mut draw = Draw::new();
    let wallets = drawn(&mut draw);
    let raffle = draw.stored();
    let stranger = draw.test.stranger();
    let as_an_asset = claim_core_prize(&claim_core_prize_accounts(
        wallets[1].pubkey(),
        draw.raffle,
        raffle.prize_mint,
        None,
    ));
    assert_eq!(
        refused(&mut draw.test, as_an_asset, &[&wallets[1]]),
        u32::from(RaffleError::EscrowKindMismatch)
    );
    draw.test.set_time(EXPIRY);
    let as_an_asset = reclaim_core_prize(&reclaim_core_prize_accounts(
        stranger.pubkey(),
        draw.raffle,
        raffle.creator,
        raffle.prize_mint,
        None,
    ));
    assert_eq!(
        refused(&mut draw.test, as_an_asset, &[&stranger]),
        u32::from(RaffleError::EscrowKindMismatch)
    );

    // A Core raffle.
    let mut draw = Draw::new();
    let pig = pig_raffle(&mut draw, 1);
    let wallets = drawn(&mut draw);
    let stranger = draw.test.stranger();
    let as_a_token = claim_prize(&claim_prize_accounts(wallets[1].pubkey(), draw.raffle, pig));
    assert_eq!(
        refused_at(&mut draw.test, as_a_token, &[&wallets[1]], "prize_mint"),
        u32::from(ErrorCode::AccountOwnedByWrongProgram)
    );
    draw.test.set_time(EXPIRY);
    let as_a_token = reclaim_prize(&reclaim_prize_accounts(
        stranger.pubkey(),
        draw.raffle,
        draw.deployer.pubkey(),
        pig,
    ));
    assert_eq!(
        refused_at(&mut draw.test, as_a_token, &[&stranger], "prize_mint"),
        u32::from(ErrorCode::AccountOwnedByWrongProgram)
    );
    assert_eq!(core_owner(&draw.test, &pig), draw.raffle);
}

// Another account in the place of one of an instruction's own.

/// A copy of the raffle at another address, the account at `address`.
fn copy_of(test: &mut Test, address: &Pubkey) -> Pubkey {
    let copy = Keypair::new().pubkey();
    let account = test.svm.get_account(address).unwrap();
    test.svm.set_account(copy, account).unwrap();
    copy
}

/// Which of `instruction`'s accounts are passed as writable.
fn written(instruction: &Instruction) -> Vec<bool> {
    instruction
        .accounts
        .iter()
        .map(|meta| meta.is_writable)
        .collect()
}

/// `instruction` without the program among its accounts: it can't emit,
/// and fails in the runtime. `places` are where the program's address is,
/// its own place and an optional account's that isn't passed.
fn without_the_program(instruction: &Instruction, places: &[usize]) -> Instruction {
    let mut wrong = instruction.clone();
    for &place in places {
        assert_eq!(wrong.accounts[place].pubkey, raffles::ID);
        wrong.accounts[place].pubkey = mpl_core::ID;
    }
    wrong
}

/// Another account in the place of one of `claim_prize`'s own fails in
/// Anchor, before the program looks at the raffle, with the error for that
/// account by its name. The prize goes to the winner's associated token
/// account and nowhere else (spec E-S5). The winner's token account is
/// created before the other accounts' constraints are checked, so in its
/// place an address with nothing at it that isn't the winner's associated
/// one, or the account of another mint, fails in the runtime: the Associated
/// Token program is asked for an account that the claim didn't bring. The
/// accounts that the claim writes have to be passed as writable, and the
/// program has to be among them.
#[test]
fn another_account_in_the_place_of_one_of_the_claims_own_is_refused() {
    let mut draw = Draw::new();
    let other = draw.another_raffle(NONCE + 1);
    let wallets = drawn(&mut draw);
    let winner = wallets[1].insecure_clone();
    let mint = draw.stored().prize_mint;
    let other_mint = draw.test.raffle(&other).unwrap().prize_mint;
    let instruction = claim(&draw, &winner);
    let forged = copy_of(&mut draw.test, &draw.raffle);
    let stranger = draw.test.stranger().pubkey();
    let nobody = Keypair::new().pubkey();
    give(&mut draw.test, mint, wallets[0].pubkey(), 1);
    let raffles_other_account = other_token_account(&mut draw.test, mint, draw.raffle);
    let winners_other_account = other_token_account(&mut draw.test, mint, winner.pubkey());
    let escrow = pda::token_escrow(&draw.raffle, &mint).0;
    let creator_token = get_associated_token_address(&draw.deployer.pubkey(), &mint);

    for (place, in_its_place, name, error) in [
        (CLAIM_RAFFLE, forged, "raffle", ErrorCode::ConstraintSeeds),
        (
            CLAIM_RAFFLE,
            pda::config().0,
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            CLAIM_RAFFLE,
            stranger,
            "raffle",
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (
            CLAIM_RAFFLE,
            nobody,
            "raffle",
            ErrorCode::AccountNotInitialized,
        ),
        // Another raffle, whose prize is another mint.
        (
            CLAIM_RAFFLE,
            other,
            "prize_mint",
            ErrorCode::ConstraintAddress,
        ),
        (
            CLAIM_PRIZE_MINT,
            stranger,
            "prize_mint",
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (
            CLAIM_ESCROW,
            creator_token,
            "escrow",
            ErrorCode::ConstraintTokenOwner,
        ),
        (
            CLAIM_ESCROW,
            pda::token_escrow(&other, &other_mint).0,
            "escrow",
            ErrorCode::ConstraintTokenOwner,
        ),
        (
            CLAIM_ESCROW,
            raffles_other_account,
            "escrow",
            ErrorCode::ConstraintAssociated,
        ),
        (
            CLAIM_ESCROW,
            nobody,
            "escrow",
            ErrorCode::AccountNotInitialized,
        ),
        (
            CLAIM_WINNER_TOKEN,
            get_associated_token_address(&wallets[0].pubkey(), &mint),
            "winner_token",
            ErrorCode::ConstraintTokenOwner,
        ),
        (
            CLAIM_WINNER_TOKEN,
            escrow,
            "winner_token",
            ErrorCode::ConstraintTokenOwner,
        ),
        (
            CLAIM_WINNER_TOKEN,
            winners_other_account,
            "winner_token",
            ErrorCode::AccountNotAssociatedTokenAccount,
        ),
        (
            CLAIM_TOKEN_PROGRAM,
            mpl_core::ID,
            "token_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            CLAIM_ASSOCIATED_TOKEN_PROGRAM,
            mpl_core::ID,
            "associated_token_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            CLAIM_SYSTEM_PROGRAM,
            mpl_core::ID,
            "system_program",
            ErrorCode::InvalidProgramId,
        ),
        (
            CLAIM_EVENT_AUTHORITY,
            stranger,
            "event_authority",
            ErrorCode::ConstraintAddress,
        ),
    ] {
        let mut wrong = instruction.clone();
        assert_ne!(wrong.accounts[place].pubkey, in_its_place);
        wrong.accounts[place].pubkey = in_its_place;
        assert_eq!(
            refused_at(&mut draw.test, wrong, &[&winner], name),
            u32::from(error),
            "{name}: {in_its_place}"
        );
    }
    for (place, in_its_place) in [(CLAIM_WINNER_TOKEN, nobody), (CLAIM_PRIZE_MINT, other_mint)] {
        let mut wrong = instruction.clone();
        wrong.accounts[place].pubkey = in_its_place;
        assert_eq!(
            fail(&mut draw.test, wrong, &[&winner]).err,
            TransactionError::InstructionError(0, InstructionError::MissingAccount),
            "{in_its_place}"
        );
    }

    // What the claim writes: the winner, which pays for its token account,
    // the raffle, the escrow and the winner's token account.
    assert_eq!(
        written(&instruction),
        [true, true, false, true, true, false, false, false, false, false]
    );
    for (place, name) in [(CLAIM_RAFFLE, "raffle"), (CLAIM_ESCROW, "escrow")] {
        let mut read_only = instruction.clone();
        read_only.accounts[place].is_writable = false;
        assert_eq!(
            refused_at(&mut draw.test, read_only, &[&winner], name),
            u32::from(ErrorCode::ConstraintMut)
        );
    }
    // While the winner's token account is to be created, the system program
    // is asked to create it, at the winner's cost: the runtime refuses that
    // to an account that isn't writable.
    for place in [CLAIM_WINNER, CLAIM_WINNER_TOKEN] {
        let mut read_only = instruction.clone();
        read_only.accounts[place].is_writable = false;
        assert_eq!(
            fail(&mut draw.test, read_only, &[&winner]).err,
            TransactionError::InstructionError(0, InstructionError::PrivilegeEscalation)
        );
    }
    assert_eq!(
        fail(
            &mut draw.test,
            without_the_program(&instruction, &[CLAIM_PROGRAM]),
            &[&winner]
        )
        .err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );
    // Once it exists, Anchor refuses either.
    give(&mut draw.test, mint, winner.pubkey(), 1);
    for (place, name) in [
        (CLAIM_WINNER, "winner"),
        (CLAIM_WINNER_TOKEN, "winner_token"),
    ] {
        let mut read_only = instruction.clone();
        read_only.accounts[place].is_writable = false;
        assert_eq!(
            refused_at(&mut draw.test, read_only, &[&winner], name),
            u32::from(ErrorCode::ConstraintMut)
        );
    }

    draw.test.send(&[instruction], &[&winner]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Settled);
}

/// The same for `reclaim_prize`. The creator's token account is created or
/// checked first, against the account in `creator`'s place: a creator that
/// isn't the raffle's fails there, where its token account isn't the one
/// passed, or else as an account that isn't at its address.
#[test]
fn another_account_in_the_place_of_one_of_the_reclaims_own_is_refused() {
    let mut draw = Draw::new();
    let created = draw.stored();
    let mint = created.prize_mint;
    let stranger = draw.test.stranger();
    give(&mut draw.test, mint, stranger.pubkey(), 1);
    let creators = other_token_account(&mut draw.test, mint, created.creator);
    draw.test.set_time(END);
    let instruction = reclaim(&draw, &stranger);
    let forged = copy_of(&mut draw.test, &draw.raffle);
    let nobody = Keypair::new().pubkey();
    let strangers = get_associated_token_address(&stranger.pubkey(), &mint);

    for (place, in_its_place, name, error) in [
        (RECLAIM_RAFFLE, forged, "raffle", ErrorCode::ConstraintSeeds),
        (
            RECLAIM_RAFFLE,
            pda::config().0,
            "raffle",
            ErrorCode::AccountDiscriminatorMismatch,
        ),
        (
            RECLAIM_RAFFLE,
            nobody,
            "raffle",
            ErrorCode::AccountNotInitialized,
        ),
        (
            RECLAIM_CREATOR,
            stranger.pubkey(),
            "creator_token",
            ErrorCode::ConstraintTokenOwner,
        ),
        (
            RECLAIM_PRIZE_MINT,
            stranger.pubkey(),
            "prize_mint",
            ErrorCode::AccountOwnedByWrongProgram,
        ),
        (
            RECLAIM_ESCROW,
            strangers,
            "escrow",
            ErrorCode::ConstraintTokenOwner,
        ),
        (
            RECLAIM_ESCROW,
            nobody,
            "escrow",
            ErrorCode::AccountNotInitialized,
        ),
        (
            RECLAIM_CREATOR_TOKEN,
            strangers,
            "creator_token",
            ErrorCode::ConstraintTokenOwner,
        ),
        (
            RECLAIM_CREATOR_TOKEN,
            creators,
            "creator_token",
            ErrorCode::AccountNotAssociatedTokenAccount,
        ),
        (
            RECLAIM_EVENT_AUTHORITY,
            stranger.pubkey(),
            "event_authority",
            ErrorCode::ConstraintAddress,
        ),
    ] {
        let mut wrong = instruction.clone();
        assert_ne!(wrong.accounts[place].pubkey, in_its_place);
        wrong.accounts[place].pubkey = in_its_place;
        assert_eq!(
            refused_at(&mut draw.test, wrong, &[&stranger], name),
            u32::from(error),
            "{name}: {in_its_place}"
        );
    }
    let mut elsewhere = instruction.clone();
    elsewhere.accounts[RECLAIM_CREATOR_TOKEN].pubkey = nobody;
    assert_eq!(
        fail(&mut draw.test, elsewhere, &[&stranger]).err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );

    // What the reclaim writes: the caller, which pays for a creator's token
    // account that is gone, the raffle, the escrow and that account.
    assert_eq!(
        written(&instruction),
        [true, true, false, false, true, true, false, false, false, false, false]
    );
    for (place, name) in [
        (RECLAIM_CALLER, "caller"),
        (RECLAIM_RAFFLE, "raffle"),
        (RECLAIM_ESCROW, "escrow"),
        (RECLAIM_CREATOR_TOKEN, "creator_token"),
    ] {
        let mut read_only = instruction.clone();
        read_only.accounts[place].is_writable = false;
        assert_eq!(
            refused_at(&mut draw.test, read_only, &[&stranger], name),
            u32::from(ErrorCode::ConstraintMut)
        );
    }
    assert_eq!(
        fail(
            &mut draw.test,
            without_the_program(&instruction, &[RECLAIM_PROGRAM]),
            &[&stranger]
        )
        .err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount)
    );

    draw.test.send(&[instruction], &[&stranger]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Settled);
}

/// The same for the two Core instructions: the raffle, the asset, which is
/// the raffle's own `prize_mint`, the creator, which is its own `creator`,
/// mpl-core, and the event authority. What each writes has to be passed as
/// writable: the signer, which is mpl-core's payer, the raffle and the
/// asset. Without the program among their accounts they can't emit.
#[test]
fn another_account_in_the_place_of_one_of_the_core_instructions_own_is_refused() {
    let mut draw = Draw::new();
    let pig = pig_raffle(&mut draw, 1);
    let wallets = drawn(&mut draw);
    let winner = wallets[1].insecure_clone();
    let stranger = draw.test.stranger();
    let forged = copy_of(&mut draw.test, &draw.raffle);
    let nobody = Keypair::new().pubkey();
    let stray = core_collection_asset(&mut draw.test, draw.collection, draw.raffle);
    let claimed = claim_asset(&draw, &winner);
    let reclaimed = reclaim_asset(&draw, &stranger);

    for (instruction, signer, cases) in [
        (
            &claimed,
            &winner,
            vec![
                (
                    CORE_CLAIM_RAFFLE,
                    forged,
                    "raffle",
                    ErrorCode::ConstraintSeeds,
                ),
                (
                    CORE_CLAIM_RAFFLE,
                    pda::config().0,
                    "raffle",
                    ErrorCode::AccountDiscriminatorMismatch,
                ),
                (
                    CORE_CLAIM_RAFFLE,
                    nobody,
                    "raffle",
                    ErrorCode::AccountNotInitialized,
                ),
                (
                    CORE_CLAIM_PRIZE_ASSET,
                    stray,
                    "prize_asset",
                    ErrorCode::ConstraintAddress,
                ),
                (
                    CORE_CLAIM_MPL_CORE_PROGRAM,
                    spl_token::ID,
                    "mpl_core_program",
                    ErrorCode::InvalidProgramId,
                ),
                (
                    CORE_CLAIM_EVENT_AUTHORITY,
                    stranger.pubkey(),
                    "event_authority",
                    ErrorCode::ConstraintAddress,
                ),
            ],
        ),
        (
            &reclaimed,
            &stranger,
            vec![
                (
                    CORE_RECLAIM_RAFFLE,
                    forged,
                    "raffle",
                    ErrorCode::ConstraintSeeds,
                ),
                (
                    CORE_RECLAIM_CREATOR,
                    stranger.pubkey(),
                    "creator",
                    ErrorCode::ConstraintAddress,
                ),
                (
                    CORE_RECLAIM_PRIZE_ASSET,
                    nobody,
                    "prize_asset",
                    ErrorCode::ConstraintAddress,
                ),
            ],
        ),
    ] {
        for (place, in_its_place, name, error) in cases {
            let mut wrong = instruction.clone();
            assert_ne!(wrong.accounts[place].pubkey, in_its_place);
            wrong.accounts[place].pubkey = in_its_place;
            assert_eq!(
                refused_at(&mut draw.test, wrong, &[signer], name),
                u32::from(error),
                "{name}: {in_its_place}"
            );
        }
    }

    assert_eq!(
        written(&claimed),
        [true, true, true, false, false, false, false, false]
    );
    assert_eq!(
        written(&reclaimed),
        [true, true, false, true, false, false, false, false, false]
    );
    for (instruction, signer, places) in [
        (
            &claimed,
            &winner,
            [
                (0, "winner"),
                (CORE_CLAIM_RAFFLE, "raffle"),
                (CORE_CLAIM_PRIZE_ASSET, "prize_asset"),
            ],
        ),
        (
            &reclaimed,
            &stranger,
            [
                (0, "caller"),
                (CORE_RECLAIM_RAFFLE, "raffle"),
                (CORE_RECLAIM_PRIZE_ASSET, "prize_asset"),
            ],
        ),
    ] {
        for (place, name) in places {
            let mut read_only = instruction.clone();
            read_only.accounts[place].is_writable = false;
            assert_eq!(
                refused_at(&mut draw.test, read_only, &[signer], name),
                u32::from(ErrorCode::ConstraintMut),
                "{name}"
            );
        }
    }
    // Each where it would go through: the claim within the window, and the
    // reclaim once it has closed.
    for (instruction, signer, place, now) in [
        (&claimed, &winner, CORE_CLAIM_PROGRAM, DRAWN_AT),
        (&reclaimed, &stranger, CORE_RECLAIM_PROGRAM, EXPIRY),
    ] {
        draw.test.set_time(now);
        assert_eq!(
            fail(
                &mut draw.test,
                without_the_program(instruction, &[place]),
                &[signer]
            )
            .err,
            TransactionError::InstructionError(0, InstructionError::MissingAccount)
        );
    }

    draw.test.send(&[reclaimed], &[&stranger]);
    assert_eq!(core_owner(&draw.test, &pig), draw.deployer.pubkey());
}

// The order of the checks.

/// A claim with several things wrong fails at the first of them, in the
/// order of section 3 of the document. Anchor creates the winner's token
/// account first, at the signer's cost: a signer that can't pay for it gets
/// the system program's error before anything else is looked at. Then
/// Anchor's checks of the other accounts, then the raffle's escrow, its
/// state, the winner and the claim window, and last the Token program,
/// which refuses a frozen escrow.
#[test]
fn a_claims_checks_come_in_the_documented_order() {
    let mut draw = Draw::new();
    // The payer is the token's issuer, which can freeze its accounts.
    let mint = plain_token(&mut draw.test, 0, 10);
    give(&mut draw.test, mint, draw.deployer.pubkey(), 1);
    token_raffle(&mut draw, 1, mint, 1);
    let wallets = drawn(&mut draw);
    let winner = wallets[1].insecure_clone();
    let escrow = pda::token_escrow(&draw.raffle, &mint).0;
    let poor = Keypair::new();
    draw.test.svm.airdrop(&poor.pubkey(), 1_000_000).unwrap();
    let stranger = draw.test.stranger();
    // The raffle and the escrow read-only, the raffle Active, the clock at
    // claim expiry, the escrow frozen, and a signer that can't pay.
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Active.into());
    draw.test.set_time(EXPIRY);
    freeze(&mut draw.test, mint, escrow);
    let by = |draw: &Draw, signer: &Keypair| {
        let mut wrong = claim(draw, signer);
        wrong.accounts[CLAIM_RAFFLE].is_writable = false;
        wrong.accounts[CLAIM_ESCROW].is_writable = false;
        wrong
    };

    let poors = by(&draw, &poor);
    assert_eq!(
        refused_by(&mut draw.test, poors, &[&poor], system_program::ID),
        1
    );
    let mut wrong = by(&draw, &winner);
    assert_eq!(
        refused_at(&mut draw.test, wrong.clone(), &[&winner], "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );
    wrong.accounts[CLAIM_RAFFLE].is_writable = true;
    assert_eq!(
        refused_at(&mut draw.test, wrong.clone(), &[&winner], "escrow"),
        u32::from(ErrorCode::ConstraintMut)
    );
    wrong.accounts[CLAIM_ESCROW].is_writable = true;
    assert_eq!(
        refused(&mut draw.test, wrong.clone(), &[&winner]),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Drawn.into());
    let not_the_winner = claim(&draw, &stranger);
    assert_eq!(
        refused(&mut draw.test, not_the_winner, &[&stranger]),
        u32::from(RaffleError::NotWinner)
    );
    assert_eq!(
        refused(&mut draw.test, wrong.clone(), &[&winner]),
        u32::from(RaffleError::ClaimWindowClosed)
    );
    draw.test.set_time(EXPIRY - 1);
    assert_eq!(
        refused_by(&mut draw.test, wrong.clone(), &[&winner], spl_token::ID),
        17
    );
    let payer = draw.test.payer.pubkey();
    let thaw =
        spl_token::instruction::thaw_account(&spl_token::ID, &escrow, &mint, &payer, &[]).unwrap();
    draw.test.send(&[thaw], &[]);

    draw.test.send(&[wrong], &[&winner]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Settled);
}

/// A reclaim with several things wrong fails at the first of them, in the
/// order of section 3: Anchor's checks of the accounts, then the raffle's
/// escrow, its prize, its state and what the state asks.
#[test]
fn a_reclaims_checks_come_in_the_documented_order() {
    let mut draw = Draw::new();
    let stranger = draw.test.stranger();
    let mint = draw.stored().prize_mint;
    give(&mut draw.test, mint, stranger.pubkey(), 1);
    // The caller, the raffle and the escrow read-only, another creator,
    // the prize out, the raffle Drawing, and the clock before its end.
    draw.edit_raffle(|raffle| {
        raffle.state = RaffleState::Drawing.into();
        raffle.prize_out = true;
    });
    let right = reclaim(&draw, &stranger);
    let mut wrong = right.clone();
    for place in [RECLAIM_CALLER, RECLAIM_RAFFLE, RECLAIM_ESCROW] {
        wrong.accounts[place].is_writable = false;
    }
    wrong.accounts[RECLAIM_CREATOR].pubkey = stranger.pubkey();
    wrong.accounts[RECLAIM_CREATOR_TOKEN].pubkey =
        get_associated_token_address(&stranger.pubkey(), &mint);

    for (place, name) in [
        (RECLAIM_CALLER, "caller"),
        (RECLAIM_RAFFLE, "raffle"),
        (RECLAIM_CREATOR, "creator"),
        (RECLAIM_ESCROW, "escrow"),
    ] {
        let error = match name {
            "creator" => ErrorCode::ConstraintAddress,
            _ => ErrorCode::ConstraintMut,
        };
        assert_eq!(
            refused_at(&mut draw.test, wrong.clone(), &[&stranger], name),
            u32::from(error),
            "{name}"
        );
        wrong.accounts[place] = right.accounts[place].clone();
        if name == "creator" {
            wrong.accounts[RECLAIM_CREATOR_TOKEN] = right.accounts[RECLAIM_CREATOR_TOKEN].clone();
        }
    }
    assert_eq!(wrong, right);
    assert_eq!(
        refused(&mut draw.test, right.clone(), &[&stranger]),
        u32::from(RaffleError::PrizeOut)
    );
    draw.edit_raffle(|raffle| raffle.prize_out = false);
    assert_eq!(
        refused(&mut draw.test, right.clone(), &[&stranger]),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.edit_raffle(|raffle| {
        raffle.state = RaffleState::Active.into();
        raffle.total_entries = 1;
    });
    assert_eq!(
        refused(&mut draw.test, right.clone(), &[&stranger]),
        u32::from(RaffleError::RaffleNotEnded)
    );
    draw.test.set_time(END);
    assert_eq!(
        refused(&mut draw.test, right.clone(), &[&stranger]),
        u32::from(RaffleError::RaffleHasEntries)
    );
    draw.edit_raffle(|raffle| raffle.total_entries = 0);

    draw.test.send(&[right], &[&stranger]);
    assert_eq!(draw.stored().state().unwrap(), RaffleState::Settled);
}

/// The two Core instructions check in the same order, and mpl-core comes
/// last: a claim's state, its winner and its window, and a reclaim's prize,
/// before mpl-core sees the collection.
#[test]
fn the_core_instructions_checks_come_in_the_documented_order() {
    let mut draw = Draw::new();
    let pig = pig_raffle(&mut draw, 1);
    let wallets = drawn(&mut draw);
    let winner = wallets[1].insecure_clone();
    let stranger = draw.test.stranger();
    let other = core_collection(&mut draw.test);
    let stray = core_collection_asset(&mut draw.test, draw.collection, draw.raffle);
    draw.edit_raffle(|raffle| raffle.escrow_kind = EscrowKind::Token.into());
    draw.test.set_time(EXPIRY);
    // The raffle read-only, another asset in the prize's place, read-only
    // too, the escrow kind a token's, the clock at claim expiry, and another
    // collection.
    let right = claim_asset(&draw, &winner);
    let mut wrong = right.clone();
    wrong.accounts[CORE_CLAIM_RAFFLE].is_writable = false;
    wrong.accounts[CORE_CLAIM_PRIZE_ASSET].pubkey = stray;
    wrong.accounts[CORE_CLAIM_PRIZE_ASSET].is_writable = false;
    wrong.accounts[CORE_CLAIM_PRIZE_COLLECTION].pubkey = other;

    assert_eq!(
        refused_at(&mut draw.test, wrong.clone(), &[&winner], "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );
    wrong.accounts[CORE_CLAIM_RAFFLE].is_writable = true;
    for error in [ErrorCode::ConstraintMut, ErrorCode::ConstraintAddress] {
        assert_eq!(
            refused_at(&mut draw.test, wrong.clone(), &[&winner], "prize_asset"),
            u32::from(error)
        );
        wrong.accounts[CORE_CLAIM_PRIZE_ASSET].is_writable = true;
    }
    wrong.accounts[CORE_CLAIM_PRIZE_ASSET].pubkey = right.accounts[CORE_CLAIM_PRIZE_ASSET].pubkey;
    assert_eq!(
        refused(&mut draw.test, wrong.clone(), &[&winner]),
        u32::from(RaffleError::EscrowKindMismatch)
    );
    draw.edit_raffle(|raffle| {
        raffle.escrow_kind = EscrowKind::Core.into();
        raffle.state = RaffleState::Active.into();
    });
    assert_eq!(
        refused(&mut draw.test, wrong.clone(), &[&winner]),
        u32::from(RaffleError::InvalidTransition)
    );
    draw.edit_raffle(|raffle| raffle.state = RaffleState::Drawn.into());
    let mut not_the_winner = claim_asset(&draw, &stranger);
    not_the_winner.accounts[CORE_CLAIM_PRIZE_COLLECTION].pubkey = other;
    assert_eq!(
        refused(&mut draw.test, not_the_winner, &[&stranger]),
        u32::from(RaffleError::NotWinner)
    );
    assert_eq!(
        refused(&mut draw.test, wrong.clone(), &[&winner]),
        u32::from(RaffleError::ClaimWindowClosed)
    );
    draw.test.set_time(EXPIRY - 1);
    assert_eq!(
        refused_by(&mut draw.test, wrong, &[&winner], mpl_core::ID),
        MplCoreError::InvalidCollection as u32
    );

    // The reclaim: its prize before its state, and the window before
    // mpl-core.
    draw.edit_raffle(|raffle| raffle.prize_out = true);
    let mut wrong = reclaim_asset(&draw, &stranger);
    wrong.accounts[CORE_RECLAIM_PRIZE_COLLECTION].pubkey = other;
    assert_eq!(
        refused(&mut draw.test, wrong.clone(), &[&stranger]),
        u32::from(RaffleError::PrizeOut)
    );
    draw.edit_raffle(|raffle| raffle.prize_out = false);
    assert_eq!(
        refused(&mut draw.test, wrong.clone(), &[&stranger]),
        u32::from(RaffleError::ClaimWindowOpen)
    );
    draw.test.set_time(EXPIRY);
    assert_eq!(
        refused_by(&mut draw.test, wrong, &[&stranger], mpl_core::ID),
        MplCoreError::InvalidCollection as u32
    );

    let right = reclaim_asset(&draw, &stranger);
    draw.test.send(&[right], &[&stranger]);
    assert_eq!(core_owner(&draw.test, &pig), draw.deployer.pubkey());
}

// What each costs.

/// What the compute budget has to cover of each of the four with its
/// addresses found at the first try: well above what the tests see. An
/// instruction has 200,000 units by default.
const FOUND_AT_ONCE_BAR: u64 = 50_000;

/// Each of the four fits a transaction with room to spare, as its signer
/// sends it and pays its fee, also behind the two instructions of a priority
/// fee, and the compute an instruction has by default.
///
/// A token's claim and reclaim search for the escrow's address and for the
/// address of the token account the prize goes to: 1,500 units for each
/// further try (`UNITS_PER_TRY`). Where that account is created, Anchor and
/// the Associated Token program search for its address three times between
/// them. How many tries each takes differs from one raffle and one wallet to
/// the next, so the test takes them out by the bumps before it compares
/// anything. The Core ones search for nothing.
#[test]
fn each_fits_a_transaction_and_the_default_compute_budget() {
    let [limit, price] = priority_fee(200_000, 1_000);
    let size = |test: &Test, instructions: &[Instruction]| {
        let message = Message::new_with_blockhash(
            instructions,
            Some(&test.payer.pubkey()),
            &test.svm.latest_blockhash(),
        );
        wire_size(&message)
    };
    // `instruction`'s size alone and behind a priority fee, and the compute
    // it used, sent with that fee: the signer pays.
    let measure = |draw: &mut Draw, signer: &Keypair, instruction: Instruction| {
        draw.test.payer = signer.insecure_clone();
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
    // The further tries of the associated token account of `owner` for
    // `mint`.
    let tries = |owner: &Pubkey, mint: &Pubkey| {
        let (_, bump) = pda::token_escrow(owner, mint);
        u64::from(u8::MAX - bump)
    };

    // A claim that creates the winner's token account.
    let mut draw = Draw::new();
    let wallets = drawn(&mut draw);
    let mint = draw.stored().prize_mint;
    let instruction = claim(&draw, &wallets[1]);
    let (claim_sizes, units) = measure(&mut draw, &wallets[1], instruction);
    let further = tries(&draw.raffle, &mint) + 3 * tries(&wallets[1].pubkey(), &mint);
    let claim_units = units - UNITS_PER_TRY * further;
    // A reclaim to the creator's token account, which is there.
    let mut draw = Draw::new();
    draw.test.set_time(END);
    let created = draw.stored();
    let stranger = draw.test.stranger();
    let instruction = reclaim(&draw, &stranger);
    let (reclaim_sizes, units) = measure(&mut draw, &stranger, instruction);
    let further =
        tries(&draw.raffle, &created.prize_mint) + tries(&created.creator, &created.prize_mint);
    let reclaim_units = units - UNITS_PER_TRY * further;
    // The Core ones, with the collection that the asset names.
    let mut draw = Draw::new();
    pig_raffle(&mut draw, 1);
    let wallets = drawn(&mut draw);
    let instruction = claim_asset(&draw, &wallets[1]);
    let (core_claim_sizes, core_claim_units) = measure(&mut draw, &wallets[1], instruction);
    let mut draw = Draw::new();
    pig_raffle(&mut draw, 1);
    draw.test.set_time(END);
    let stranger = draw.test.stranger();
    let instruction = reclaim_asset(&draw, &stranger);
    let (core_reclaim_sizes, core_reclaim_units) = measure(&mut draw, &stranger, instruction);

    println!(
        "claim_prize {claim_units}, reclaim_prize {reclaim_units}, claim_core_prize \
         {core_claim_units}, reclaim_core_prize {core_reclaim_units} units, found at once"
    );
    // The figures docs/instructions.md gives.
    for (name, sizes, expected, units) in [
        ("claim_prize", claim_sizes, (8, 443, 495), claim_units),
        ("reclaim_prize", reclaim_sizes, (8, 476, 528), reclaim_units),
        (
            "claim_core_prize",
            core_claim_sizes,
            (8, 377, 429),
            core_claim_units,
        ),
        (
            "reclaim_core_prize",
            core_reclaim_sizes,
            (8, 410, 462),
            core_reclaim_units,
        ),
    ] {
        assert_eq!(sizes, expected, "{name}");
        assert!(units < FOUND_AT_ONCE_BAR, "{name}: {units}");
        let about = grouped(usize::try_from((units + 50) / 100 * 100).unwrap());
        for figure in [
            format!("`{name}`'s data is {} bytes", sizes.0),
            format!(
                "{} bytes of the {} a transaction has, and {} with a priority fee",
                sizes.1,
                grouped(MAX_TRANSACTION_BYTES),
                sizes.2
            ),
            format!("about {about} compute units"),
        ] {
            assert!(section_of(name).contains(&figure), "{name}: {figure}");
        }
    }
    let spare = (200_000 - FOUND_AT_ONCE_BAR) / UNITS_PER_TRY;
    assert_eq!(spare, 100);
    for name in ["claim_prize", "reclaim_prize"] {
        let figure = format!("room for {spare} further tries");
        assert!(section_of(name).contains(&figure), "{name}: {figure}");
    }
}
