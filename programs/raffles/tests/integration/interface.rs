//! The released interface against the program: the IDL of record
//! (idls/raffles.json), the event and instruction documents, and the Rust
//! client (clients/rust), which `declare_program!` generates from that IDL.
//!
//! `anchor build` compiles this file in order to write the IDL. So nothing
//! here may name what the client generates from the IDL's contents, such as
//! an event's type: a test that needed the new IDL to compile could never get
//! it. The tests use what the client writes by hand (`pda`, `draw_seed`,
//! `read_event`, `EVENT_TAG`) and what any IDL gives it: `ID`, `IDL`,
//! `VERSION`, and `parsers::Account`, the enum of whatever accounts the IDL
//! has. They name none of its variants.

use {
    crate::{
        harness::{
            accept_authority, allowlist_add, allowlist_remove, cancel_raffle,
            cancel_raffle_accounts, claim_core_prize, claim_core_prize_accounts, claim_entries,
            claim_prize, claim_prize_accounts, close_core_raffle, close_core_raffle_accounts,
            close_entry_accounts, close_raffle, close_raffle_accounts, create_core_raffle,
            create_core_raffle_accounts, create_raffle, create_raffle_accounts, creator_add,
            creator_remove, decode_event, entry_accounts, fulfill_draw, fulfill_draw_accounts,
            label, piggy_rules, reclaim_core_prize, reclaim_core_prize_accounts, reclaim_prize,
            reclaim_prize_accounts, request_draw, request_draw_accounts, set_authority, settings,
            terms, update_config, Emitted, Nft, Sent, Test, PIGGY_GANG, SOL_GANG,
        },
        metaplex::{core_collection, core_collection_asset, give, piggy, token},
        orao::Orao,
    },
    anchor_lang::{
        prelude::Pubkey,
        solana_program::instruction::{AccountMeta, Instruction},
        AccountDeserialize, AccountSerialize, Discriminator, Event,
    },
    anchor_spl::metadata::mpl_token_metadata::accounts::Metadata,
    raffles::{
        constants::PROGRAM_DATA,
        events::{
            AuthorityAccepted, AuthorityProposed, ConfigInitialized, ConfigUpdated, CreatorAdded,
            CreatorRemoved, DrawRequested, EntriesClaimed, EntryAccountsClosed, PrizeAllowlisted,
            PrizeClaimed, PrizeDelisted, PrizeReclaimed, RaffleCancelled, RaffleClosed,
            RaffleCreated, WinnerDrawn,
        },
        state::{
            CancelReason, Config, ConfigSettings, ConfigUpdate, CreatorEntry, EntryPosition,
            EntryRange, EntryReceipt, EscrowKind, MembershipRule, PrizeEntry, PrizeKind, Raffle,
            RaffleState,
        },
        vrf,
    },
    raffles_client::{parsers, pda, read_event, EVENT_TAG},
    solana_keypair::Keypair,
    solana_signer::Signer,
};

/// Written by `anchor build`, next to the program the tests load.
const BUILT_IDL: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/../idl/raffles.json");
const EVENTS_DOC: &str = include_str!("../../../../docs/events.md");
const INSTRUCTIONS_DOC: &str = include_str!("../../../../docs/instructions.md");

fn key(byte: u8) -> Pubkey {
    Pubkey::new_from_array([byte; 32])
}

/// An event instruction's data: Anchor's tag, then the event.
fn event_instruction(event: &impl Event) -> Vec<u8> {
    [EVENT_TAG, &event.data()].concat()
}

fn idl() -> serde_json::Value {
    serde_json::from_str(raffles_client::IDL).unwrap()
}

/// The rows of the table under the heading `heading` of `document`, a whole
/// heading line such as `## 6. Errors`, each as its cells without their
/// backticks. The section ends at the next heading of that level or above.
fn table(document: &str, heading: &str) -> Vec<Vec<String>> {
    let level = heading.chars().take_while(|&c| c == '#').count();
    let ends_the_section = |line: &str| {
        let hashes = line.chars().take_while(|&c| c == '#').count();
        (1..=level).contains(&hashes) && line[hashes..].starts_with(' ')
    };
    let rows: Vec<Vec<String>> = document
        .lines()
        .skip_while(|line| *line != heading)
        .skip(1)
        .take_while(|line| !ends_the_section(line))
        .filter(|line| line.starts_with('|'))
        // The header and the line under it.
        .skip(2)
        .map(|line| {
            line.trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().trim_matches('`').to_owned())
                .collect()
        })
        .collect();
    assert!(!rows.is_empty(), "no table under `{heading}`");
    rows
}

fn hex(bytes: &serde_json::Value) -> String {
    bytes
        .as_array()
        .unwrap()
        .iter()
        .map(|byte| format!("{:02x}", byte.as_u64().unwrap()))
        .collect()
}

#[test]
fn the_idl_of_record_is_the_one_this_build_wrote() {
    let built = std::fs::read_to_string(BUILT_IDL)
        .unwrap_or_else(|err| panic!("reading {BUILT_IDL} ({err}); run `anchor build` first"));

    // Not `assert_eq!`, which would print both files.
    assert!(
        built == raffles_client::IDL,
        "idls/raffles.json isn't the IDL this build wrote: the program's interface changed. \
         Copy target/idl/raffles.json over it. If a release already has the old one, the \
         version has to change too (docs/releases.md)."
    );
}

#[test]
fn the_client_is_this_program_at_this_version() {
    assert_eq!(raffles_client::ID, raffles::ID);
    // This test belongs to the program's package, so this is its version.
    assert_eq!(raffles_client::VERSION, env!("CARGO_PKG_VERSION"));
}

#[test]
fn the_client_derives_every_address_as_the_program_does() {
    let (creator, wallet, nft, mint) = (key(1), key(2), key(3), key(4));
    let nonce = 0x0807_0605_0403_0201;
    let (raffle, _) = Raffle::find_address(&creator, nonce);

    assert_eq!(pda::config(), Config::find_address());
    assert_eq!(
        pda::creator_entry(&creator),
        CreatorEntry::find_address(&creator)
    );
    for &kind in PrizeKind::ALL {
        assert_eq!(
            pda::prize_entry(kind.into(), &mint),
            PrizeEntry::find_address(kind, &mint)
        );
    }
    assert_eq!(
        pda::raffle(&creator, nonce),
        Raffle::find_address(&creator, nonce)
    );
    assert_eq!(pda::vault(&raffle), Raffle::find_vault_address(&raffle));
    assert_eq!(
        pda::entry_position(&raffle, &wallet),
        EntryPosition::find_address(&raffle, &wallet)
    );
    assert_eq!(
        pda::entry_receipt(&raffle, &nft),
        EntryReceipt::find_address(&raffle, &nft)
    );
    assert_eq!(
        pda::token_escrow(&raffle, &mint).0,
        Raffle::escrow_address(&raffle, &mint)
    );
    // Where a token prize goes out of escrow: the winner's, or the
    // creator's.
    assert_eq!(
        pda::token_account(&wallet, &mint).0,
        anchor_spl::associated_token::get_associated_token_address(&wallet, &mint)
    );
    // Token Metadata's own derivation, which the program's seeds spell out.
    assert_eq!(pda::token_metadata(&mint), Metadata::find_pda(&mint));
    assert_eq!(
        pda::event_authority(),
        Pubkey::find_program_address(&[b"__event_authority"], &raffles::ID)
    );
    assert_eq!(pda::program_data().0, PROGRAM_DATA);
    // The VRF provider's two, which `request_draw` takes: ORAO's network
    // state, and its request account for a draw's seed.
    assert_eq!(pda::vrf_network_state().0, vrf::NETWORK_STATE);
    for (request, slot_hash) in [(1, [5; 32]), (2, [5; 32]), (1, [6; 32])] {
        let seed = Raffle::draw_seed(&raffle, request, &slot_hash);
        assert_eq!(
            raffles_client::draw_seed(&raffle, request, &slot_hash),
            seed
        );
        assert_eq!(pda::vrf_request(&seed), vrf::find_request_address(&seed));
    }
}

/// The client works out the winning entry as the program does, which a
/// caller needs to find the winner's position for `fulfill_draw`: for
/// randomness of every kind, and raffles of every size.
#[test]
fn the_client_draws_the_winning_entry_as_the_program_does() {
    let samples: [[u8; 64]; 4] = [
        [0; 64],
        [0xff; 64],
        core::array::from_fn(|place| u8::try_from(place + 1).unwrap()),
        core::array::from_fn(|place| u8::try_from(place * 37 % 256).unwrap()),
    ];
    for randomness in &samples {
        for total_entries in [
            0,
            1,
            2,
            3,
            13,
            1_000,
            25_000,
            1 << 24,
            u32::MAX - 1,
            u32::MAX,
        ] {
            assert_eq!(
                raffles_client::winner_index(randomness, total_entries),
                Raffle::winner_index(randomness, total_entries),
                "{total_entries}"
            );
        }
    }
}

/// The events with a string, a list or a nested record are the ones a
/// decoder could misread; `RaffleClosed` stands for the fixed-size rest.
#[test]
fn the_client_reads_the_events_the_program_emits() {
    let created = RaffleCreated {
        raffle: key(1),
        creator: key(2),
        nonce: 7,
        created_by_authority: false,
        escrow_kind: EscrowKind::Token.into(),
        prize_mint: key(3),
        prize_amount: 1,
        allowlist_kind: PrizeKind::Mint.into(),
        allowlist_address: key(3),
        start_ts: 1_794_000_000,
        end_ts: 1_794_604_800,
        draw_fee_lamports: 15_515_720,
        membership_rules: [MembershipRule::default(); 3],
        entry_cap: 10,
        full_gang_bonus: 3,
        min_duration: 3_600,
        max_duration: 2_592_000,
        rules_hash: [9; 32],
        rules_uri: "ar://bNbA3TEQVL60xlgCcqdz4ZPHFZ711cZ3hmkpGttDt_U".into(),
        title: "Piggy Gang #4521".into(),
        description: "Hold a Piggy, win a Piggy.".into(),
    };
    let claimed = EntriesClaimed {
        raffle: key(1),
        wallet: key(4),
        range: EntryRange { start: 0, count: 5 },
        bonus_entries: 3,
        entries_claimed: 2,
        collections_seen: 0b111,
        bonus_awarded: true,
        total_entries: 5,
        nfts: vec![key(5), key(6)],
    };
    let entry_accounts_closed = EntryAccountsClosed {
        raffle: key(1),
        open_entry_accounts: 0,
        wallets: vec![key(4)],
        nfts: vec![key(5), key(6)],
    };
    let closed = RaffleClosed {
        raffle: key(1),
        creator: key(2),
    };

    for (name, data) in [
        ("RaffleCreated", event_instruction(&created)),
        ("EntriesClaimed", event_instruction(&claimed)),
        (
            "EntryAccountsClosed",
            event_instruction(&entry_accounts_closed),
        ),
        ("RaffleClosed", event_instruction(&closed)),
    ] {
        assert!(matches!(read_event(&data), Some(Ok(_))), "{name}");
        // Borsh reads the whole event or fails: one byte short isn't an event.
        assert!(
            matches!(read_event(&data[..data.len() - 1]), Some(Err(_))),
            "{name}, cut short"
        );
    }
}

/// What `every_instruction` ran, and what it left.
struct Ran {
    /// The transactions, in the order they ran: the config's init; the
    /// pause, with a wallet added and two prizes listed; the token's create;
    /// the asset's create; a claim in the token's raffle; the request for
    /// that raffle's draw; its winner, recorded once ORAO had answered; the
    /// asset's raffle cancelled; the token's prize claimed by its winner; the
    /// asset's returned to its creator; the prize of a second token's raffle
    /// that nobody entered returned too; the prize of a second asset's raffle
    /// claimed by its winner; that raffle's entry accounts closed; the second
    /// token's raffle closed, then the second asset's; the removes, with the
    /// authority handed on.
    sent: Vec<Sent>,
    /// The config, the wallet's entry, the token's, the two raffles and the
    /// claiming wallet's position as the program stored them: the token's
    /// raffle once its prize is claimed, and the asset's once its prize is
    /// back with its creator.
    accounts: Vec<Vec<u8>>,
    /// The receipt of an NFT that the claim entered, as the program stored
    /// it: the one account of the program's that no IDL lists.
    receipt: Vec<u8>,
    /// The two prizes that were listed and delisted, in that order: the
    /// token's mint, and the Core collection.
    prizes: [(PrizeKind, Pubkey); 2],
    /// The token's raffle, the asset's, the second token's and the second
    /// asset's.
    raffles: [Pubkey; 4],
    /// The second asset, which the second asset's raffle had for its prize.
    asset: Pubkey,
    /// Created the four raffles, and had the last two's lamports back.
    creator: Pubkey,
    /// Who asked for the two prizes' return.
    caller: Pubkey,
    /// The wallet that claimed in the token's raffle.
    claimed_by: Pubkey,
    /// The NFTs it entered, in the claim's order: a Token Metadata NFT's
    /// mint, and a Core asset.
    entered: [Pubkey; 2],
}

/// Each of the twenty-one instructions the program has so far: a config made
/// and changed, a wallet added to the Creator Registry and a prize of each
/// path to the Prize Allowlist, a raffle created for a token and one for a
/// Core asset, a claim that enters two NFTs in the first of them, the
/// request for that raffle's draw once it has ended, its winner once ORAO has
/// answered, the second raffle cancelled before its draw, the first's prize
/// claimed and the second's returned to its creator, the prize of a third
/// raffle, of a token, returned without an entry, and the prize of a fourth,
/// of an asset, claimed, and the fourth's entry accounts closed, the third
/// and the fourth raffle closed, the registry's entries removed again, and
/// the authority handed on.
///
/// The third and the fourth raffle are made, entered and drawn in
/// transactions that aren't among those returned: each instruction is in one
/// of them once.
fn every_instruction() -> Ran {
    let mut test = Test::new();
    // The draw's randomness is ORAO's to give, on a chain with blocks
    // behind it.
    let orao = Orao::load(&mut test);
    test.make_blocks(200);
    let deployer = test.deployer.insecure_clone();
    let heir = test.stranger();
    let creator = test.stranger();
    let wallet = creator.pubkey();
    let mint = token(&mut test, 6);
    give(&mut test, mint, wallet, 1_000);
    let create = create_raffle_accounts(wallet, 7, mint, PrizeKind::Mint, mint);
    let collection = core_collection(&mut test);
    let asset = core_collection_asset(&mut test, collection, wallet);
    let create_core = create_core_raffle_accounts(wallet, 8, asset, collection);
    let second_asset = core_collection_asset(&mut test, collection, wallet);
    let create_second = create_raffle_accounts(wallet, 9, mint, PrizeKind::Mint, mint);
    let create_second_core = create_core_raffle_accounts(wallet, 10, second_asset, collection);
    // The config's rules name a creator whose key is at hand, so that a
    // Piggy can be made for the claim.
    let piggy_creator = Keypair::new();
    let membership_rules = piggy_rules(piggy_creator.pubkey(), test.payer.pubkey(), collection);

    let mut sent = vec![test.init_config(ConfigSettings {
        membership_rules,
        ..settings(0)
    })];
    // A pause doesn't keep the authority from seeding the registries.
    sent.push(test.send(
        &[
            update_config(
                deployer.pubkey(),
                ConfigUpdate {
                    paused: Some(true),
                    ..ConfigUpdate::default()
                },
            ),
            creator_add(deployer.pubkey(), wallet, label("GM bot")),
            allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint),
            allowlist_add(deployer.pubkey(), PrizeKind::CoreCollection, collection),
        ],
        &[&deployer],
    ));
    // It does keep a raffle from being created: lifted here, and not among
    // the transactions returned. An update's event is in the one above.
    test.send(
        &[update_config(
            deployer.pubkey(),
            ConfigUpdate {
                paused: Some(false),
                ..ConfigUpdate::default()
            },
        )],
        &[&deployer],
    );
    let terms = terms(test.now());
    // A transaction of its own each: the two don't fit one.
    sent.push(test.send(&[create_raffle(&create, 7, 400, &terms)], &[&creator]));
    sent.push(test.send(&[create_core_raffle(&create_core, 8, &terms)], &[&creator]));
    // The third and the fourth, which nobody needs to see created.
    test.send(
        &[create_raffle(&create_second, 9, 400, &terms)],
        &[&creator],
    );
    test.send(
        &[create_core_raffle(&create_second_core, 10, &terms)],
        &[&creator],
    );
    // A claim with an NFT of each kind: a Token Metadata Piggy, and a pig of
    // the Core collection.
    let holder = test.stranger();
    let nft = piggy(&mut test, &piggy_creator, "PSG", holder.pubkey());
    let pig = core_collection_asset(&mut test, collection, holder.pubkey());
    let claimed = [
        Nft::token(SOL_GANG, &holder.pubkey(), &nft),
        Nft::asset(PIGGY_GANG, &pig),
    ];
    sent.push(test.send(
        &[claim_entries(holder.pubkey(), create.raffle, &claimed)],
        &[&holder],
    ));
    // The same two enter the fourth raffle: an NFT enters each raffle once.
    test.send(
        &[claim_entries(
            holder.pubkey(),
            create_second_core.raffle,
            &claimed,
        )],
        &[&holder],
    );
    // The raffle ends, and anyone requests its draw: the request names the
    // newest slot with a hash, and nobody signs for it.
    test.set_time(terms.end_ts);
    let slot = test.hashed_slots()[0];
    let seed = Raffle::draw_seed(&create.raffle, 1, &test.slot_hash(slot).unwrap());
    let request = request_draw_accounts(create.raffle, orao.treasury, pda::vrf_request(&seed).0);
    sent.push(test.send(&[request_draw(&request, slot)], &[]));
    // ORAO answers, and anyone records the winner: the claim's one wallet
    // holds every entry.
    orao.fulfill_by_quorum(&mut test, &seed);
    let answer = fulfill_draw_accounts(
        create.raffle,
        pda::vrf_request(&seed).0,
        pda::entry_position(&create.raffle, &holder.pubkey()).0,
    );
    sent.push(test.send(&[fulfill_draw(&answer)], &[]));
    // The authority cancels the asset's raffle, which nobody entered.
    let cancel = cancel_raffle_accounts(deployer.pubkey(), create_core.raffle, None);
    sent.push(test.send(
        &[cancel_raffle(&cancel, CancelReason::PrizeDefect)],
        &[&deployer],
    ));
    // The winner claims the token, and anyone returns the asset of the
    // cancelled raffle to its creator.
    let claim = claim_prize_accounts(holder.pubkey(), create.raffle, mint);
    sent.push(test.send(&[claim_prize(&claim)], &[&holder]));
    let caller = test.stranger();
    let reclaim_core = reclaim_core_prize_accounts(
        caller.pubkey(),
        create_core.raffle,
        wallet,
        asset,
        Some(collection),
    );
    sent.push(test.send(&[reclaim_core_prize(&reclaim_core)], &[&caller]));
    // The third raffle ended without an entry: its prize goes back too.
    let reclaim = reclaim_prize_accounts(caller.pubkey(), create_second.raffle, wallet, mint);
    sent.push(test.send(&[reclaim_prize(&reclaim)], &[&caller]));
    // The fourth raffle's draw, and its winner's claim of the asset.
    let second_seed = Raffle::draw_seed(
        &create_second_core.raffle,
        1,
        &test.slot_hash(slot).unwrap(),
    );
    let request = request_draw_accounts(
        create_second_core.raffle,
        orao.treasury,
        pda::vrf_request(&second_seed).0,
    );
    test.send(&[request_draw(&request, slot)], &[]);
    orao.fulfill_by_quorum(&mut test, &second_seed);
    let answer = fulfill_draw_accounts(
        create_second_core.raffle,
        pda::vrf_request(&second_seed).0,
        pda::entry_position(&create_second_core.raffle, &holder.pubkey()).0,
    );
    test.send(&[fulfill_draw(&answer)], &[]);
    let claim_core = claim_core_prize_accounts(
        holder.pubkey(),
        create_second_core.raffle,
        second_asset,
        Some(collection),
    );
    sent.push(test.send(&[claim_core_prize(&claim_core)], &[&holder]));
    // The fourth raffle is Settled: anyone closes the holder's position and
    // the two receipts there, and the rent goes back to the holder.
    let closes = entry_accounts(&create_second_core.raffle, &holder.pubkey(), &[nft, pig]);
    sent.push(test.send(
        &[close_entry_accounts(create_second_core.raffle, &closes)],
        &[],
    ));
    // The third and the fourth raffle are over, with their prizes out and no
    // entry account open: anyone closes each, a token's and an asset's.
    let close = close_raffle_accounts(create_second.raffle, wallet, mint);
    sent.push(test.send(&[close_raffle(&close)], &[]));
    let close_core = close_core_raffle_accounts(create_second_core.raffle, wallet);
    sent.push(test.send(&[close_core_raffle(&close_core)], &[]));
    let stored = |address: Pubkey| test.svm.get_account(&address).unwrap().data;
    let accounts = [
        pda::config().0,
        pda::creator_entry(&wallet).0,
        pda::prize_entry(PrizeKind::Mint.into(), &mint).0,
        create.raffle,
        create_core.raffle,
        pda::entry_position(&create.raffle, &holder.pubkey()).0,
    ]
    .map(stored)
    .to_vec();
    let receipt = stored(pda::entry_receipt(&create.raffle, &nft).0);
    sent.push(test.send(
        &[
            creator_remove(deployer.pubkey(), wallet),
            allowlist_remove(deployer.pubkey(), PrizeKind::Mint, mint),
            allowlist_remove(deployer.pubkey(), PrizeKind::CoreCollection, collection),
            set_authority(deployer.pubkey(), heir.pubkey()),
            accept_authority(heir.pubkey()),
        ],
        &[&deployer, &heir],
    ));
    Ran {
        sent,
        accounts,
        receipt,
        prizes: [
            (PrizeKind::Mint, mint),
            (PrizeKind::CoreCollection, collection),
        ],
        raffles: [
            create.raffle,
            create_core.raffle,
            create_second.raffle,
            create_second_core.raffle,
        ],
        asset: second_asset,
        creator: wallet,
        caller: caller.pubkey(),
        claimed_by: holder.pubkey(),
        entered: [nft, pig],
    }
}

/// The same for the events the program emitted in transactions: what a
/// reader takes from the inner instructions is what the client reads. Every
/// instruction the program has so far is among them, and each emitted its
/// own event: one, in its transaction, in the order the instructions ran.
#[test]
fn the_client_reads_each_event_from_its_transaction() {
    let ran = every_instruction();

    // Each transaction's events by their kind. An instruction that emitted
    // nothing, or twice, changes its own transaction's list, where a count
    // of them all could hide it behind another's.
    let emitted: Vec<Vec<Vec<u8>>> = ran
        .sent
        .iter()
        .map(|sent| {
            let kind = |event: &Emitted| event.data[..8].to_vec();
            sent.events().iter().map(kind).collect()
        })
        .collect();
    let expected: [&[&[u8]]; 16] = [
        &[ConfigInitialized::DISCRIMINATOR],
        &[
            ConfigUpdated::DISCRIMINATOR,
            CreatorAdded::DISCRIMINATOR,
            PrizeAllowlisted::DISCRIMINATOR,
            PrizeAllowlisted::DISCRIMINATOR,
        ],
        &[RaffleCreated::DISCRIMINATOR],
        &[RaffleCreated::DISCRIMINATOR],
        &[EntriesClaimed::DISCRIMINATOR],
        &[DrawRequested::DISCRIMINATOR],
        &[WinnerDrawn::DISCRIMINATOR],
        &[RaffleCancelled::DISCRIMINATOR],
        &[PrizeClaimed::DISCRIMINATOR],
        &[PrizeReclaimed::DISCRIMINATOR],
        &[PrizeReclaimed::DISCRIMINATOR],
        &[PrizeClaimed::DISCRIMINATOR],
        &[EntryAccountsClosed::DISCRIMINATOR],
        &[RaffleClosed::DISCRIMINATOR],
        &[RaffleClosed::DISCRIMINATOR],
        &[
            CreatorRemoved::DISCRIMINATOR,
            PrizeDelisted::DISCRIMINATOR,
            PrizeDelisted::DISCRIMINATOR,
            AuthorityProposed::DISCRIMINATOR,
            AuthorityAccepted::DISCRIMINATOR,
        ],
    ];
    assert_eq!(emitted.len(), expected.len());
    for (index, (emitted, expected)) in emitted.iter().zip(expected).enumerate() {
        assert_eq!(emitted, expected, "transaction {index}");
    }

    // Two events of one kind are told apart by what they name: each prize
    // has its own add and its own remove, and each raffle its own create.
    let events = |transaction: usize| ran.sent[transaction].events();
    let (listed, delisted) = (events(1), events(15));
    for (place, (kind, address)) in ran.prizes.into_iter().enumerate() {
        assert_eq!(
            decode_event::<PrizeAllowlisted>(&listed[2 + place].data),
            PrizeAllowlisted {
                kind: kind.into(),
                address
            }
        );
        assert_eq!(
            decode_event::<PrizeDelisted>(&delisted[1 + place].data),
            PrizeDelisted {
                kind: kind.into(),
                address
            }
        );
    }
    for (transaction, raffle, escrow_kind) in [
        (2, ran.raffles[0], EscrowKind::Token),
        (3, ran.raffles[1], EscrowKind::Core),
    ] {
        let created = decode_event::<RaffleCreated>(&events(transaction)[0].data);
        assert_eq!(
            (created.raffle, created.escrow_kind),
            (raffle, escrow_kind.into())
        );
    }

    // The claim names its raffle, its wallet and the NFTs it entered, in
    // its own order: the raffle's first two entries.
    let claimed = decode_event::<EntriesClaimed>(&events(4)[0].data);
    assert_eq!(
        (claimed.raffle, claimed.wallet, claimed.nfts),
        (ran.raffles[0], ran.claimed_by, ran.entered.to_vec())
    );
    assert_eq!(
        (claimed.range, claimed.total_entries),
        (EntryRange { start: 0, count: 2 }, 2)
    );

    // The request names its raffle, what the draw picks from, and where
    // ORAO's answer to its seed will be: the first request of the raffle.
    let requested = decode_event::<DrawRequested>(&events(5)[0].data);
    assert_eq!(
        (
            requested.raffle,
            requested.total_entries,
            requested.vrf_requests
        ),
        (ran.raffles[0], 2, 1)
    );
    assert_eq!(
        requested.vrf_request,
        pda::vrf_request(&requested.vrf_seed).0
    );

    // The winner is the wallet that claimed, with the entry that ORAO's
    // answer to the request drew, which the client works out the same way.
    let drawn = decode_event::<WinnerDrawn>(&events(6)[0].data);
    assert_eq!(
        (drawn.raffle, drawn.winner, drawn.total_entries),
        (ran.raffles[0], ran.claimed_by, 2)
    );
    assert_eq!(drawn.vrf_request, requested.vrf_request);
    assert_eq!(
        raffles_client::winner_index(&drawn.vrf_randomness, drawn.total_entries),
        Some(drawn.winner_index)
    );

    // The cancel names the asset's raffle, the authority and the reason.
    let cancelled = decode_event::<RaffleCancelled>(&events(7)[0].data);
    assert_eq!(
        (cancelled.raffle, cancelled.cancel_reason),
        (ran.raffles[1], CancelReason::PrizeDefect.into())
    );

    // The winner's claim of the token names its whole escrow, and the
    // second asset's claim one asset. The two returns name their raffle's
    // state: the cancelled raffle stays Cancelled.
    let claimed = decode_event::<PrizeClaimed>(&events(8)[0].data);
    assert_eq!(
        (claimed.raffle, claimed.winner, claimed.amount),
        (ran.raffles[0], ran.claimed_by, 400)
    );
    for (transaction, raffle, state) in [
        (9, ran.raffles[1], RaffleState::Cancelled),
        (10, ran.raffles[2], RaffleState::Settled),
    ] {
        let reclaimed = decode_event::<PrizeReclaimed>(&events(transaction)[0].data);
        assert_eq!(
            (reclaimed.raffle, reclaimed.caller, reclaimed.state),
            (raffle, ran.caller, state.into())
        );
    }
    let claimed = decode_event::<PrizeClaimed>(&events(11)[0].data);
    assert_eq!(
        (claimed.raffle, claimed.prize_mint, claimed.amount),
        (ran.raffles[3], ran.asset, 1)
    );

    // The close of the fourth raffle's entry accounts names the holder's
    // position by its wallet and the two receipts by their NFTs, and leaves
    // none open.
    assert_eq!(
        decode_event::<EntryAccountsClosed>(&events(12)[0].data),
        EntryAccountsClosed {
            raffle: ran.raffles[3],
            open_entry_accounts: 0,
            wallets: vec![ran.claimed_by],
            nfts: ran.entered.to_vec(),
        }
    );

    // The two closes name their raffle and its creator: the third, a
    // token's, and the fourth, an asset's.
    for (transaction, raffle) in [(13, ran.raffles[2]), (14, ran.raffles[3])] {
        assert_eq!(
            decode_event::<RaffleClosed>(&events(transaction)[0].data),
            RaffleClosed {
                raffle,
                creator: ran.creator,
            }
        );
    }

    // And the client reads each of them: the twenty-one instructions' seventeen
    // kinds, every event the program has.
    for event in ran.sent.iter().flat_map(Sent::events) {
        let data = [EVENT_TAG, &event.data].concat();
        assert!(matches!(read_event(&data), Some(Ok(_))));
        assert!(matches!(read_event(&data[..data.len() - 1]), Some(Err(_))));
    }
}

/// And for the accounts: the client reads `Config`, both kinds of entry, a
/// `Raffle` of each escrow kind and an `EntryPosition` as the program stores
/// them.
///
/// It doesn't read an `EntryReceipt`. Anchor lists an account in the IDL
/// once an instruction's accounts struct names it, and a claim takes its
/// receipts after its own accounts, which no IDL lists. A reader takes the
/// receipt's layout from docs/account-model.md, or its type from the
/// program's crate (docs/releases.md, section 2).
#[test]
fn the_client_reads_the_accounts_the_program_stores() {
    let ran = every_instruction();
    let accounts = ran.accounts;
    assert_eq!(accounts.len(), 6);
    // The last of them is the position of the wallet that claimed, with the
    // two entries of its claim.
    let position = EntryPosition::try_deserialize(&mut accounts[5].as_slice()).unwrap();
    assert_eq!(
        (position.wallet, position.entries_claimed),
        (ran.claimed_by, 2)
    );
    // The token's raffle is Settled, with its request, its winner and its
    // prize out, and the asset's Cancelled, with its reason and its prize
    // out: the client reads a raffle in whatever state.
    let settled = Raffle::try_deserialize(&mut accounts[3].as_slice()).unwrap();
    assert_eq!(
        (
            settled.state().unwrap(),
            settled.vrf_requests,
            settled.winner,
            settled.prize_out
        ),
        (RaffleState::Settled, 1, ran.claimed_by, true)
    );
    let cancelled = Raffle::try_deserialize(&mut accounts[4].as_slice()).unwrap();
    assert_eq!(
        (
            cancelled.state().unwrap(),
            cancelled.cancel_reason().unwrap(),
            cancelled.prize_out
        ),
        (RaffleState::Cancelled, CancelReason::PrizeDefect, true)
    );
    let receipt = EntryReceipt::try_deserialize(&mut ran.receipt.as_slice()).unwrap();
    assert_eq!(
        (receipt.raffle, receipt.wallet, receipt.nft),
        (ran.raffles[0], ran.claimed_by, ran.entered[0])
    );
    assert!(parsers::Account::parse(&ran.receipt).is_err());

    for data in accounts {
        assert!(parsers::Account::parse(&data).is_ok());
        // An account is read whole, or not at all. A Raffle is allocated for
        // its longest strings, so zero bytes follow what it holds: cut where
        // its fields end.
        let fields = match Raffle::try_deserialize(&mut data.as_slice()) {
            Ok(raffle) => {
                let mut held = Vec::new();
                raffle.try_serialize(&mut held).unwrap();
                assert!(held.len() < data.len());
                held.len()
            }
            Err(_) => data.len(),
        };
        assert!(parsers::Account::parse(&data[..fields - 1]).is_err());
    }
    // Another program's account is none of ours.
    assert!(parsers::Account::parse(&[0xff; 64]).is_err());
}

#[test]
fn the_document_has_a_layout_for_each_event_of_the_idl_and_no_other() {
    let idl = idl();
    let mut in_idl: Vec<&str> = idl["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["name"].as_str().unwrap())
        .collect();
    in_idl.sort_unstable();

    // The `###` headings of the document's section 3.
    let mut documented: Vec<&str> = EVENTS_DOC
        .lines()
        .skip_while(|line| *line != "## 3. Layouts")
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter_map(|line| line.strip_prefix("### "))
        .collect();
    documented.sort_unstable();

    assert!(!in_idl.is_empty());
    assert_eq!(documented, in_idl);
}

/// The instructions document lists the IDL's instructions, each with its
/// discriminator, and has a section for each: those and no others.
#[test]
fn the_document_lists_each_instruction_of_the_idl_and_no_other() {
    let idl = idl();
    let mut in_idl: Vec<(String, String)> = idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|instruction| {
            (
                instruction["name"].as_str().unwrap().to_owned(),
                hex(&instruction["discriminator"]),
            )
        })
        .collect();
    in_idl.sort_unstable();

    let rows = table(INSTRUCTIONS_DOC, "## 2. The instructions");
    let mut documented: Vec<(String, String)> = rows
        .iter()
        .map(|row| (row[0].clone(), row[1].clone()))
        .collect();
    documented.sort_unstable();

    assert!(!in_idl.is_empty());
    assert_eq!(documented, in_idl);

    // The `###` headings of the document's section 3, in the table's order.
    let sections: Vec<&str> = INSTRUCTIONS_DOC
        .lines()
        .skip_while(|line| *line != "## 3. Accounts and checks")
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter_map(|line| line.strip_prefix("### "))
        .collect();
    let listed: Vec<&str> = rows.iter().map(|row| row[0].as_str()).collect();
    assert_eq!(sections, listed);
}

/// Each instruction's section of the document has its accounts as the IDL
/// has them: in the order the instruction takes them, with what is written
/// and what signs. A client builds from the IDL, so this is the order and the
/// flags it sends.
#[test]
fn the_document_gives_each_instruction_the_accounts_of_the_idl() {
    let yes_no = |flag: &serde_json::Value| {
        if flag.as_bool().unwrap_or(false) {
            "yes"
        } else {
            "no"
        }
    };
    let idl = idl();
    let instructions = idl["instructions"].as_array().unwrap();
    assert!(!instructions.is_empty());

    for instruction in instructions {
        let name = instruction["name"].as_str().unwrap();
        let in_idl: Vec<Vec<String>> = instruction["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(index, account)| {
                assert!(
                    account.get("accounts").is_none(),
                    "{name}: nested accounts aren't covered"
                );
                vec![
                    index.to_string(),
                    account["name"].as_str().unwrap().to_owned(),
                    yes_no(&account["writable"]).to_owned(),
                    yes_no(&account["signer"]).to_owned(),
                ]
            })
            .collect();

        let documented: Vec<Vec<String>> = table(INSTRUCTIONS_DOC, &format!("### {name}"))
            .into_iter()
            .map(|row| row[..4].to_vec())
            .collect();

        assert_eq!(documented, in_idl, "{name}");
    }
}

/// The document's error table is the IDL's errors: every number, name and
/// message a client can be handed.
#[test]
fn the_document_lists_each_error_of_the_idl_and_no_other() {
    let idl = idl();
    let in_idl: Vec<Vec<String>> = idl["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| {
            vec![
                error["code"].as_u64().unwrap().to_string(),
                error["name"].as_str().unwrap().to_owned(),
                error["msg"].as_str().unwrap().to_owned(),
            ]
        })
        .collect();

    let documented: Vec<Vec<String>> = table(INSTRUCTIONS_DOC, "## 6. Errors")
        .into_iter()
        .map(|row| row[..3].to_vec())
        .collect();

    assert!(!in_idl.is_empty());
    assert_eq!(documented, in_idl);
}

/// Anyone can send the program an instruction that starts with the event
/// tag. Only the program can sign for the event authority, so it fails, and
/// readers skip failed transactions: an event instruction in a successful one
/// is the program's own (docs/events.md, section 1).
#[test]
fn the_program_refuses_an_event_instruction_it_did_not_send() {
    let mut test = Test::new();
    let (event_authority, _) = pda::event_authority();
    let forged = Instruction::new_with_bytes(
        raffles::ID,
        &event_instruction(&RaffleClosed {
            raffle: key(1),
            creator: key(2),
        }),
        vec![AccountMeta::new_readonly(event_authority, false)],
    );

    let failed = test.try_send(&[forged], &[]).unwrap_err();

    // Anchor's ConstraintSigner: the event authority didn't sign.
    assert_eq!(
        format!("{:?}", failed.err),
        "InstructionError(0, Custom(2002))",
        "{}",
        failed.meta.pretty_logs()
    );
}
