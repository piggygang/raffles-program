//! A raffle's whole life, from its create to its close (spec §7, §9), as the
//! crank and the app take it on a cluster, and the edge cases of spec §11
//! that run through several of its instructions: an entrant that sells the
//! pigs it entered (E-E8), and a pause in the middle of it all (E-A3).
//! docs/edge-cases.md names the tests of every row.
//!
//! The raffles are `draw.rs`'s, in a VM that runs ORAO's own program, whose
//! answers the tests give with keys of their own (`orao.rs`). Their creator
//! is the config's authority, the deployer, and their entrants enter pigs of
//! the raffle's Core collection.

use {
    crate::{
        close::{claim, close, enter, every_account, Entrant, DRAWN_AT},
        create::{allowlist, rent, DAY, NONCE, NOW},
        draw::{Draw, END, FULFILLED_SPACE},
        harness::{
            claim_entries, close_raffle, close_raffle_accounts, reclaim_prize,
            reclaim_prize_accounts, Nft, Sent, Test, PIGGY_GANG,
        },
        metaplex::{core_collection_asset, core_owner, core_transfer, give, token},
        orao::Orao,
        prize::token_raffle,
    },
    anchor_lang::solana_program::{instruction::Instruction, program_pack::Pack},
    anchor_spl::{associated_token::get_associated_token_address, token::spl_token},
    raffles::{
        constants::VRF_REQUEST_FEE_LAMPORTS,
        error::RaffleError,
        events::{DrawRequested, EntryAccountsClosed, PrizeClaimed, RaffleClosed, WinnerDrawn},
        state::{EntryRange, PrizeKind, RaffleState},
    },
    raffles_client::pda,
    solana_keypair::Keypair,
    solana_signer::Signer,
};

/// `instruction`, sent by `crank` and signed by nobody else: the crank pays
/// the transaction's fee, as whoever cranks a raffle on a cluster does.
fn cranked(draw: &mut Draw, crank: &Keypair, instruction: Instruction) -> Sent {
    let payer = std::mem::replace(&mut draw.test.payer, crank.insecure_clone());
    let sent = draw.test.send(&[instruction], &[]);
    draw.test.payer = payer;
    sent
}

/// The close of the raffle, whose prize is a token, with its escrow and its
/// vault.
fn close_it(draw: &Draw) -> Instruction {
    let raffle = draw.stored();
    close_raffle(&close_raffle_accounts(
        draw.raffle,
        raffle.creator,
        raffle.prize_mint,
    ))
}

/// The state the raffle is in.
fn state(draw: &Draw) -> RaffleState {
    draw.stored().state().unwrap()
}

/// Spec §7 and §9: a raffle's whole life, which PIG-155 runs on devnet. Its
/// creator creates it with its prize in escrow and its draw paid for, and
/// three wallets enter it. Once it has ended, a crank, which is anyone (spec
/// E-D2), requests its draw, ORAO answers, and the crank records the winner.
/// The winner claims the prize, and the crank closes the entry accounts, then
/// the raffle. Each step moves the raffle to the state spec §7 gives it, and
/// at the end none of its accounts is left: the Raffle, its escrow and its
/// vault, the positions and the receipts.
///
/// At today's rent and mainnet's ORAO fee, nobody is out of pocket then but
/// the creator, by the prize and by what its draw cost. Each entrant has
/// back every lamport it fronted (spec §2, Invariant 1), the winner holds the
/// prize in a token account of its own, and the crank paid its transactions'
/// fees and nothing else. The other transactions' fees are the payer's here,
/// another key.
#[test]
fn a_raffle_lives_from_its_create_to_its_close() {
    let mut test = Test::new();
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let mut draw = Draw::on(test);
    Orao::set_fee(&mut draw.test, VRF_REQUEST_FEE_LAMPORTS);
    let creator = draw.deployer.insecure_clone();
    let mint = token(&mut draw.test, 6);
    give(&mut draw.test, mint, creator.pubkey(), 100);
    allowlist(&mut draw.test, &creator, PrizeKind::Mint, mint);
    let crank = draw.test.stranger();
    let wallets = [(); 3].map(|()| draw.test.stranger());
    let creators = draw.test.lamports(&creator.pubkey());
    let cranks = draw.test.lamports(&crank.pubkey());
    let balances = wallets
        .each_ref()
        .map(|wallet| draw.test.lamports(&wallet.pubkey()));
    let mut fees = 0;

    // The create: the prize goes into the raffle's escrow, and the draw fee
    // into its vault.
    let raffle = token_raffle(&mut draw, NONCE + 1, mint, 100);
    let (escrow, _) = pda::token_escrow(&raffle, &mint);
    let (vault, _) = pda::vault(&raffle);
    assert_eq!(state(&draw), RaffleState::Active);
    assert_eq!(draw.test.tokens(&escrow), 100);
    assert_eq!(draw.test.lamports(&vault), draw.test.draw_fee());

    // Three wallets enter, with 2, 3 and 4 pigs, for entries 0 to 8. Each
    // fronts the rent of its position and of a receipt for each pig.
    let entrants: Vec<Entrant> = wallets
        .into_iter()
        .zip([2, 3, 4])
        .map(|(wallet, pigs)| {
            let pigs = draw.claim_in(raffle, &wallet, pigs);
            Entrant { wallet, pigs }
        })
        .collect();
    assert_eq!(draw.stored().total_entries, 9);

    // At its end the crank requests the draw, which the raffle's vault pays
    // ORAO for.
    draw.test.set_time(END);
    let slot = draw.newest_slot();
    let instruction = draw.instruction(slot);
    let sent = cranked(&mut draw, &crank, instruction);
    fees += sent.meta.fee;
    let requested: DrawRequested = sent.event();
    assert_eq!((requested.raffle, requested.total_entries), (raffle, 9));
    assert_eq!(state(&draw), RaffleState::Drawing);

    // ORAO answers with entry 3, the second wallet's, and the crank records
    // the winner. The claim window opens.
    draw.test.set_time(DRAWN_AT);
    draw.answer_drawing(3);
    let winner = entrants[1].wallet.insecure_clone();
    let instruction = draw.fulfill(&winner);
    let sent = cranked(&mut draw, &crank, instruction);
    fees += sent.meta.fee;
    let drawn: WinnerDrawn = sent.event();
    assert_eq!((drawn.winner, drawn.winner_index), (winner.pubkey(), 3));
    assert_eq!(state(&draw), RaffleState::Drawn);

    // A day later the winner claims the prize, into its associated token
    // account, which it pays for. The raffle is Settled.
    draw.test.set_time(DRAWN_AT + DAY);
    let instruction = claim(&draw, &winner);
    let claimed: PrizeClaimed = draw.test.send(&[instruction], &[&winner]).event();
    assert_eq!((claimed.winner, claimed.amount), (winner.pubkey(), 100));
    assert_eq!(state(&draw), RaffleState::Settled);

    // The crank closes the 3 positions and the 9 receipts, then the raffle
    // with its escrow and its vault.
    let closes = every_account(&draw, &entrants);
    assert_eq!(closes.len(), 12);
    let instruction = close(&draw, &closes);
    let sent = cranked(&mut draw, &crank, instruction);
    fees += sent.meta.fee;
    let closed: EntryAccountsClosed = sent.event();
    assert_eq!(closed.open_entry_accounts, 0);
    let instruction = close_it(&draw);
    let sent = cranked(&mut draw, &crank, instruction);
    fees += sent.meta.fee;
    assert_eq!(
        sent.event::<RaffleClosed>(),
        RaffleClosed {
            raffle,
            creator: creator.pubkey(),
        }
    );

    // Nothing of the raffle is left.
    let accounts = [raffle, escrow, vault]
        .into_iter()
        .chain(closes.iter().map(|&(entry, _)| entry));
    for address in accounts {
        assert!(draw.test.svm.get_account(&address).is_none(), "{address}");
    }
    // Every entrant has back what it had before it entered, but for the
    // winner's token account, which holds the prize: the winner fronted its
    // rent, and has it back once it closes the account.
    let token_account = rent(&draw.test, spl_token::state::Account::LEN);
    for (entrant, balance) in entrants.iter().zip(balances) {
        let kept = if entrant.key() == winner.pubkey() {
            token_account
        } else {
            0
        };
        assert_eq!(draw.test.lamports(&entrant.key()), balance - kept);
    }
    let winners = get_associated_token_address(&winner.pubkey(), &mint);
    assert_eq!(
        (draw.test.tokens(&winners), draw.test.lamports(&winners)),
        (100, token_account)
    );
    // The creator is out of the prize, and of what its draw cost: ORAO's fee
    // for the one request, and the rent that the request's account keeps.
    let creators_tokens = get_associated_token_address(&creator.pubkey(), &mint);
    assert_eq!(draw.test.tokens(&creators_tokens), 0);
    assert_eq!(
        creators - draw.test.lamports(&creator.pubkey()),
        VRF_REQUEST_FEE_LAMPORTS + rent(&draw.test, FULFILLED_SPACE)
    );
    // The crank paid the fees of its four transactions, and nothing else.
    assert_eq!(fees, 4 * 5_000);
    assert_eq!(cranks - draw.test.lamports(&crank.pubkey()), fees);
}

/// Spec E-A3 and §10's pause matrix: a pause in the middle of a raffle
/// freezes its progression, and nothing else. While the program is paused
/// the raffle takes no claim and no request, and what was entered stands.
/// Its end comes all the same: the pause gives nobody more time to enter,
/// and once it is lifted the draw is requested at once.
///
/// Paused again while the draw is in flight, nothing that is anybody's is
/// held back (spec D13). Anyone records the winner, whose answer is out, the
/// winner claims the prize, and anyone closes the entry accounts and the
/// raffle. A raffle that ended without an entry has its prize back, and
/// closes too.
#[test]
fn a_pause_mid_raffle_freezes_its_progression_and_holds_nothing_back() {
    let mut draw = Draw::new();
    let first = draw.raffle;
    let empty = draw.another_raffle(NONCE + 1);
    let entrants = [enter(&mut draw, 2), enter(&mut draw, 3)];
    let late = draw.test.stranger();
    let pig = core_collection_asset(&mut draw.test, draw.collection, late.pubkey());
    let late_claim = claim_entries(late.pubkey(), first, &[Nft::asset(PIGGY_GANG, &pig)]);
    let entered = draw.stored();
    let paused = u32::from(RaffleError::Paused);

    // A day in, the authority pauses the program.
    draw.test.set_time(NOW + DAY);
    draw.pause(true);

    // The raffle takes no claim, and what was entered stands.
    assert_eq!(
        draw.test
            .send_err(std::slice::from_ref(&late_claim), &[&late]),
        paused
    );
    assert_eq!(draw.stored(), entered);
    for entrant in &entrants {
        let position = draw.test.entry_position(&first, &entrant.key()).unwrap();
        assert_eq!(usize::from(position.entries_claimed), entrant.pigs.len());
    }
    // Its end comes through the pause, where it always was, and the draw
    // waits.
    draw.test.set_time(END);
    assert_eq!(draw.stored().end_ts, END);
    let slot = draw.newest_slot();
    let request = draw.instruction(slot);
    assert_eq!(draw.refused(request), paused);
    // Funds-out is open: the raffle that ended without an entry has its
    // prize back.
    let stranger = draw.test.stranger();
    let mint = draw.test.raffle(&empty).unwrap().prize_mint;
    let reclaim = reclaim_prize(&reclaim_prize_accounts(
        stranger.pubkey(),
        empty,
        draw.deployer.pubkey(),
        mint,
    ));
    draw.test.send(&[reclaim], &[&stranger]);
    let returned = draw.test.raffle(&empty).unwrap();
    assert_eq!(
        (returned.state().unwrap(), returned.prize_out),
        (RaffleState::Settled, true)
    );

    // Lifted, the pause has given nobody more time: the late claim finds the
    // raffle ended, and the draw is requested at once.
    draw.pause(false);
    assert_eq!(
        draw.test.send_err(&[late_claim], &[&late]),
        u32::from(RaffleError::RaffleNotLive)
    );
    draw.requested();
    assert_eq!(state(&draw), RaffleState::Drawing);

    // Paused again while the draw is in flight. ORAO answers with entry 3,
    // the second wallet's, and anyone records the winner.
    draw.pause(true);
    draw.test.set_time(DRAWN_AT);
    draw.answer_drawing(3);
    let winner = entrants[1].wallet.insecure_clone();
    let fulfill = draw.fulfill(&winner);
    draw.test.send(&[fulfill], &[]);
    assert_eq!(state(&draw), RaffleState::Drawn);
    // The winner claims the prize.
    let instruction = claim(&draw, &winner);
    draw.test.send(&[instruction], &[&winner]);
    assert_eq!(state(&draw), RaffleState::Settled);
    // Anyone closes the entry accounts, then both raffles.
    let instruction = close(&draw, &every_account(&draw, &entrants));
    draw.test.send(&[instruction], &[]);
    for raffle in [first, empty] {
        draw.raffle = raffle;
        let instruction = close_it(&draw);
        draw.test.send(&[instruction], &[]);
        assert!(draw.test.raffle(&raffle).is_none(), "{raffle}");
    }
    // All of it under the pause.
    assert!(draw.test.config().paused);
}

/// Spec E-E8: entries are a wallet's from its claim on, and stand when it
/// sells the pigs it entered. The wallet that entered them wins with them,
/// though it holds no pig at the draw, and claims the prize. The pigs enter
/// nothing for their buyer in this raffle (E-E9), and win it nothing.
#[test]
fn a_wallet_that_sold_its_pigs_wins_with_the_entries_it_claimed() {
    let mut draw = Draw::new();
    let seller = enter(&mut draw, 3);
    enter(&mut draw, 2);
    let buyer = draw.test.stranger();

    // The seller sells every pig it entered.
    for pig in &seller.pigs {
        let sell = core_transfer(
            &draw.test,
            *pig,
            draw.collection,
            seller.key(),
            buyer.pubkey(),
        );
        draw.test.send(&[sell], &[&seller.wallet]);
        assert_eq!(core_owner(&draw.test, pig), buyer.pubkey());
    }

    // Its entries stand, in its name: entries 0 to 2.
    let position = draw
        .test
        .entry_position(&draw.raffle, &seller.key())
        .unwrap();
    assert_eq!(position.entries_claimed, 3);
    assert_eq!(position.ranges(), [EntryRange { start: 0, count: 3 }]);
    for pig in &seller.pigs {
        let receipt = draw.test.entry_receipt(&draw.raffle, pig).unwrap();
        assert_eq!(receipt.wallet, seller.key());
    }
    // The buyer enters nothing with them here.
    let pigs: Vec<Nft> = seller
        .pigs
        .iter()
        .map(|pig| Nft::asset(PIGGY_GANG, pig))
        .collect();
    let bought = claim_entries(buyer.pubkey(), draw.raffle, &pigs);
    assert_eq!(
        draw.test.send_err(&[bought], &[&buyer]),
        u32::from(RaffleError::NftAlreadyEntered)
    );

    // ORAO's answer draws entry 1, one of the seller's, and the seller's
    // position wins.
    draw.test.set_time(END);
    draw.requested();
    draw.test.set_time(DRAWN_AT);
    draw.answer_drawing(1);
    let fulfill = draw.fulfill(&seller.wallet);
    let drawn: WinnerDrawn = draw.test.send(&[fulfill], &[]).event();
    assert_eq!((drawn.winner, drawn.winner_index), (seller.key(), 1));

    // The buyer, which holds the pigs, can't claim the prize, and the seller
    // does.
    let instruction = claim(&draw, &buyer);
    assert_eq!(
        draw.test.send_err(&[instruction], &[&buyer]),
        u32::from(RaffleError::NotWinner)
    );
    let instruction = claim(&draw, &seller.wallet);
    draw.test.send(&[instruction], &[&seller.wallet]);
    assert_eq!(state(&draw), RaffleState::Settled);
    let prize = draw.stored().prize_mint;
    let sellers = get_associated_token_address(&seller.key(), &prize);
    assert_eq!(draw.test.tokens(&sellers), 100);
}
