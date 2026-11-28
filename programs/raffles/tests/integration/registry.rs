//! `creator_add`, `creator_remove`, `allowlist_add` and `allowlist_remove`
//! (docs/instructions.md): who may run each, what an entry holds, where its
//! rent goes, what the instructions refuse, and the event each emits.
//!
//! `create_raffle` is what reads the entries, and its tests land with it
//! (PIG-85). These hold what it will rely on: an entry exists at its seeds
//! from the add to the remove, and at no other time.

use {
    crate::{
        harness::{
            accept_authority, allowlist_add, allowlist_remove, creator_add, creator_remove,
            custom_error, decode_event, failed_program, label, set_authority, settings, Test,
        },
        metaplex::{collection_nft, core_asset, core_collection, token},
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::{program_pack::Pack, system_program},
        AccountDeserialize, AccountSerialize, Discriminator,
    },
    anchor_spl::token::spl_token,
    raffles::{
        error::RaffleError,
        events::{CreatorAdded, CreatorRemoved, PrizeAllowlisted, PrizeDelisted},
        state::{ConfigSettings, CreatorEntry, PrizeEntry, PrizeKind},
    },
    raffles_client::pda,
    solana_account::Account,
    solana_keypair::Keypair,
    solana_signer::Signer,
};

/// Cluster time in these tests: what an entry's `added_at` has to be.
const NOW: i64 = 1_794_000_000;
const DAY: i64 = 86_400;

/// A config under the deployer, at a known time.
fn initialized() -> (Test, Keypair) {
    let mut test = Test::new();
    test.init_config(settings(0));
    test.set_time(NOW);
    let deployer = test.deployer.insecure_clone();
    (test, deployer)
}

/// The bytes the program stores for `account`.
fn stored(account: &impl AccountSerialize) -> Vec<u8> {
    let mut data = Vec::new();
    account.try_serialize(&mut data).unwrap();
    data
}

/// Whether `address` is as a close leaves it: no lamports, no data, and the
/// system program's again.
fn is_closed(test: &Test, address: &Pubkey) -> bool {
    test.svm.get_account(address).is_none_or(|account| {
        account.lamports == 0 && account.data.is_empty() && account.owner == system_program::ID
    })
}

fn creator_rent(test: &Test) -> u64 {
    test.svm
        .minimum_balance_for_rent_exemption(CreatorEntry::SPACE)
}

fn prize_rent(test: &Test) -> u64 {
    test.svm
        .minimum_balance_for_rent_exemption(PrizeEntry::SPACE)
}

// The Creator Registry.

#[test]
fn creator_add_creates_the_wallets_entry() {
    let (mut test, deployer) = initialized();
    let wallet = Keypair::new().pubkey();
    let (address, bump) = pda::creator_entry(&wallet);
    let before = test.lamports(&deployer.pubkey());
    assert!(test.creator_entry(&wallet).is_none());

    let sent = test.send(
        &[creator_add(deployer.pubkey(), wallet, label("GM bot"))],
        &[&deployer],
    );

    let entry = CreatorEntry {
        bump,
        wallet,
        added_at: NOW,
        label: label("GM bot"),
        _reserved: [0; 32],
    };
    assert_eq!(test.creator_entry(&wallet), Some(entry.clone()));
    // The account is exactly the entry, byte for byte, and the authority paid
    // its rent: the payer covered the fee.
    let account = test.svm.get_account(&address).unwrap();
    assert_eq!(account.data, stored(&entry));
    assert_eq!(account.data.len(), CreatorEntry::SPACE);
    let rent = creator_rent(&test);
    assert_eq!(account.lamports, rent);
    assert_eq!(test.lamports(&deployer.pubkey()), before - rent);

    assert_eq!(
        sent.event::<CreatorAdded>(),
        CreatorAdded {
            wallet,
            label: label("GM bot"),
        }
    );
    // Right under the instruction a wallet sent.
    assert_eq!(sent.events()[0].stack_height, 2);
}

/// A label is text: 1 to 32 bytes of UTF-8, then zero bytes.
#[test]
fn creator_add_takes_a_label_of_one_to_32_bytes_of_text() {
    let (mut test, deployer) = initialized();
    // The last one leaves no padding.
    let longest = "A partner with a very long name.";
    assert_eq!(longest.len(), CreatorEntry::LABEL_LEN);

    for text in ["G", "PiggyGang DAO", "Prašičja tolpa", longest] {
        let wallet = Keypair::new().pubkey();

        let sent = test.send(
            &[creator_add(deployer.pubkey(), wallet, label(text))],
            &[&deployer],
        );

        assert_eq!(
            test.creator_entry(&wallet).unwrap().label,
            label(text),
            "{text}"
        );
        // The event has the entry's 32 bytes, padding included.
        assert_eq!(sent.event::<CreatorAdded>().label, label(text), "{text}");
    }
}

#[test]
fn creator_add_refuses_a_label_that_is_not_padded_text() {
    let (mut test, deployer) = initialized();
    let wallet = Keypair::new().pubkey();
    let padded = |bytes: &[u8]| {
        let mut label = [0; CreatorEntry::LABEL_LEN];
        label[..bytes.len()].copy_from_slice(bytes);
        label
    };
    // A two-byte character whose second byte the label has no room for.
    let mut cut_in_half = [b'a'; CreatorEntry::LABEL_LEN];
    cut_in_half[CreatorEntry::LABEL_LEN - 1] = 0xc5;
    let cases = [
        // Empty.
        padded(b""),
        // A zero byte before the text, and one inside it.
        padded(b"\0GM bot"),
        padded(b"GM\0bot"),
        // Not UTF-8: a lone continuation byte.
        padded(&[0x80]),
        cut_in_half,
    ];

    for label in cases {
        let error = test.send_err(
            &[creator_add(deployer.pubkey(), wallet, label)],
            &[&deployer],
        );

        assert_eq!(error, u32::from(RaffleError::InvalidLabel), "{label:?}");
        assert!(test.creator_entry(&wallet).is_none(), "{label:?}");
    }
}

#[test]
fn creator_add_refuses_the_zero_address() {
    let (mut test, deployer) = initialized();

    let error = test.send_err(
        &[creator_add(
            deployer.pubkey(),
            Pubkey::default(),
            label("Nobody"),
        )],
        &[&deployer],
    );

    assert_eq!(error, u32::from(RaffleError::InvalidCreator));
    assert!(test.creator_entry(&Pubkey::default()).is_none());
}

/// The program can't tell whose a wallet is, so it takes any address but
/// zero. One off the curve is a partner's own Squads vault (registries §3).
/// The authority's own gets an entry it doesn't need.
#[test]
fn creator_add_takes_any_other_address() {
    let (mut test, deployer) = initialized();
    let (off_the_curve, _) =
        Pubkey::find_program_address(&[b"a partner's vault"], &system_program::ID);

    for wallet in [off_the_curve, deployer.pubkey()] {
        test.send(
            &[creator_add(deployer.pubkey(), wallet, label("Partner X"))],
            &[&deployer],
        );

        assert_eq!(test.creator_entry(&wallet).unwrap().wallet, wallet);
    }
}

#[test]
fn only_the_authority_adds_a_creator() {
    let (mut test, _) = initialized();
    let stranger = test.stranger();
    let before = test.lamports(&stranger.pubkey());

    // The plain attempt: a stranger adds itself.
    let error = test.send_err(
        &[creator_add(
            stranger.pubkey(),
            stranger.pubkey(),
            label("Me"),
        )],
        &[&stranger],
    );

    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    // Anchor created the entry before it checked the signer, at the
    // stranger's cost. Nothing of that stays.
    assert!(is_closed(&test, &pda::creator_entry(&stranger.pubkey()).0));
    assert_eq!(test.lamports(&stranger.pubkey()), before);
}

/// A stranger that can't pay an entry's rent doesn't get as far as
/// `Unauthorized`: Anchor creates the entry first, and the system program
/// finds too little to debit.
#[test]
fn a_stranger_without_the_rent_fails_at_the_create() {
    let (mut test, _) = initialized();
    let stranger = Keypair::new();
    let mint = token(&mut test, 6);

    for instruction in [
        creator_add(stranger.pubkey(), stranger.pubkey(), label("Me")),
        allowlist_add(stranger.pubkey(), PrizeKind::Mint, mint),
    ] {
        let failed = test.try_send(&[instruction], &[&stranger]).unwrap_err();

        // The system program's: insufficient funds.
        assert_eq!(custom_error(&failed), 1);
        assert_eq!(failed_program(&failed), system_program::ID);
    }
    assert!(is_closed(&test, &pda::creator_entry(&stranger.pubkey()).0));
    assert!(test.prize_entry(PrizeKind::Mint, &mint).is_none());
}

/// Naming the authority isn't enough: it has to sign. When the entry's
/// address already holds its rent, nothing is debited, so the system program
/// asks for no signature and this check is the only one.
#[test]
fn creator_add_needs_the_authoritys_signature() {
    for prefunded in [false, true] {
        let (mut test, deployer) = initialized();
        let wallet = Keypair::new().pubkey();
        if prefunded {
            let rent = creator_rent(&test);
            test.svm
                .airdrop(&pda::creator_entry(&wallet).0, rent)
                .unwrap();
        }
        let mut instruction = creator_add(deployer.pubkey(), wallet, label("Partner X"));
        instruction.accounts[0].is_signer = false;

        let error = test.send_err(&[instruction], &[]);

        assert_eq!(
            error,
            u32::from(ErrorCode::AccountNotSigner),
            "prefunded: {prefunded}"
        );
        assert!(test.creator_entry(&wallet).is_none());
    }
}

/// A duplicate is loud (registries §4), and the entry keeps what it had.
#[test]
fn a_creator_is_added_once() {
    let (mut test, deployer) = initialized();
    let wallet = Keypair::new().pubkey();
    test.send(
        &[creator_add(deployer.pubkey(), wallet, label("Partner X"))],
        &[&deployer],
    );
    let before = test.creator_entry(&wallet);

    let error = test.send_err(
        &[creator_add(deployer.pubkey(), wallet, label("Partner Y"))],
        &[&deployer],
    );

    // The system program's: the address is already in use.
    assert_eq!(error, 0);
    assert_eq!(test.creator_entry(&wallet), before);

    // Whoever asks: the entry is in the way before the signer is checked.
    let stranger = test.stranger();
    let error = test.send_err(
        &[creator_add(stranger.pubkey(), wallet, label("Partner Y"))],
        &[&stranger],
    );
    assert_eq!(error, 0);
    assert_eq!(test.creator_entry(&wallet), before);
}

/// Anyone can send lamports to an entry's address before the entry exists.
/// That must not keep the entry from being created there: a plain create
/// fails on an address that already holds lamports. The remove then returns
/// all the entry holds.
#[test]
fn lamports_sent_to_an_entrys_address_are_no_obstacle() {
    for more_than_the_rent in [false, true] {
        let (mut test, deployer) = initialized();
        let wallet = Keypair::new().pubkey();
        let (address, _) = pda::creator_entry(&wallet);
        let rent = creator_rent(&test);
        // Twice the rent, or the least an empty address can be sent, which is
        // less than the entry's rent.
        let sent = if more_than_the_rent {
            2 * rent
        } else {
            test.svm.minimum_balance_for_rent_exemption(0)
        };
        assert!(more_than_the_rent || sent < rent);
        test.svm.airdrop(&address, sent).unwrap();
        let before = test.lamports(&deployer.pubkey());

        test.send(
            &[creator_add(deployer.pubkey(), wallet, label("Partner X"))],
            &[&deployer],
        );

        assert_eq!(test.creator_entry(&wallet).unwrap().wallet, wallet);
        // The authority pays what is missing, and nothing when nothing is.
        assert_eq!(test.lamports(&address), rent.max(sent));
        assert_eq!(
            test.lamports(&deployer.pubkey()),
            before - rent.saturating_sub(sent)
        );

        test.send(&[creator_remove(deployer.pubkey(), wallet)], &[&deployer]);

        // Its rent and what was sent: the authority is up by the gift.
        assert!(is_closed(&test, &address));
        assert_eq!(test.lamports(&deployer.pubkey()), before + sent);
    }
}

/// An entry has one address, and `creator_add` creates it nowhere else.
#[test]
fn creator_add_creates_the_entry_only_at_the_wallets_seed() {
    let (mut test, deployer) = initialized();
    let (wallet, other) = (Keypair::new().pubkey(), Keypair::new().pubkey());

    // Another wallet's, and an address that is nobody's entry.
    for elsewhere in [pda::creator_entry(&other).0, Keypair::new().pubkey()] {
        let mut instruction = creator_add(deployer.pubkey(), wallet, label("Partner X"));
        assert_eq!(
            instruction.accounts[2].pubkey,
            pda::creator_entry(&wallet).0
        );
        instruction.accounts[2].pubkey = elsewhere;

        let error = test.send_err(&[instruction], &[&deployer]);

        assert_eq!(error, u32::from(ErrorCode::ConstraintSeeds));
        assert!(is_closed(&test, &elsewhere));
    }
    assert!(test.creator_entry(&wallet).is_none());
    assert!(test.creator_entry(&other).is_none());
}

#[test]
fn creator_remove_closes_the_entry_and_returns_its_rent() {
    let (mut test, deployer) = initialized();
    let wallet = Keypair::new().pubkey();
    let (address, _) = pda::creator_entry(&wallet);
    test.send(
        &[creator_add(deployer.pubkey(), wallet, label("Partner X"))],
        &[&deployer],
    );
    let before = test.lamports(&deployer.pubkey());

    let sent = test.send(&[creator_remove(deployer.pubkey(), wallet)], &[&deployer]);

    // Nothing is left for `create_raffle` to read.
    assert!(test.creator_entry(&wallet).is_none());
    assert!(is_closed(&test, &address));
    assert_eq!(
        test.lamports(&deployer.pubkey()),
        before + creator_rent(&test)
    );
    assert_eq!(sent.event::<CreatorRemoved>(), CreatorRemoved { wallet });
    assert_eq!(sent.events()[0].stack_height, 2);
}

#[test]
fn only_the_authority_removes_a_creator() {
    let (mut test, deployer) = initialized();
    let stranger = test.stranger();
    let wallet = Keypair::new().pubkey();
    test.send(
        &[creator_add(deployer.pubkey(), wallet, label("Partner X"))],
        &[&deployer],
    );
    let before = test.creator_entry(&wallet);

    let error = test.send_err(&[creator_remove(stranger.pubkey(), wallet)], &[&stranger]);
    assert_eq!(error, u32::from(RaffleError::Unauthorized));

    // Nor does naming the authority without its signature.
    let mut instruction = creator_remove(deployer.pubkey(), wallet);
    instruction.accounts[0].is_signer = false;
    let error = test.send_err(&[instruction], &[]);
    assert_eq!(error, u32::from(ErrorCode::AccountNotSigner));

    assert_eq!(test.creator_entry(&wallet), before);
}

/// The entry's rent goes to the authority that removes it, not to the one
/// that paid it: the bootstrap seeds the registries from the deployer's key,
/// and the vault inherits them (registries §7a).
#[test]
fn an_entrys_rent_returns_to_the_authority_of_the_day() {
    let (mut test, deployer) = initialized();
    let successor = test.stranger();
    let wallet = Keypair::new().pubkey();
    test.send(
        &[creator_add(deployer.pubkey(), wallet, label("Partner X"))],
        &[&deployer],
    );
    test.send(
        &[set_authority(deployer.pubkey(), successor.pubkey())],
        &[&deployer],
    );
    test.send(&[accept_authority(successor.pubkey())], &[&successor]);
    let before = (
        test.lamports(&deployer.pubkey()),
        test.lamports(&successor.pubkey()),
    );

    // The deployer paid for the entry, and has no say over it any more.
    let error = test.send_err(&[creator_remove(deployer.pubkey(), wallet)], &[&deployer]);
    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    assert!(test.creator_entry(&wallet).is_some());

    test.send(&[creator_remove(successor.pubkey(), wallet)], &[&successor]);

    assert!(test.creator_entry(&wallet).is_none());
    assert_eq!(
        (
            test.lamports(&deployer.pubkey()),
            test.lamports(&successor.pubkey()),
        ),
        (before.0, before.1 + creator_rent(&test))
    );
}

#[test]
fn creator_remove_needs_an_entry() {
    let (mut test, deployer) = initialized();
    let wallet = Keypair::new().pubkey();

    // Never added.
    let error = test.send_err(&[creator_remove(deployer.pubkey(), wallet)], &[&deployer]);
    assert_eq!(error, u32::from(ErrorCode::AccountNotInitialized));

    // Removed already.
    test.send(
        &[creator_add(deployer.pubkey(), wallet, label("Partner X"))],
        &[&deployer],
    );
    test.send(&[creator_remove(deployer.pubkey(), wallet)], &[&deployer]);
    let error = test.send_err(&[creator_remove(deployer.pubkey(), wallet)], &[&deployer]);
    assert_eq!(error, u32::from(ErrorCode::AccountNotInitialized));

    // Lamports that someone sent to the address are no entry either.
    let rent = creator_rent(&test);
    test.svm
        .airdrop(&pda::creator_entry(&wallet).0, rent)
        .unwrap();
    let before = test.lamports(&deployer.pubkey());
    let error = test.send_err(&[creator_remove(deployer.pubkey(), wallet)], &[&deployer]);
    assert_eq!(error, u32::from(ErrorCode::AccountOwnedByWrongProgram));
    assert_eq!(test.lamports(&deployer.pubkey()), before);
}

/// The argument names the wallet, and the seeds tie the entry to it: no call
/// closes another wallet's entry, or an account that is no `CreatorEntry`.
#[test]
fn creator_remove_closes_only_the_entry_of_the_wallet_it_names() {
    let (mut test, deployer) = initialized();
    let (wallet, other) = (Keypair::new().pubkey(), Keypair::new().pubkey());
    let mint = token(&mut test, 6);
    test.send(
        &[
            creator_add(deployer.pubkey(), wallet, label("Partner X")),
            creator_add(deployer.pubkey(), other, label("Partner Y")),
            allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint),
        ],
        &[&deployer],
    );

    let mut instruction = creator_remove(deployer.pubkey(), wallet);
    instruction.accounts[2].pubkey = pda::creator_entry(&other).0;
    let error = test.send_err(&[instruction], &[&deployer]);
    assert_eq!(error, u32::from(ErrorCode::ConstraintSeeds));

    // A prize entry is the program's too, and no creator's.
    let mut instruction = creator_remove(deployer.pubkey(), wallet);
    instruction.accounts[2].pubkey = pda::prize_entry(PrizeKind::Mint.into(), &mint).0;
    let error = test.send_err(&[instruction], &[&deployer]);
    assert_eq!(error, u32::from(ErrorCode::AccountDiscriminatorMismatch));

    assert!(test.creator_entry(&wallet).is_some());
    assert!(test.creator_entry(&other).is_some());
    assert!(test.prize_entry(PrizeKind::Mint, &mint).is_some());
}

/// Suspending a creator is removing it, and reinstating it creates a fresh
/// entry (registries §2): the account keeps no history.
#[test]
fn a_removed_creator_can_be_added_again() {
    let (mut test, deployer) = initialized();
    let wallet = Keypair::new().pubkey();
    test.send(
        &[creator_add(deployer.pubkey(), wallet, label("Partner X"))],
        &[&deployer],
    );
    test.send(&[creator_remove(deployer.pubkey(), wallet)], &[&deployer]);

    test.set_time(NOW + DAY);
    test.send(
        &[creator_add(
            deployer.pubkey(),
            wallet,
            label("Partner X, again"),
        )],
        &[&deployer],
    );

    let entry = test.creator_entry(&wallet).unwrap();
    assert_eq!(entry.added_at, NOW + DAY);
    assert_eq!(entry.label, label("Partner X, again"));

    // In one transaction too: the entry is closed, and created anew.
    test.set_time(NOW + 2 * DAY);
    let sent = test.send(
        &[
            creator_remove(deployer.pubkey(), wallet),
            creator_add(deployer.pubkey(), wallet, label("Partner X, renamed")),
        ],
        &[&deployer],
    );

    let entry = test.creator_entry(&wallet).unwrap();
    assert_eq!(entry.added_at, NOW + 2 * DAY);
    assert_eq!(entry.label, label("Partner X, renamed"));
    let events = sent.events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        decode_event::<CreatorRemoved>(&events[0].data),
        CreatorRemoved { wallet }
    );
    assert_eq!(
        decode_event::<CreatorAdded>(&events[1].data).label,
        label("Partner X, renamed")
    );
}

// The Prize Allowlist.

/// One prize of each kind, shaped like the fixture set's (scripts/fixtures):
/// a certified collection's NFT mint, a token with six decimals, and a Core
/// collection with Piggy Gang's plugin.
fn prizes(test: &mut Test) -> [(PrizeKind, Pubkey); 3] {
    [
        (PrizeKind::Collection, collection_nft(test)),
        (PrizeKind::Mint, token(test, 6)),
        (PrizeKind::CoreCollection, core_collection(test)),
    ]
}

#[test]
fn allowlist_add_creates_the_entry_of_each_kind() {
    let (mut test, deployer) = initialized();
    let rent = prize_rent(&test);

    for (kind, address) in prizes(&mut test) {
        let (entry_address, bump) = pda::prize_entry(kind.into(), &address);
        let before = test.lamports(&deployer.pubkey());
        assert!(test.prize_entry(kind, &address).is_none());

        let sent = test.send(
            &[allowlist_add(deployer.pubkey(), kind, address)],
            &[&deployer],
        );

        let entry = PrizeEntry {
            bump,
            kind: kind.into(),
            address,
            added_at: NOW,
            _reserved: [0; 32],
        };
        assert_eq!(
            test.prize_entry(kind, &address),
            Some(entry.clone()),
            "{kind:?}"
        );
        // The account is exactly the entry, byte for byte, and the authority
        // paid its rent.
        let account = test.svm.get_account(&entry_address).unwrap();
        assert_eq!(account.data, stored(&entry), "{kind:?}");
        assert_eq!(account.data.len(), PrizeEntry::SPACE);
        assert_eq!(account.lamports, rent);
        assert_eq!(test.lamports(&deployer.pubkey()), before - rent);

        assert_eq!(
            sent.event::<PrizeAllowlisted>(),
            PrizeAllowlisted {
                kind: kind.into(),
                address,
            },
            "{kind:?}"
        );
        assert_eq!(sent.events()[0].stack_height, 2);
    }
}

/// The kind is a seed, so each entry is its own account and says what it
/// admits (registries §3). A collection's mint can be listed as a single
/// mint too, and delisting one entry leaves the other.
#[test]
fn an_address_has_an_entry_for_each_kind_it_fits() {
    let (mut test, deployer) = initialized();
    let nft = collection_nft(&mut test);
    let (collection, mint) = (PrizeKind::Collection, PrizeKind::Mint);

    test.send(
        &[
            allowlist_add(deployer.pubkey(), collection, nft),
            allowlist_add(deployer.pubkey(), mint, nft),
        ],
        &[&deployer],
    );

    assert_ne!(
        pda::prize_entry(collection.into(), &nft),
        pda::prize_entry(mint.into(), &nft)
    );
    assert_eq!(
        test.prize_entry(collection, &nft).unwrap().kind,
        u8::from(collection)
    );
    assert_eq!(test.prize_entry(mint, &nft).unwrap().kind, u8::from(mint));

    test.send(
        &[allowlist_remove(deployer.pubkey(), mint, nft)],
        &[&deployer],
    );

    assert!(test.prize_entry(mint, &nft).is_none());
    assert!(test.prize_entry(collection, &nft).is_some());
}

#[test]
fn allowlist_add_refuses_a_kind_it_does_not_know() {
    let (mut test, deployer) = initialized();
    let mint = token(&mut test, 6);

    // 3 is kept for a single Core asset, and isn't built.
    for kind in [3_u8, 4, 255] {
        let error = test.send_err(
            &[allowlist_add(deployer.pubkey(), kind, mint)],
            &[&deployer],
        );

        assert_eq!(error, u32::from(RaffleError::InvalidPrizeKind), "{kind}");
        assert!(is_closed(&test, &pda::prize_entry(kind, &mint).0), "{kind}");
    }
}

/// The check that catches a pasted wallet, a token account or a Token-2022
/// mint (registries §4). It can't tell whether a collection is one to give
/// away: that stays with the authority.
#[test]
fn allowlist_add_refuses_an_address_that_does_not_fit_its_kind() {
    use PrizeKind::{Collection, CoreCollection, Mint};

    let (mut test, deployer) = initialized();
    let nft = collection_nft(&mut test);
    let fungible = token(&mut test, 6);
    let collection = core_collection(&mut test);
    let asset = core_asset(&mut test);
    let wallet = test.stranger().pubkey();
    let nowhere = Keypair::new().pubkey();
    // An account that no instruction could have made, at a fresh address.
    fn place(test: &mut Test, account: Account) -> Pubkey {
        let address = Keypair::new().pubkey();
        test.svm.set_account(address, account).unwrap();
        address
    }
    let mint_account = test.svm.get_account(&fungible).unwrap();
    let collection_account = test.svm.get_account(&collection).unwrap();
    // The wallet's token account for the token: the token program's, and no
    // mint.
    let mut data = vec![0; spl_token::state::Account::LEN];
    spl_token::state::Account {
        mint: fungible,
        owner: wallet,
        amount: 1_000_000,
        state: spl_token::state::AccountState::Initialized,
        ..spl_token::state::Account::default()
    }
    .pack_into_slice(&mut data);
    let token_account = place(
        &mut test,
        Account {
            data,
            ..mint_account.clone()
        },
    );
    // A mint of Token-2022: the same bytes under the other token program
    // (registries RD10).
    let token_2022_mint = place(
        &mut test,
        Account {
            owner: anchor_spl::token_2022::ID,
            ..mint_account.clone()
        },
    );
    // A mint's account before `InitializeMint`.
    let uninitialized_mint = place(
        &mut test,
        Account {
            data: vec![0; spl_token::state::Mint::LEN],
            ..mint_account
        },
    );
    // A Core collection's bytes in an account that isn't mpl-core's.
    let copied_collection = place(
        &mut test,
        Account {
            owner: spl_token::ID,
            ..collection_account
        },
    );

    let cases = [
        // A wallet, and an address with nothing at it.
        (Collection, wallet),
        (Mint, wallet),
        (CoreCollection, wallet),
        (Collection, nowhere),
        (Mint, nowhere),
        (CoreCollection, nowhere),
        // A token with decimals is no collection.
        (Collection, fungible),
        (Collection, token_account),
        (Mint, token_account),
        (Collection, token_2022_mint),
        (Mint, token_2022_mint),
        (Collection, uninitialized_mint),
        (Mint, uninitialized_mint),
        // A Core collection is no mint, and a mint no Core collection.
        (Collection, collection),
        (Mint, collection),
        (CoreCollection, nft),
        (CoreCollection, fungible),
        // An asset of a Core collection isn't the collection.
        (CoreCollection, asset),
        (CoreCollection, copied_collection),
    ];

    for (kind, address) in cases {
        let error = test.send_err(
            &[allowlist_add(deployer.pubkey(), kind, address)],
            &[&deployer],
        );

        assert_eq!(
            error,
            u32::from(RaffleError::InvalidPrizeAddress),
            "{kind:?} {address}"
        );
        assert!(
            test.prize_entry(kind, &address).is_none(),
            "{kind:?} {address}"
        );
    }
    // And what the cases were made from is fine, each under its own kind.
    for (kind, address) in [
        (Collection, nft),
        (Mint, nft),
        (Mint, fungible),
        (CoreCollection, collection),
    ] {
        test.send(
            &[allowlist_add(deployer.pubkey(), kind, address)],
            &[&deployer],
        );
        assert!(
            test.prize_entry(kind, &address).is_some(),
            "{kind:?} {address}"
        );
    }
}

/// The argument names the address, and the account that is checked has to be
/// the one at it: a mint that fits can't vouch for another address.
#[test]
fn allowlist_add_checks_the_account_at_the_address_it_names() {
    let (mut test, deployer) = initialized();
    let fits = token(&mut test, 6);
    let wallet = test.stranger().pubkey();
    let mut instruction = allowlist_add(deployer.pubkey(), PrizeKind::Mint, wallet);
    assert_eq!(instruction.accounts[3].pubkey, wallet);
    instruction.accounts[3].pubkey = fits;

    let error = test.send_err(&[instruction], &[&deployer]);

    assert_eq!(error, u32::from(ErrorCode::ConstraintAddress));
    assert!(test.prize_entry(PrizeKind::Mint, &wallet).is_none());
    assert!(test.prize_entry(PrizeKind::Mint, &fits).is_none());
}

/// An entry has one address, and `allowlist_add` creates it nowhere else.
#[test]
fn allowlist_add_creates_the_entry_only_at_its_seeds() {
    let (mut test, deployer) = initialized();
    let (nft, other) = (collection_nft(&mut test), collection_nft(&mut test));
    let (collection, mint) = (PrizeKind::Collection, PrizeKind::Mint);

    // The entry of another kind, the entry of another address, and an address
    // that is no entry's.
    for elsewhere in [
        pda::prize_entry(collection.into(), &nft).0,
        pda::prize_entry(mint.into(), &other).0,
        Keypair::new().pubkey(),
    ] {
        let mut instruction = allowlist_add(deployer.pubkey(), mint, nft);
        assert_eq!(
            instruction.accounts[2].pubkey,
            pda::prize_entry(mint.into(), &nft).0
        );
        instruction.accounts[2].pubkey = elsewhere;

        let error = test.send_err(&[instruction], &[&deployer]);

        assert_eq!(error, u32::from(ErrorCode::ConstraintSeeds));
        assert!(is_closed(&test, &elsewhere));
    }
    assert!(test.prize_entry(mint, &nft).is_none());
}

#[test]
fn only_the_authority_allowlists_a_prize() {
    let (mut test, deployer) = initialized();
    let stranger = test.stranger();
    let mint = token(&mut test, 6);
    let (address, _) = pda::prize_entry(PrizeKind::Mint.into(), &mint);
    let before = test.lamports(&stranger.pubkey());

    let error = test.send_err(
        &[allowlist_add(stranger.pubkey(), PrizeKind::Mint, mint)],
        &[&stranger],
    );

    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    // Anchor created the entry before it checked the signer, at the
    // stranger's cost. Nothing of that stays.
    assert!(is_closed(&test, &address));
    assert_eq!(test.lamports(&stranger.pubkey()), before);

    // Nor does naming the authority without its signature, whether or not
    // the entry's address already holds its rent.
    for prefunded in [false, true] {
        if prefunded {
            let rent = prize_rent(&test);
            test.svm.airdrop(&address, rent).unwrap();
        }
        let mut instruction = allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint);
        instruction.accounts[0].is_signer = false;
        let error = test.send_err(&[instruction], &[]);
        assert_eq!(
            error,
            u32::from(ErrorCode::AccountNotSigner),
            "prefunded: {prefunded}"
        );
        assert!(test.prize_entry(PrizeKind::Mint, &mint).is_none());
    }
}

/// A duplicate is loud (registries §4), and the entry keeps what it had.
#[test]
fn a_prize_is_allowlisted_once() {
    let (mut test, deployer) = initialized();
    let mint = token(&mut test, 6);
    test.send(
        &[allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint)],
        &[&deployer],
    );
    let before = test.prize_entry(PrizeKind::Mint, &mint);

    test.set_time(NOW + DAY);
    let error = test.send_err(
        &[allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint)],
        &[&deployer],
    );

    // The system program's: the address is already in use.
    assert_eq!(error, 0);
    assert_eq!(test.prize_entry(PrizeKind::Mint, &mint), before);
}

#[test]
fn allowlist_remove_closes_the_entry_and_returns_its_rent() {
    let (mut test, deployer) = initialized();
    let rent = prize_rent(&test);

    for (kind, address) in prizes(&mut test) {
        let (entry_address, _) = pda::prize_entry(kind.into(), &address);
        test.send(
            &[allowlist_add(deployer.pubkey(), kind, address)],
            &[&deployer],
        );
        let before = test.lamports(&deployer.pubkey());

        let sent = test.send(
            &[allowlist_remove(deployer.pubkey(), kind, address)],
            &[&deployer],
        );

        // Nothing is left for `create_raffle` to read.
        assert!(test.prize_entry(kind, &address).is_none(), "{kind:?}");
        assert!(is_closed(&test, &entry_address), "{kind:?}");
        assert_eq!(test.lamports(&deployer.pubkey()), before + rent);
        assert_eq!(
            sent.event::<PrizeDelisted>(),
            PrizeDelisted {
                kind: kind.into(),
                address,
            },
            "{kind:?}"
        );
        assert_eq!(sent.events()[0].stack_height, 2);
    }
}

#[test]
fn only_the_authority_delists_a_prize() {
    let (mut test, deployer) = initialized();
    let stranger = test.stranger();
    let mint = token(&mut test, 6);
    test.send(
        &[allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint)],
        &[&deployer],
    );
    let before = test.prize_entry(PrizeKind::Mint, &mint);

    let error = test.send_err(
        &[allowlist_remove(stranger.pubkey(), PrizeKind::Mint, mint)],
        &[&stranger],
    );
    assert_eq!(error, u32::from(RaffleError::Unauthorized));

    // Nor does naming the authority without its signature.
    let mut instruction = allowlist_remove(deployer.pubkey(), PrizeKind::Mint, mint);
    instruction.accounts[0].is_signer = false;
    let error = test.send_err(&[instruction], &[]);
    assert_eq!(error, u32::from(ErrorCode::AccountNotSigner));

    assert_eq!(test.prize_entry(PrizeKind::Mint, &mint), before);
}

#[test]
fn allowlist_remove_needs_an_entry() {
    let (mut test, deployer) = initialized();
    let mint = token(&mut test, 6);
    let remove = |kind: u8| allowlist_remove(deployer.pubkey(), kind, mint);

    // Never added.
    let error = test.send_err(&[remove(PrizeKind::Mint.into())], &[&deployer]);
    assert_eq!(error, u32::from(ErrorCode::AccountNotInitialized));

    // Removed already.
    test.send(
        &[allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint)],
        &[&deployer],
    );
    test.send(&[remove(PrizeKind::Mint.into())], &[&deployer]);
    let error = test.send_err(&[remove(PrizeKind::Mint.into())], &[&deployer]);
    assert_eq!(error, u32::from(ErrorCode::AccountNotInitialized));

    // A kind the program doesn't know has no entry: nothing could create
    // one.
    let error = test.send_err(&[remove(3)], &[&deployer]);
    assert_eq!(error, u32::from(ErrorCode::AccountNotInitialized));
}

/// The arguments name the entry, and the seeds tie the account to them: no
/// call closes the entry of another kind or of another address.
#[test]
fn allowlist_remove_closes_only_the_entry_it_names() {
    let (mut test, deployer) = initialized();
    let (nft, other) = (collection_nft(&mut test), collection_nft(&mut test));
    let (collection, mint) = (PrizeKind::Collection, PrizeKind::Mint);
    test.send(
        &[
            allowlist_add(deployer.pubkey(), collection, nft),
            allowlist_add(deployer.pubkey(), mint, nft),
            allowlist_add(deployer.pubkey(), mint, other),
        ],
        &[&deployer],
    );

    for another in [
        pda::prize_entry(collection.into(), &nft).0,
        pda::prize_entry(mint.into(), &other).0,
    ] {
        let mut instruction = allowlist_remove(deployer.pubkey(), mint, nft);
        instruction.accounts[2].pubkey = another;
        let error = test.send_err(&[instruction], &[&deployer]);
        assert_eq!(error, u32::from(ErrorCode::ConstraintSeeds));
    }

    assert!(test.prize_entry(collection, &nft).is_some());
    assert!(test.prize_entry(mint, &nft).is_some());
    assert!(test.prize_entry(mint, &other).is_some());
}

// Both registries.

/// Spec §10's pause matrix: the authority's instructions are open under a
/// pause, the registries' among them. Mainnet can start paused, and open
/// once the registries are seeded (PIG-175).
#[test]
fn the_registries_change_while_the_program_is_paused() {
    let mut test = Test::new();
    test.init_config(ConfigSettings {
        paused: true,
        ..settings(0)
    });
    let deployer = test.deployer.insecure_clone();
    let wallet = Keypair::new().pubkey();
    let mint = token(&mut test, 6);

    test.send(
        &[
            creator_add(deployer.pubkey(), wallet, label("GM bot")),
            allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint),
        ],
        &[&deployer],
    );
    assert!(test.creator_entry(&wallet).is_some());
    assert!(test.prize_entry(PrizeKind::Mint, &mint).is_some());

    test.send(
        &[
            creator_remove(deployer.pubkey(), wallet),
            allowlist_remove(deployer.pubkey(), PrizeKind::Mint, mint),
        ],
        &[&deployer],
    );
    assert!(test.creator_entry(&wallet).is_none());
    assert!(test.prize_entry(PrizeKind::Mint, &mint).is_none());
    assert!(test.config().paused);
}

/// Without a config there is no authority to ask.
#[test]
fn the_registries_need_a_config() {
    let mut test = Test::new();
    let deployer = test.deployer.insecure_clone();
    let wallet = Keypair::new().pubkey();
    let mint = token(&mut test, 6);

    for instruction in [
        creator_add(deployer.pubkey(), wallet, label("GM bot")),
        creator_remove(deployer.pubkey(), wallet),
        allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint),
        allowlist_remove(deployer.pubkey(), PrizeKind::Mint, mint),
    ] {
        let error = test.send_err(&[instruction], &[&deployer]);
        assert_eq!(error, u32::from(ErrorCode::AccountNotInitialized));
    }
}

/// The authority is the one that the config at its seed names. An account of
/// the signer's own isn't read, and neither is one of the program's at
/// another address, even if it reads as a config that names the signer.
#[test]
fn the_registries_take_the_authority_from_the_config_at_its_seed() {
    let (mut test, deployer) = initialized();
    let stranger = test.stranger();
    let (wallet, listed) = (Keypair::new().pubkey(), token(&mut test, 6));
    let unlisted = token(&mut test, 6);
    test.send(
        &[
            creator_add(deployer.pubkey(), wallet, label("Partner X")),
            allowlist_add(deployer.pubkey(), PrizeKind::Mint, listed),
        ],
        &[&deployer],
    );
    // What each instruction is, with the stranger as its signer and
    // `account` as its config. The removes name entries that exist, so that
    // nothing but the config stands in their way.
    let with_config = |account: Pubkey| {
        let mut instructions = [
            creator_add(stranger.pubkey(), stranger.pubkey(), label("Me")),
            creator_remove(stranger.pubkey(), wallet),
            allowlist_add(stranger.pubkey(), PrizeKind::Mint, unlisted),
            allowlist_remove(stranger.pubkey(), PrizeKind::Mint, listed),
        ];
        for instruction in &mut instructions {
            assert_eq!(instruction.accounts[1].pubkey, pda::config().0);
            instruction.accounts[1].pubkey = account;
        }
        instructions
    };

    // A system account, which the stranger controls.
    for instruction in with_config(stranger.pubkey()) {
        let error = test.send_err(&[instruction], &[&stranger]);
        assert_eq!(error, u32::from(ErrorCode::AccountOwnedByWrongProgram));
    }
    // An account of the program's that is no config: an entry.
    for instruction in with_config(pda::creator_entry(&wallet).0) {
        let error = test.send_err(&[instruction], &[&stranger]);
        assert_eq!(error, u32::from(ErrorCode::AccountDiscriminatorMismatch));
    }
    // An account of the program's, with a config's bytes, that names the
    // stranger as the authority.
    let forged = test.forged_config(stranger.pubkey());
    for instruction in with_config(forged) {
        let error = test.send_err(&[instruction], &[&stranger]);
        assert_eq!(error, u32::from(ErrorCode::ConstraintSeeds));
    }

    assert!(test.creator_entry(&stranger.pubkey()).is_none());
    assert!(test.creator_entry(&wallet).is_some());
    assert!(test.prize_entry(PrizeKind::Mint, &unlisted).is_none());
    assert!(test.prize_entry(PrizeKind::Mint, &listed).is_some());
}

/// A registry is the set of its entries (registries §2), which a reader finds
/// by account type (registries §8): what was added and not removed, and
/// nothing a remove left behind.
#[test]
fn a_registry_is_the_entries_that_exist() {
    let (mut test, deployer) = initialized();
    let wallets = [(); 3].map(|()| Keypair::new().pubkey());
    let (nft, fungible) = (collection_nft(&mut test), token(&mut test, 6));
    let (collection, mint) = (PrizeKind::Collection, PrizeKind::Mint);
    let adds: Vec<_> = wallets
        .iter()
        .map(|&wallet| creator_add(deployer.pubkey(), wallet, label("Partner")))
        .chain([
            allowlist_add(deployer.pubkey(), collection, nft),
            allowlist_add(deployer.pubkey(), mint, nft),
            allowlist_add(deployer.pubkey(), mint, fungible),
        ])
        .collect();
    test.send(&adds, &[&deployer]);
    test.send(
        &[
            creator_remove(deployer.pubkey(), wallets[1]),
            allowlist_remove(deployer.pubkey(), mint, nft),
        ],
        &[&deployer],
    );

    // The program's accounts of one type, as a discriminator scan finds
    // them.
    fn entries<T: AccountDeserialize + Discriminator>(test: &Test) -> Vec<T> {
        test.svm
            .get_program_accounts(&raffles::ID)
            .iter()
            .filter(|(_, account)| account.data.starts_with(T::DISCRIMINATOR))
            .map(|(_, account)| T::try_deserialize(&mut account.data.as_slice()).unwrap())
            .collect()
    }
    let mut creators: Vec<Pubkey> = entries::<CreatorEntry>(&test)
        .iter()
        .map(|entry| entry.wallet)
        .collect();
    creators.sort_unstable();
    let mut expected = vec![wallets[0], wallets[2]];
    expected.sort_unstable();
    assert_eq!(creators, expected);

    let mut prizes: Vec<(u8, Pubkey)> = entries::<PrizeEntry>(&test)
        .iter()
        .map(|entry| (entry.kind, entry.address))
        .collect();
    prizes.sort_unstable();
    let mut expected = vec![(collection.into(), nft), (mint.into(), fungible)];
    expected.sort_unstable();
    assert_eq!(prizes, expected);
}

/// A transaction that changes the registries more than once emits an event
/// for each change, in the order the changes ran (docs/events.md, section
/// 1): the order of the admin change log. This one rotates the GM bot's key
/// and lists a prize (registries §7f).
#[test]
fn one_transaction_emits_an_event_for_each_change() {
    let (mut test, deployer) = initialized();
    let (old, new) = (Keypair::new().pubkey(), Keypair::new().pubkey());
    let mint = token(&mut test, 6);
    test.send(
        &[creator_add(deployer.pubkey(), old, label("GM bot"))],
        &[&deployer],
    );

    let sent = test.send(
        &[
            creator_add(deployer.pubkey(), new, label("GM bot")),
            creator_remove(deployer.pubkey(), old),
            allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint),
        ],
        &[&deployer],
    );

    let events = sent.events();
    assert_eq!(events.len(), 3);
    assert_eq!(
        decode_event::<CreatorAdded>(&events[0].data),
        CreatorAdded {
            wallet: new,
            label: label("GM bot"),
        }
    );
    assert_eq!(
        decode_event::<CreatorRemoved>(&events[1].data),
        CreatorRemoved { wallet: old }
    );
    assert_eq!(
        decode_event::<PrizeAllowlisted>(&events[2].data),
        PrizeAllowlisted {
            kind: PrizeKind::Mint.into(),
            address: mint,
        }
    );
    assert!(events.iter().all(|event| event.stack_height == 2));
}
