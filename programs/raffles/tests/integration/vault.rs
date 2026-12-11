//! The authority as a Squads vault (registries §6): every instruction of the
//! authority, run as a vault transaction of the Squads v4 program that
//! mainnet runs. A vault creates raffles too: the authority's for a DAO
//! Drop, and a partner's own as a creator of the registry.
//!
//! A vault holds no key. It signs only inside Squads'
//! `vault_transaction_execute`, once enough of the multisig's members have
//! approved the transaction. So the raffles instruction runs one level down,
//! and its event one further.

use {
    crate::{
        harness::{
            accept_authority, allowlist_add, allowlist_remove, cancel_raffle,
            cancel_raffle_accounts, claim_entries, close_core_raffle, close_core_raffle_accounts,
            close_raffle, close_raffle_accounts, create_core_raffle, create_core_raffle_accounts,
            create_raffle, create_raffle_accounts, creator_add, creator_remove, decode_event,
            grouped, init_config, label, longest_terms, piggy_rules, reclaim_core_prize,
            reclaim_core_prize_accounts, reclaim_prize, reclaim_prize_accounts, set_authority,
            settings, terms, update_config, Nft, Sent, Test, LAMPORTS_PER_SOL, PIGGY_GANG,
        },
        metaplex::{
            collection_item, collection_nft, core_collection, core_collection_asset, core_owner,
            give, mainnet_pig, nft, token,
        },
        squads::{self, Vault},
    },
    anchor_lang::{error::ErrorCode, prelude::Pubkey, solana_program::program_pack::Pack},
    anchor_spl::{associated_token::get_associated_token_address, token::spl_token},
    raffles::{
        error::RaffleError,
        events::{
            AuthorityAccepted, AuthorityProposed, ConfigInitialized, ConfigUpdated, CreatorAdded,
            CreatorRemoved, PrizeAllowlisted, PrizeDelisted, PrizeReclaimed, RaffleCancelled,
            RaffleClosed, RaffleCreated,
        },
        state::{
            CancelReason, Config, ConfigUpdate, Creation, CreatorEntry, EscrowKind, PrizeEntry,
            PrizeKind, Raffle, RaffleState,
        },
    },
    raffles_client::pda,
    solana_keypair::Keypair,
    solana_signer::Signer,
};

const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");

/// The transaction's one event sits under the instruction the vault ran,
/// which sits under the instruction that signed for the vault.
fn assert_emitted_under_the_vault(sent: &Sent) {
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 3);
}

/// A vault's create runs inside Squads' one instruction, with Squads' own
/// work on top, so it has far less compute to spare than a wallet's. The
/// whole transaction, the last approval included, has to stay within what
/// that one instruction gets by default: then whoever executes it needs no
/// budget instruction.
fn assert_fits_one_instructions_compute(sent: &Sent) {
    let units = sent.meta.compute_units_consumed;
    assert!(units < 200_000, "{units}");
}

fn pause() -> ConfigUpdate {
    ConfigUpdate {
        paused: Some(true),
        ..ConfigUpdate::default()
    }
}

/// A config that the deployer created and handed to a vault, as the bootstrap
/// does (registries §7a).
fn handed_over() -> (Test, Vault) {
    let mut test = Test::new();
    let vault = Vault::new(&mut test);
    let deployer = test.deployer.insecure_clone();
    test.init_config(settings(0));
    test.send(
        &[set_authority(deployer.pubkey(), vault.address)],
        &[&deployer],
    );
    vault.run(&mut test, accept_authority(vault.address));
    (test, vault)
}

#[test]
fn a_vault_accepts_the_authority() {
    let mut test = Test::new();
    let vault = Vault::new(&mut test);
    let deployer = test.deployer.insecure_clone();
    test.init_config(settings(0));
    test.send(
        &[set_authority(deployer.pubkey(), vault.address)],
        &[&deployer],
    );
    let before = test.config();

    let sent = vault.run(&mut test, accept_authority(vault.address));

    assert_eq!(
        test.config(),
        Config {
            authority: vault.address,
            pending_authority: Pubkey::default(),
            ..before
        }
    );
    assert_eq!(
        sent.event::<AuthorityAccepted>(),
        AuthorityAccepted {
            old_authority: deployer.pubkey(),
            new_authority: vault.address,
        }
    );
    assert_emitted_under_the_vault(&sent);
    // The deployer is out.
    let error = test.send_err(
        &[set_authority(deployer.pubkey(), deployer.pubkey())],
        &[&deployer],
    );
    assert_eq!(error, u32::from(RaffleError::Unauthorized));
}

#[test]
fn a_vault_updates_the_config() {
    let (mut test, vault) = handed_over();
    let before = test.config();

    let sent = vault.run(
        &mut test,
        update_config(
            vault.address,
            ConfigUpdate {
                paused: Some(true),
                entry_cap: Some(5),
                ..ConfigUpdate::default()
            },
        ),
    );

    assert_eq!(
        test.config(),
        Config {
            paused: true,
            entry_cap: 5,
            ..before
        }
    );
    let event = sent.event::<ConfigUpdated>();
    assert_eq!(event.authority, vault.address);
    assert!(event.paused);
    assert_eq!(event.entry_cap, 5);
    assert_emitted_under_the_vault(&sent);
}

/// The largest of the authority's instructions still fits a vault
/// transaction: an update that names every setting, the three rules among
/// them.
#[test]
fn a_vault_replaces_every_setting_at_once() {
    let (mut test, vault) = handed_over();
    let rules = settings(100).membership_rules;

    vault.run(
        &mut test,
        update_config(
            vault.address,
            ConfigUpdate {
                paused: Some(true),
                membership_rules: Some(rules),
                entry_cap: Some(1),
                full_gang_bonus: Some(0),
                min_duration: Some(60),
                max_duration: Some(120),
            },
        ),
    );

    let config = test.config();
    assert_eq!(config.membership_rules, rules);
    assert_eq!(
        (config.paused, config.entry_cap, config.full_gang_bonus),
        (true, 1, 0)
    );
    assert_eq!((config.min_duration, config.max_duration), (60, 120));
}

/// Spec E-A5: moving to another multisig takes a signature of each vault. The
/// old vault proposes, the new one accepts (registries §7g).
#[test]
fn a_vault_hands_the_authority_to_another_vault() {
    let (mut test, vault) = handed_over();
    let next = Vault::new(&mut test);

    let sent = vault.run(&mut test, set_authority(vault.address, next.address));

    assert_eq!(test.config().authority, vault.address);
    assert_eq!(
        sent.event::<AuthorityProposed>(),
        AuthorityProposed {
            authority: vault.address,
            pending_authority: next.address,
        }
    );
    assert_emitted_under_the_vault(&sent);

    next.run(&mut test, accept_authority(next.address));

    assert_eq!(test.config().authority, next.address);
    // The old vault is out, and the new one in.
    let error = vault.run_err(&mut test, update_config(vault.address, pause()));
    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    next.run(&mut test, update_config(next.address, pause()));
    assert!(test.config().paused);
}

/// When the upgrade authority already is the vault, the vault creates the
/// config itself, and pays its rent.
#[test]
fn a_vault_that_holds_the_upgrade_authority_initializes() {
    let mut test = Test::new();
    let vault = Vault::new(&mut test);
    test.set_upgrade_authority(Some(vault.address));
    // The deployer gave the upgrade authority away, and its say with it.
    let deployer = test.deployer.insecure_clone();
    let error = test.send_err(&[init_config(deployer.pubkey(), settings(0))], &[&deployer]);
    assert_eq!(error, u32::from(RaffleError::InvalidInitializer));
    assert!(test.try_config().is_none());
    let before = test.lamports(&vault.address);

    let sent = vault.run(&mut test, init_config(vault.address, settings(0)));

    let config = test.config();
    assert_eq!(config.authority, vault.address);
    assert_eq!(config.settings(), settings(0));
    let rent = test.svm.minimum_balance_for_rent_exemption(Config::SPACE);
    assert_eq!(test.lamports(&vault.address), before - rent);
    assert_eq!(test.lamports(&pda::config().0), rent);
    assert_eq!(sent.event::<ConfigInitialized>().authority, vault.address);
    assert_emitted_under_the_vault(&sent);
}

/// A registry change on mainnet (registries §7): the vault signs, pays the
/// entry's rent from its own balance, and gets it back when it removes the
/// entry.
#[test]
fn a_vault_adds_and_removes_a_creator() {
    let (mut test, vault) = handed_over();
    let wallet = Keypair::new().pubkey();
    let rent = test
        .svm
        .minimum_balance_for_rent_exemption(CreatorEntry::SPACE);
    let before = test.lamports(&vault.address);

    let sent = vault.run(
        &mut test,
        creator_add(vault.address, wallet, label("Partner X")),
    );

    let entry = test.creator_entry(&wallet).unwrap();
    assert_eq!((entry.wallet, entry.label), (wallet, label("Partner X")));
    assert_eq!(test.lamports(&vault.address), before - rent);
    assert_eq!(
        sent.event::<CreatorAdded>(),
        CreatorAdded {
            wallet,
            label: label("Partner X"),
        }
    );
    assert_emitted_under_the_vault(&sent);

    let sent = vault.run(&mut test, creator_remove(vault.address, wallet));

    assert!(test.creator_entry(&wallet).is_none());
    assert_eq!(test.lamports(&vault.address), before);
    assert_eq!(sent.event::<CreatorRemoved>(), CreatorRemoved { wallet });
    assert_emitted_under_the_vault(&sent);
}

#[test]
fn a_vault_allowlists_and_delists_a_prize_of_each_kind() {
    let (mut test, vault) = handed_over();
    let rent = test
        .svm
        .minimum_balance_for_rent_exemption(PrizeEntry::SPACE);
    let prizes = [
        (PrizeKind::Collection, collection_nft(&mut test)),
        (PrizeKind::Mint, token(&mut test, 6)),
        (PrizeKind::CoreCollection, core_collection(&mut test)),
    ];

    for (kind, address) in prizes {
        let before = test.lamports(&vault.address);

        let sent = vault.run(&mut test, allowlist_add(vault.address, kind, address));

        let entry = test.prize_entry(kind, &address).unwrap();
        assert_eq!((entry.kind, entry.address), (kind.into(), address));
        assert_eq!(test.lamports(&vault.address), before - rent);
        assert_eq!(
            sent.event::<PrizeAllowlisted>(),
            PrizeAllowlisted {
                kind: kind.into(),
                address,
            }
        );
        assert_emitted_under_the_vault(&sent);

        let sent = vault.run(&mut test, allowlist_remove(vault.address, kind, address));

        assert!(test.prize_entry(kind, &address).is_none(), "{kind:?}");
        assert_eq!(test.lamports(&vault.address), before);
        assert_eq!(
            sent.event::<PrizeDelisted>(),
            PrizeDelisted {
                kind: kind.into(),
                address,
            }
        );
        assert_emitted_under_the_vault(&sent);
    }
}

/// Onboarding a partner is one proposal (registries §7b): the creator and
/// the entries its prizes need, in one vault transaction. Each change has
/// its event, in the order the changes ran.
#[test]
fn a_vault_onboards_a_partner_in_one_transaction() {
    let (mut test, vault) = handed_over();
    let partner = Keypair::new().pubkey();
    let (nft, token) = (collection_nft(&mut test), token(&mut test, 6));

    let sent = vault.run_all(
        &mut test,
        &[
            creator_add(vault.address, partner, label("Partner X")),
            allowlist_add(vault.address, PrizeKind::Collection, nft),
            allowlist_add(vault.address, PrizeKind::Mint, token),
        ],
    );

    assert!(test.creator_entry(&partner).is_some());
    assert!(test.prize_entry(PrizeKind::Collection, &nft).is_some());
    assert!(test.prize_entry(PrizeKind::Mint, &token).is_some());
    let events = sent.events();
    assert_eq!(events.len(), 3);
    assert!(events.iter().all(|event| event.stack_height == 3));
    assert_eq!(
        decode_event::<CreatorAdded>(&events[0].data),
        CreatorAdded {
            wallet: partner,
            label: label("Partner X"),
        }
    );
    assert_eq!(
        decode_event::<PrizeAllowlisted>(&events[1].data),
        PrizeAllowlisted {
            kind: PrizeKind::Collection.into(),
            address: nft,
        }
    );
    assert_eq!(
        decode_event::<PrizeAllowlisted>(&events[2].data),
        PrizeAllowlisted {
            kind: PrizeKind::Mint.into(),
            address: token,
        }
    );
}

/// A DAO Drop is the vault's own raffle (spec §4). The vault gets no way
/// around the allowlist, so its proposal lists the prize and creates the
/// raffle in one vault transaction (registries RD5). The vault needs no
/// `CreatorEntry`, signs the prize over, and pays for what the two
/// instructions create and for the raffle's draw.
#[test]
fn a_vault_allowlists_a_prize_and_raffles_it_in_one_transaction() {
    let (mut test, vault) = handed_over();
    let prize = nft(&mut test);
    // The vault holds the prize in its own associated token account.
    give(&mut test, prize, vault.address, 1);
    let mut accounts = create_raffle_accounts(vault.address, 1, prize, PrizeKind::Mint, prize);
    accounts.creator_entry = None;
    accounts.prize_metadata = None;
    // Cluster time is zero here: no test of the vault sets it. Every string
    // is at its longest: the two instructions still fit one vault
    // transaction.
    let terms = longest_terms(test.now());
    let instructions = [
        allowlist_add(vault.address, PrizeKind::Mint, prize),
        create_raffle(&accounts, 1, 1, &terms),
    ];
    let bytes = vault.creation_bytes(&test, &instructions);
    let before = test.lamports(&vault.address);

    let sent = vault.run_all(&mut test, &instructions);

    // The figure docs/instructions.md gives for a DAO Drop.
    assert_eq!(bytes, 1_213);
    let figure = format!("a DAO Drop's two instructions one of {}", grouped(bytes));
    assert!(INSTRUCTIONS.contains(&figure), "{figure}");

    let (address, bump) = pda::raffle(&vault.address, 1);
    assert_eq!(address, accounts.raffle);
    let raffle = test.raffle(&address).unwrap();
    let draw_fee = test.draw_fee();
    assert_eq!(
        raffle,
        Raffle::new(
            Creation {
                bump,
                vault_bump: pda::vault(&address).1,
                creator: vault.address,
                nonce: 1,
                escrow_kind: EscrowKind::Token,
                prize_mint: prize,
                prize_amount: 1,
                start_ts: 0,
                draw_fee_lamports: draw_fee,
            },
            &settings(0),
            &terms,
        )
    );
    assert_eq!(test.tokens(&accounts.escrow), 1);
    assert_eq!(test.tokens(&accounts.creator_token), 0);
    assert_eq!(test.token_account(&accounts.escrow).unwrap().owner, address);
    // The entry's rent, the Raffle's and the escrow's, and the draw fee,
    // which is in the raffle's own vault: the one of the program's, not of
    // Squads'.
    let rents: u64 = [
        PrizeEntry::SPACE,
        Raffle::SPACE,
        spl_token::state::Account::LEN,
    ]
    .iter()
    .map(|&space| test.svm.minimum_balance_for_rent_exemption(space))
    .sum();
    assert_eq!(test.lamports(&accounts.vault), draw_fee);
    assert_eq!(test.lamports(&vault.address), before - rents - draw_fee);

    let events = sent.events();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| event.stack_height == 3));
    assert_eq!(
        decode_event::<PrizeAllowlisted>(&events[0].data),
        PrizeAllowlisted {
            kind: PrizeKind::Mint.into(),
            address: prize,
        }
    );
    let created = decode_event::<RaffleCreated>(&events[1].data);
    assert_eq!(created.raffle, address);
    assert_eq!(created.creator, vault.address);
    assert!(created.created_by_authority);
    assert_eq!(
        (created.allowlist_kind, created.allowlist_address),
        (PrizeKind::Mint.into(), prize)
    );
    assert_fits_one_instructions_compute(&sent);
}

/// A partner can create from a Squads vault of its own (registries §7b): an
/// address off the curve, with an entry like any other creator's. The largest
/// create there is, a collection's NFT under an entry of the registry with
/// every string at its longest, fits a vault transaction, and the transaction
/// that creates it.
#[test]
fn a_partners_vault_creates_a_raffle_with_its_entry() {
    let mut test = Test::new();
    test.init_config(settings(0));
    let deployer = test.deployer.insecure_clone();
    let partner = Vault::new(&mut test);
    assert!(!partner.address.is_on_curve());
    let collection = collection_nft(&mut test);
    let item = collection_item(&mut test, collection, true);
    give(&mut test, item, partner.address, 1);
    let accounts =
        create_raffle_accounts(partner.address, 1, item, PrizeKind::Collection, collection);

    // Before the partner is onboarded, its vault creates nothing.
    let mut without_entry =
        create_raffle_accounts(partner.address, 1, item, PrizeKind::Collection, collection);
    without_entry.creator_entry = None;
    test.send(
        &[allowlist_add(
            deployer.pubkey(),
            PrizeKind::Collection,
            collection,
        )],
        &[&deployer],
    );
    let terms = longest_terms(test.now());
    assert_eq!(
        partner.run_err(&mut test, create_raffle(&without_entry, 1, 1, &terms)),
        u32::from(RaffleError::CreatorNotApproved)
    );

    test.send(
        &[creator_add(
            deployer.pubkey(),
            partner.address,
            label("Partner X"),
        )],
        &[&deployer],
    );
    let create = create_raffle(&accounts, 1, 1, &terms);
    let bytes = partner.creation_bytes(&test, std::slice::from_ref(&create));
    let sent = partner.run(&mut test, create);

    // The figure docs/instructions.md gives for the largest create: nearly
    // all of the 1,232 bytes a transaction has.
    assert_eq!(bytes, 1_225);
    let figure = format!("a `vault_transaction_create` of {} bytes", grouped(bytes));
    assert!(INSTRUCTIONS.contains(&figure), "{figure}");

    let raffle = test.raffle(&accounts.raffle).unwrap();
    assert_eq!(raffle.creator, partner.address);
    assert_eq!(raffle.prize_mint, item);
    assert_eq!(test.tokens(&accounts.escrow), 1);
    let created = sent.event::<RaffleCreated>();
    assert!(!created.created_by_authority);
    assert_eq!(
        (created.allowlist_kind, created.allowlist_address),
        (PrizeKind::Collection.into(), collection)
    );
    assert_emitted_under_the_vault(&sent);
    assert_fits_one_instructions_compute(&sent);
}

/// A DAO Drop of a pig (spec D22): Piggy Gang's collection and one of its
/// pigs as mainnet has them, among the fixtures, with the vault as the pig's
/// owner. The proposal lists the collection and creates the raffle in one
/// vault transaction, as for a token prize, and the Raffle comes to own the
/// pig. The vault pays for the entry, the Raffle and the draw: a Core prize
/// has no escrow account to pay for.
#[test]
fn a_vault_allowlists_piggy_gang_and_raffles_a_pig_in_one_transaction() {
    let (mut test, vault) = handed_over();
    // The pig holds the rent that mainnet asks of it, and not LiteSVM's.
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    // The vault owns the pig itself: there is no token account to hold it
    // in.
    let (collection, asset) = mainnet_pig(&mut test, vault.address);
    let mut accounts = create_core_raffle_accounts(vault.address, 1, asset, collection);
    accounts.creator_entry = None;
    // Every string at its longest: the two instructions fit one vault
    // transaction, with more room to spare than a token prize leaves.
    let terms = longest_terms(test.now());
    let instructions = [
        allowlist_add(vault.address, PrizeKind::CoreCollection, collection),
        create_core_raffle(&accounts, 1, &terms),
    ];
    let bytes = vault.creation_bytes(&test, &instructions);
    let before = test.lamports(&vault.address);

    let sent = vault.run_all(&mut test, &instructions);

    // The figure docs/instructions.md gives for a DAO Drop of a Core asset.
    assert_eq!(bytes, 1_138);
    let figure = format!("a DAO Drop's two instructions one of {}", grouped(bytes));
    assert!(INSTRUCTIONS.contains(&figure), "{figure}");

    let (address, bump) = pda::raffle(&vault.address, 1);
    assert_eq!(address, accounts.raffle);
    let raffle = test.raffle(&address).unwrap();
    let draw_fee = test.draw_fee();
    assert_eq!(
        raffle,
        Raffle::new(
            Creation {
                bump,
                vault_bump: pda::vault(&address).1,
                creator: vault.address,
                nonce: 1,
                escrow_kind: EscrowKind::Core,
                prize_mint: asset,
                prize_amount: 1,
                start_ts: 0,
                draw_fee_lamports: draw_fee,
            },
            &settings(0),
            &terms,
        )
    );
    // The vault signed the asset over inside Squads' instruction: the Raffle
    // owns it now.
    assert_eq!(core_owner(&test, &asset), address);
    // The entry's rent and the Raffle's, and the draw fee.
    let rents: u64 = [PrizeEntry::SPACE, Raffle::SPACE]
        .iter()
        .map(|&space| test.svm.minimum_balance_for_rent_exemption(space))
        .sum();
    assert_eq!(test.lamports(&accounts.vault), draw_fee);
    assert_eq!(test.lamports(&vault.address), before - rents - draw_fee);

    let events = sent.events();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| event.stack_height == 3));
    assert_eq!(
        decode_event::<PrizeAllowlisted>(&events[0].data),
        PrizeAllowlisted {
            kind: PrizeKind::CoreCollection.into(),
            address: collection,
        }
    );
    let created = decode_event::<RaffleCreated>(&events[1].data);
    assert_eq!(created.raffle, address);
    assert_eq!(created.creator, vault.address);
    assert!(created.created_by_authority);
    assert_eq!(
        (
            created.escrow_kind,
            created.prize_mint,
            created.prize_amount,
            created.allowlist_kind,
            created.allowlist_address
        ),
        (
            EscrowKind::Core.into(),
            asset,
            1,
            PrizeKind::CoreCollection.into(),
            collection
        )
    );
    assert_fits_one_instructions_compute(&sent);
}

/// A partner's own vault raffles a Core asset with its entry, like a wallet
/// of the registry: the largest Core create there is, in a vault transaction.
#[test]
fn a_partners_vault_raffles_a_core_asset_with_its_entry() {
    let mut test = Test::new();
    test.init_config(settings(0));
    let deployer = test.deployer.insecure_clone();
    let partner = Vault::new(&mut test);
    let collection = core_collection(&mut test);
    let asset = core_collection_asset(&mut test, collection, partner.address);
    test.send(
        &[allowlist_add(
            deployer.pubkey(),
            PrizeKind::CoreCollection,
            collection,
        )],
        &[&deployer],
    );
    let accounts = create_core_raffle_accounts(partner.address, 1, asset, collection);
    let terms = longest_terms(test.now());

    // Before the partner is onboarded, its vault creates nothing.
    assert_eq!(
        partner.run_err(&mut test, create_core_raffle(&accounts, 1, &terms)),
        u32::from(RaffleError::CreatorNotApproved)
    );
    assert_eq!(core_owner(&test, &asset), partner.address);

    test.send(
        &[creator_add(
            deployer.pubkey(),
            partner.address,
            label("Partner X"),
        )],
        &[&deployer],
    );
    let create = create_core_raffle(&accounts, 1, &terms);
    let bytes = partner.creation_bytes(&test, std::slice::from_ref(&create));
    let sent = partner.run(&mut test, create);

    // The figure docs/instructions.md gives for a partner's Core create.
    assert_eq!(bytes, 1_118);
    let figure = format!(
        "a partner's largest create makes a `vault_transaction_create` of {} bytes",
        grouped(bytes)
    );
    assert!(INSTRUCTIONS.contains(&figure), "{figure}");

    let raffle = test.raffle(&accounts.raffle).unwrap();
    assert_eq!(raffle.creator, partner.address);
    assert_eq!(raffle.prize_mint, asset);
    assert_eq!(raffle.escrow_kind().unwrap(), EscrowKind::Core);
    assert_eq!(core_owner(&test, &asset), accounts.raffle);
    let created = sent.event::<RaffleCreated>();
    assert!(!created.created_by_authority);
    assert_eq!(
        (created.allowlist_kind, created.allowlist_address),
        (PrizeKind::CoreCollection.into(), collection)
    );
    assert_emitted_under_the_vault(&sent);
    assert_fits_one_instructions_compute(&sent);
}

/// Rotating the GM bot's key is one proposal too (registries §7f): the new
/// key in, then the old one out. The vault pays the new entry's rent first
/// and has the old one's back in the same transaction, so the rotation costs
/// it nothing.
#[test]
fn a_vault_rotates_a_creators_key_in_one_transaction() {
    let (mut test, vault) = handed_over();
    let (old, new) = (Keypair::new().pubkey(), Keypair::new().pubkey());
    vault.run(&mut test, creator_add(vault.address, old, label("GM bot")));
    let before = test.lamports(&vault.address);

    let sent = vault.run_all(
        &mut test,
        &[
            creator_add(vault.address, new, label("GM bot")),
            creator_remove(vault.address, old),
        ],
    );

    assert!(test.creator_entry(&new).is_some());
    assert!(test.creator_entry(&old).is_none());
    assert_eq!(test.lamports(&vault.address), before);
    let events = sent.events();
    assert_eq!(events.len(), 2);
    assert_eq!(decode_event::<CreatorAdded>(&events[0].data).wallet, new);
    assert_eq!(
        decode_event::<CreatorRemoved>(&events[1].data),
        CreatorRemoved { wallet: old }
    );
}

/// The bootstrap (registries §7a): the deployer's key seeds the registries
/// and then hands the authority on. The vault inherits the entries: it
/// removes what the deployer paid for, and their rent is the vault's.
#[test]
fn a_vault_inherits_the_registries_the_deployer_seeded() {
    let mut test = Test::new();
    let vault = Vault::new(&mut test);
    let deployer = test.deployer.insecure_clone();
    let gm_bot = Keypair::new().pubkey();
    let mint = token(&mut test, 9);
    test.init_config(settings(0));
    test.send(
        &[
            creator_add(deployer.pubkey(), gm_bot, label("GM bot")),
            allowlist_add(deployer.pubkey(), PrizeKind::Mint, mint),
            set_authority(deployer.pubkey(), vault.address),
        ],
        &[&deployer],
    );
    let seeded = (
        test.creator_entry(&gm_bot),
        test.prize_entry(PrizeKind::Mint, &mint),
    );

    vault.run(&mut test, accept_authority(vault.address));

    // The entries are as the deployer left them, and the deployer is out.
    assert_eq!(
        (
            test.creator_entry(&gm_bot),
            test.prize_entry(PrizeKind::Mint, &mint),
        ),
        seeded
    );
    for instruction in [
        creator_add(deployer.pubkey(), deployer.pubkey(), label("Deployer")),
        creator_remove(deployer.pubkey(), gm_bot),
        allowlist_remove(deployer.pubkey(), PrizeKind::Mint, mint),
    ] {
        let error = test.send_err(&[instruction], &[&deployer]);
        assert_eq!(error, u32::from(RaffleError::Unauthorized));
    }
    let rent = test
        .svm
        .minimum_balance_for_rent_exemption(CreatorEntry::SPACE)
        + test
            .svm
            .minimum_balance_for_rent_exemption(PrizeEntry::SPACE);
    let before = (
        test.lamports(&vault.address),
        test.lamports(&deployer.pubkey()),
    );

    vault.run_all(
        &mut test,
        &[
            creator_remove(vault.address, gm_bot),
            allowlist_remove(vault.address, PrizeKind::Mint, mint),
        ],
    );

    assert!(test.creator_entry(&gm_bot).is_none());
    assert!(test.prize_entry(PrizeKind::Mint, &mint).is_none());
    assert_eq!(
        (
            test.lamports(&vault.address),
            test.lamports(&deployer.pubkey()),
        ),
        (before.0 + rent, before.1)
    );
}

/// A cancel on mainnet is a proposal of the vault's (spec §3): the members
/// approve it, and the vault signs `cancel_raffle` inside Squads' execution.
/// Here the vault onboards a partner, the partner creates a raffle, and the
/// vault cancels it before its draw, with its reason. The partner, which
/// created the raffle, can't.
#[test]
fn a_vault_cancels_a_partners_raffle() {
    let (mut test, vault) = handed_over();
    let partner = test.stranger();
    let prize = nft(&mut test);
    give(&mut test, prize, partner.pubkey(), 1);
    vault.run_all(
        &mut test,
        &[
            creator_add(vault.address, partner.pubkey(), label("Partner X")),
            allowlist_add(vault.address, PrizeKind::Mint, prize),
        ],
    );
    let accounts = create_raffle_accounts(partner.pubkey(), 1, prize, PrizeKind::Mint, prize);
    let terms = terms(test.now());
    test.send(&[create_raffle(&accounts, 1, 1, &terms)], &[&partner]);
    let created = test.raffle(&accounts.raffle).unwrap();
    let by = |authority: Pubkey, reason: CancelReason| {
        cancel_raffle(
            &cancel_raffle_accounts(authority, accounts.raffle, None),
            reason,
        )
    };

    let error = test.send_err(&[by(partner.pubkey(), CancelReason::Other)], &[&partner]);
    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    let sent = vault.run(&mut test, by(vault.address, CancelReason::RulesDefect));

    assert_eq!(
        test.raffle(&accounts.raffle).unwrap(),
        Raffle {
            state: RaffleState::Cancelled.into(),
            cancel_reason: CancelReason::RulesDefect.into(),
            ..created
        }
    );
    assert_eq!(
        sent.event::<RaffleCancelled>(),
        RaffleCancelled {
            raffle: accounts.raffle,
            authority: vault.address,
            cancel_reason: CancelReason::RulesDefect.into(),
        }
    );
    assert_emitted_under_the_vault(&sent);
    // The prize stays in escrow, for the creator's reclaim.
    assert_eq!(test.tokens(&accounts.escrow), 1);
}

/// Spec D21, E-S9: a DAO Drop's prize comes back without a proposal, and so
/// does its rent. Nobody enters the vault's raffle of a token, nor its raffle
/// of a pig, and once they end a stranger returns each prize to the vault: a
/// reclaim is anyone's to ask for, and pays only the raffle's creator. Then
/// anyone closes both raffles, and the vault has back every lamport of their
/// Raffles, of the token's escrow and of their draw-fee vaults. The vault
/// signs nothing, and its members approve nothing.
#[test]
fn a_dao_drops_prize_and_rent_come_back_to_the_vault_without_a_proposal() {
    let (mut test, vault) = handed_over();
    let prize = nft(&mut test);
    give(&mut test, prize, vault.address, 1);
    let mut token_raffle = create_raffle_accounts(vault.address, 1, prize, PrizeKind::Mint, prize);
    token_raffle.creator_entry = None;
    let collection = core_collection(&mut test);
    let pig = core_collection_asset(&mut test, collection, vault.address);
    let mut pig_raffle = create_core_raffle_accounts(vault.address, 2, pig, collection);
    pig_raffle.creator_entry = None;
    let terms = terms(test.now());
    vault.run_all(
        &mut test,
        &[
            allowlist_add(vault.address, PrizeKind::Mint, prize),
            create_raffle(&token_raffle, 1, 1, &terms),
        ],
    );
    vault.run_all(
        &mut test,
        &[
            allowlist_add(vault.address, PrizeKind::CoreCollection, collection),
            create_core_raffle(&pig_raffle, 2, &terms),
        ],
    );
    let vaults_token = get_associated_token_address(&vault.address, &prize);
    assert_eq!(
        (test.tokens(&vaults_token), core_owner(&test, &pig)),
        (0, pig_raffle.raffle)
    );
    test.set_time(terms.end_ts);
    let stranger = test.stranger();

    let token =
        reclaim_prize_accounts(stranger.pubkey(), token_raffle.raffle, vault.address, prize);
    let asset = reclaim_core_prize_accounts(
        stranger.pubkey(),
        pig_raffle.raffle,
        vault.address,
        pig,
        Some(collection),
    );
    let sent = [
        test.send(&[reclaim_prize(&token)], &[&stranger]),
        test.send(&[reclaim_core_prize(&asset)], &[&stranger]),
    ];

    assert_eq!(test.tokens(&vaults_token), 1);
    assert_eq!(core_owner(&test, &pig), vault.address);
    for (sent, raffle) in sent.iter().zip([token_raffle.raffle, pig_raffle.raffle]) {
        let event = sent.event::<PrizeReclaimed>();
        assert_eq!(
            (event.raffle, event.creator, event.caller),
            (raffle, vault.address, stranger.pubkey())
        );
        // Right under the stranger's instruction: no vault transaction.
        assert_eq!(sent.events()[0].stack_height, 2);
        let raffle = test.raffle(&raffle).unwrap();
        assert_eq!(
            (raffle.state().unwrap(), raffle.prize_out),
            (RaffleState::Settled, true)
        );
    }

    // Anyone closes both, and the vault has every lamport of them.
    let raffles = [token_raffle.raffle, pig_raffle.raffle];
    let held = test.lamports(&token_raffle.escrow)
        + raffles
            .iter()
            .map(|raffle| test.lamports(raffle) + test.lamports(&pda::vault(raffle).0))
            .sum::<u64>();
    let before = test.lamports(&vault.address);
    let closes = [
        close_raffle(&close_raffle_accounts(
            token_raffle.raffle,
            vault.address,
            prize,
        )),
        close_core_raffle(&close_core_raffle_accounts(
            pig_raffle.raffle,
            vault.address,
        )),
    ];
    for (close, raffle) in closes.into_iter().zip(raffles) {
        let sent = test.send(&[close], &[]);
        assert_eq!(
            sent.event::<RaffleClosed>(),
            RaffleClosed {
                raffle,
                creator: vault.address,
            }
        );
        assert_eq!(sent.events()[0].stack_height, 2);
        assert!(test.raffle(&raffle).is_none());
    }
    assert_eq!(test.lamports(&vault.address), before + held);
}

/// Spec E-E12 and D10: a raffle that the vault created is the vault's, and
/// the vault is the one wallet that can't enter it. The multisig's members
/// are wallets of their own: a member's personal key is not the creator's,
/// and each member enters the vault's raffle with a pig it holds. The vault's
/// own claim is refused, as a vault transaction that its members approved.
#[test]
fn the_vaults_members_enter_its_raffle_and_the_vault_does_not() {
    let (mut test, vault) = handed_over();
    // Rules that the pigs here meet, which the vault sets.
    let collection = core_collection(&mut test);
    let rules = piggy_rules(Keypair::new().pubkey(), test.payer.pubkey(), collection);
    vault.run(
        &mut test,
        update_config(
            vault.address,
            ConfigUpdate {
                membership_rules: Some(rules),
                ..ConfigUpdate::default()
            },
        ),
    );
    // A DAO Drop: the vault lists a token and raffles one of it.
    let prize = token(&mut test, 6);
    give(&mut test, prize, vault.address, 1);
    let mut accounts = create_raffle_accounts(vault.address, 1, prize, PrizeKind::Mint, prize);
    accounts.creator_entry = None;
    accounts.prize_metadata = None;
    let terms = terms(test.now());
    vault.run_all(
        &mut test,
        &[
            allowlist_add(vault.address, PrizeKind::Mint, prize),
            create_raffle(&accounts, 1, 1, &terms),
        ],
    );
    let raffle = accounts.raffle;
    assert_eq!(test.raffle(&raffle).unwrap().creator, vault.address);

    // Each member enters with a pig of its own, and pays its rent.
    for member in vault.members() {
        test.svm
            .airdrop(&member.pubkey(), LAMPORTS_PER_SOL)
            .unwrap();
        let pig = core_collection_asset(&mut test, collection, member.pubkey());
        let claim = claim_entries(member.pubkey(), raffle, &[Nft::asset(PIGGY_GANG, &pig)]);
        test.send(&[claim], &[member]);
        let position = test.entry_position(&raffle, &member.pubkey()).unwrap();
        assert_eq!(position.entries_claimed, 1);
    }
    assert_eq!(test.raffle(&raffle).unwrap().total_entries, 3);

    // The vault, with a pig of its own, can't.
    let pig = core_collection_asset(&mut test, collection, vault.address);
    let claim = claim_entries(vault.address, raffle, &[Nft::asset(PIGGY_GANG, &pig)]);
    assert_eq!(
        vault.run_err(&mut test, claim),
        u32::from(RaffleError::CreatorCannotEnter)
    );
    assert_eq!(test.entry_position(&raffle, &vault.address), None);
}

/// What the program refuses a wallet, it refuses a vault: the members'
/// approvals are no way around a check.
#[test]
fn a_vault_is_refused_what_the_registries_do_not_take() {
    let (mut test, vault) = handed_over();
    let wallet = test.stranger().pubkey();

    let error = vault.run_err(
        &mut test,
        creator_add(vault.address, Pubkey::default(), label("Nobody")),
    );
    assert_eq!(error, u32::from(RaffleError::InvalidCreator));
    let error = vault.run_err(
        &mut test,
        allowlist_add(vault.address, PrizeKind::Mint, wallet),
    );
    assert_eq!(error, u32::from(RaffleError::InvalidPrizeAddress));
    assert!(test.prize_entry(PrizeKind::Mint, &wallet).is_none());
}

/// The members decide what the vault signs: one approval of three is below
/// the threshold, and Squads doesn't execute.
#[test]
fn a_vault_signs_nothing_below_the_threshold() {
    let (mut test, vault) = handed_over();
    let before = test.config();

    let error = vault.refused_below_the_threshold(&mut test, update_config(vault.address, pause()));

    assert_eq!(error, squads::INVALID_PROPOSAL_STATUS);
    assert_eq!(test.config(), before);
}

/// Nobody but Squads makes the vault sign: its address in a transaction of
/// someone else's is a name without a signature.
#[test]
fn a_vault_signs_only_through_squads() {
    let (mut test, vault) = handed_over();
    let before = test.config();
    let mut instruction = update_config(vault.address, pause());
    instruction.accounts[0].is_signer = false;

    let error = test.send_err(&[instruction], &[]);

    assert_eq!(error, u32::from(ErrorCode::AccountNotSigner));
    assert_eq!(test.config(), before);
}

/// The mistake the transfer's second step is there for (registries §6): the
/// authority proposes the multisig account in place of its vault. Nothing can
/// sign for the multisig account, so with a one-step transfer the config
/// would be lost. Here the proposal just stays open until the authority
/// replaces it.
#[test]
fn the_multisig_account_never_becomes_the_authority() {
    let mut test = Test::new();
    let vault = Vault::new(&mut test);
    let deployer = test.deployer.insecure_clone();
    test.init_config(settings(0));
    test.send(
        &[set_authority(deployer.pubkey(), vault.multisig)],
        &[&deployer],
    );

    // Squads signs for the vault alone: a vault transaction that needs the
    // multisig account's signature is one it refuses to execute.
    let error = vault.refused(&mut test, accept_authority(vault.multisig));
    assert_eq!(error, squads::INVALID_ACCOUNT);
    // Without the signature, the multisig account is a name the program
    // doesn't take.
    let mut unsigned = accept_authority(vault.multisig);
    unsigned.accounts[0].is_signer = false;
    let error = vault.run_err(&mut test, unsigned);
    assert_eq!(error, u32::from(ErrorCode::AccountNotSigner));
    // And the vault isn't the one proposed.
    let error = vault.run_err(&mut test, accept_authority(vault.address));
    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    assert_eq!(test.config().authority, deployer.pubkey());
    assert_eq!(test.config().pending_authority, vault.multisig);

    // The deployer is still in charge, and proposes the vault itself.
    test.send(
        &[set_authority(deployer.pubkey(), vault.address)],
        &[&deployer],
    );
    vault.run(&mut test, accept_authority(vault.address));
    assert_eq!(test.config().authority, vault.address);
}
