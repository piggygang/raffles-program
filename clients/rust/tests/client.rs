//! The typed client against its own IDL. What it shares with the program is
//! checked from the program's side, where both are at hand:
//! programs/raffles/tests/integration/interface.rs.

// Test code may panic; the lints are for the crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use {
    anchor_lang::{
        prelude::Pubkey,
        solana_program::{
            instruction::{AccountMeta, Instruction},
            system_program,
        },
        Discriminator, Event, InstructionData, ToAccountMetas,
    },
    raffles_client::{client, events, parsers, pda, read_event, types, EVENT_TAG, ID, IDL},
};

/// An event instruction's data: the tag, then the event.
fn event_instruction(event: &impl Event) -> Vec<u8> {
    [EVENT_TAG, &event.data()].concat()
}

#[test]
fn the_program_id_is_the_idls_address() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();

    assert_eq!(idl["address"], ID.to_string());
}

#[test]
fn read_event_reads_an_event_instruction() {
    let closed = events::RaffleClosed {
        raffle: Pubkey::new_from_array([1; 32]),
        creator: Pubkey::new_from_array([2; 32]),
    };

    match read_event(&event_instruction(&closed)) {
        Some(Ok(parsers::Event::RaffleClosed(event))) => {
            assert_eq!(event.raffle, closed.raffle);
            assert_eq!(event.creator, closed.creator);
        }
        _ => panic!("not read as a RaffleClosed"),
    }
}

/// The events the admin change log is made of (docs/events.md): each one of
/// the two registries reads back as itself, field for field.
#[test]
fn read_event_reads_the_registry_events() {
    let (wallet, address) = (
        Pubkey::new_from_array([1; 32]),
        Pubkey::new_from_array([2; 32]),
    );
    let mut label = [0; 32];
    label[..6].copy_from_slice(b"GM bot");
    // A `PrizeKind`'s byte: a Core collection.
    let kind = 2;

    match read_event(&event_instruction(&events::CreatorAdded { wallet, label })) {
        Some(Ok(parsers::Event::CreatorAdded(event))) => {
            assert_eq!(event.wallet, wallet);
            // The entry's 32 bytes, padding included.
            assert_eq!(event.label, label);
        }
        _ => panic!("not read as a CreatorAdded"),
    }
    match read_event(&event_instruction(&events::CreatorRemoved { wallet })) {
        Some(Ok(parsers::Event::CreatorRemoved(event))) => assert_eq!(event.wallet, wallet),
        _ => panic!("not read as a CreatorRemoved"),
    }
    match read_event(&event_instruction(&events::PrizeAllowlisted {
        kind,
        address,
    })) {
        Some(Ok(parsers::Event::PrizeAllowlisted(event))) => {
            assert_eq!((event.kind, event.address), (kind, address));
        }
        _ => panic!("not read as a PrizeAllowlisted"),
    }
    match read_event(&event_instruction(&events::PrizeDelisted { kind, address })) {
        Some(Ok(parsers::Event::PrizeDelisted(event))) => {
            assert_eq!((event.kind, event.address), (kind, address));
        }
        _ => panic!("not read as a PrizeDelisted"),
    }
}

#[test]
fn read_event_passes_over_an_instruction_that_is_no_event() {
    // An instruction's own data starts with its discriminator, not the tag.
    assert!(read_event(client::args::AcceptAuthority::DISCRIMINATOR).is_none());
    assert!(read_event(&[]).is_none());
    // The tag is eight bytes, and all of them count.
    assert!(read_event(&EVENT_TAG[..7]).is_none());
}

#[test]
fn read_event_reports_an_event_this_release_does_not_know() {
    let unknown = [EVENT_TAG, &[0xff; 8], &[0; 32]].concat();

    assert!(matches!(read_event(&unknown), Some(Err(_))));
    // An event cut short is no better.
    let closed = events::RaffleClosed {
        raffle: Pubkey::new_from_array([1; 32]),
        creator: Pubkey::new_from_array([2; 32]),
    };
    let data = event_instruction(&closed);
    assert!(matches!(read_event(&data[..data.len() - 1]), Some(Err(_))));
}

/// What the client builds, its own parser reads back: the program, the
/// accounts with who signs and what is written, and the arguments as the IDL
/// lays them out.
#[test]
fn an_instruction_the_client_builds_reads_back_as_itself() {
    let authority = Pubkey::new_from_array([1; 32]);
    let accounts = client::accounts::UpdateConfig {
        authority,
        config: pda::config().0,
        event_authority: pda::event_authority().0,
        program: ID,
    };
    let update = types::ConfigUpdate {
        paused: Some(true),
        membership_rules: None,
        entry_cap: Some(5),
        full_gang_bonus: None,
        min_duration: None,
        max_duration: None,
    };
    let instruction = Instruction::new_with_bytes(
        ID,
        &client::args::UpdateConfig { update }.data(),
        accounts.to_account_metas(None),
    );

    // A pause and a cap: the discriminator, one byte per setting, and one
    // more for each of the two the update names.
    assert_eq!(instruction.data.len(), 8 + 6 + 2);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::UpdateConfig { accounts, args }) => {
            assert_eq!(accounts.authority, authority);
            assert_eq!(accounts.config, pda::config().0);
            assert_eq!(args.update.paused, Some(true));
            assert_eq!(args.update.entry_cap, Some(5));
            assert!(args.update.membership_rules.is_none());
            assert_eq!(args.update.max_duration, None);
        }
        _ => panic!("not read as an UpdateConfig"),
    }

    // Under another program's address it is no instruction of this one.
    let elsewhere = Instruction {
        program_id: Pubkey::new_from_array([9; 32]),
        ..instruction
    };
    assert!(parsers::Instruction::parse(&elsewhere).is_err());
}

/// The program's ProgramData account is the upgradeable loader's address for
/// the program, which the IDL gives `init_config` as a fixed account.
#[test]
fn the_program_data_address_is_the_one_the_idl_gives_init_config() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let init_config = idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|instruction| instruction["name"] == "init_config")
        .unwrap();
    let program_data = init_config["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["name"] == "program_data")
        .unwrap();

    assert_eq!(program_data["address"], pda::program_data().0.to_string());
}

#[test]
fn the_seed_prefixes_are_the_idls_constants() {
    let raffle = Pubkey::new_from_array([7; 32]);
    let wallet = Pubkey::new_from_array([8; 32]);
    let nft = Pubkey::new_from_array([9; 32]);

    assert_eq!(
        pda::config(),
        Pubkey::find_program_address(&[b"config"], &ID)
    );
    assert_eq!(
        pda::entry_position(&raffle, &wallet),
        Pubkey::find_program_address(&[b"position", raffle.as_ref(), wallet.as_ref()], &ID)
    );
    // No instruction names a receipt among its own accounts, so the IDL
    // derives no address to hold this one to: its prefix is the IDL's
    // constant.
    assert_eq!(
        pda::entry_receipt(&raffle, &nft),
        Pubkey::find_program_address(&[b"receipt", raffle.as_ref(), nft.as_ref()], &ID)
    );
    assert_ne!(
        pda::entry_receipt(&raffle, &nft),
        pda::entry_receipt(&nft, &raffle)
    );
}

/// The seeds the IDL gives `account` of `instruction`, and the program it
/// derives the address under: the raffles program, unless it names another.
/// `value` is what a seed that isn't a constant stands for: an argument, an
/// account's address, or a field of an account.
fn derived(
    idl: &serde_json::Value,
    instruction: &str,
    account: &str,
    value: &dyn Fn(&str) -> Vec<u8>,
) -> (Pubkey, u8) {
    let bytes = |seed: &serde_json::Value| -> Vec<u8> {
        seed["value"]
            .as_array()
            .unwrap()
            .iter()
            .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
            .collect()
    };
    let pda = &idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == instruction)
        .unwrap()["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == account)
        .unwrap()["pda"];
    let seeds: Vec<Vec<u8>> = pda["seeds"]
        .as_array()
        .unwrap_or_else(|| panic!("the IDL gives {instruction}'s {account} no seeds"))
        .iter()
        .map(|seed| match seed["kind"].as_str().unwrap() {
            "const" => bytes(seed),
            "arg" | "account" => value(seed["path"].as_str().unwrap()),
            other => panic!("a seed of kind {other}"),
        })
        .collect();
    let seeds: Vec<&[u8]> = seeds.iter().map(Vec::as_slice).collect();
    let program = match pda["program"]["kind"].as_str() {
        None => ID,
        Some("const") => Pubkey::try_from(bytes(&pda["program"]).as_slice()).unwrap(),
        Some(other) => panic!("a program of kind {other}"),
    };
    Pubkey::find_program_address(&seeds, &program)
}

/// A registry entry's address derives from its instruction's arguments, and
/// the IDL says how: the seeds it gives `creator_entry` and `prize_entry`.
/// `pda` is written by hand, and derives the same address from the same
/// values.
#[test]
fn the_registry_entries_are_where_the_idl_derives_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let (wallet, address, kind) = (
        Pubkey::new_from_array([7; 32]),
        Pubkey::new_from_array([8; 32]),
        2_u8,
    );
    // An argument as a seed: a key is its 32 bytes, and the kind its one.
    let argument = |name: &str| match name {
        "wallet" => wallet.to_bytes().to_vec(),
        "address" => address.to_bytes().to_vec(),
        "kind" => vec![kind],
        other => panic!("no argument {other}"),
    };

    for instruction in ["creator_add", "creator_remove"] {
        assert_eq!(
            derived(&idl, instruction, "creator_entry", &argument),
            pda::creator_entry(&wallet),
            "{instruction}"
        );
    }
    for instruction in ["allowlist_add", "allowlist_remove"] {
        assert_eq!(
            derived(&idl, instruction, "prize_entry", &argument),
            pda::prize_entry(kind, &address),
            "{instruction}"
        );
    }
}

/// `create_raffle` derives its addresses from its accounts and its `nonce`,
/// the vault from the raffle it creates, and two of them under other
/// programs: the prize's Token Metadata account and the Raffle's associated
/// token account. `pda` has each one.
#[test]
fn the_accounts_of_create_raffle_are_where_the_idl_derives_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let (creator, prize_mint, address, kind, nonce) = (
        Pubkey::new_from_array([7; 32]),
        Pubkey::new_from_array([8; 32]),
        Pubkey::new_from_array([9; 32]),
        0_u8,
        0x0807_0605_0403_0201_u64,
    );
    let (raffle, _) = pda::raffle(&creator, nonce);
    // An account as a seed is its address, and an argument its bytes. The
    // prize's entry is the one address made of an account's own fields: no
    // client can derive it without the entry, and `pda` takes the two values.
    let value = |path: &str| match path {
        "creator" => creator.to_bytes().to_vec(),
        "prize_mint" => prize_mint.to_bytes().to_vec(),
        "raffle" => raffle.to_bytes().to_vec(),
        "nonce" => nonce.to_le_bytes().to_vec(),
        "prize_entry.kind" => vec![kind],
        "prize_entry.address" => address.to_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    let at = |account: &str| derived(&idl, "create_raffle", account, &value);

    assert_eq!(at("config"), pda::config());
    assert_eq!(at("creator_entry"), pda::creator_entry(&creator));
    assert_eq!(at("prize_entry"), pda::prize_entry(kind, &address));
    assert_eq!(at("raffle"), pda::raffle(&creator, nonce));
    assert_eq!(at("vault"), pda::vault(&raffle));
    assert_eq!(at("prize_metadata"), pda::token_metadata(&prize_mint));
    assert_eq!(at("escrow"), pda::token_escrow(&raffle, &prize_mint));
}

/// `create_core_raffle` derives the same raffle, vault and entries from its
/// accounts and its `nonce`. The asset and its collection are the caller's
/// to pass: the IDL gives neither an address, and mpl-core's own.
#[test]
fn the_accounts_of_create_core_raffle_are_where_the_idl_derives_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let (creator, collection, nonce) = (
        Pubkey::new_from_array([7; 32]),
        Pubkey::new_from_array([9; 32]),
        0x0807_0605_0403_0201_u64,
    );
    // A `PrizeKind`'s byte: a Core collection.
    let kind = 2_u8;
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "creator" => creator.to_bytes().to_vec(),
        "raffle" => raffle.to_bytes().to_vec(),
        "nonce" => nonce.to_le_bytes().to_vec(),
        "prize_entry.kind" => vec![kind],
        "prize_entry.address" => collection.to_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    let at = |account: &str| derived(&idl, "create_core_raffle", account, &value);

    assert_eq!(at("config"), pda::config());
    assert_eq!(at("creator_entry"), pda::creator_entry(&creator));
    assert_eq!(at("prize_entry"), pda::prize_entry(kind, &collection));
    assert_eq!(at("raffle"), pda::raffle(&creator, nonce));
    assert_eq!(at("vault"), pda::vault(&raffle));

    let accounts = idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == "create_core_raffle")
        .unwrap()["accounts"]
        .as_array()
        .unwrap();
    let account = |name: &str| accounts.iter().find(|each| each["name"] == name).unwrap();
    for name in ["prize_asset", "prize_collection"] {
        assert!(account(name)["address"].is_null(), "{name}");
        assert!(account(name)["pda"].is_null(), "{name}");
    }
    assert_eq!(
        account("mpl_core_program")["address"],
        "CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d"
    );
}

/// `claim_entries` takes `Config` at its one address, and the raffle at the
/// address of the raffle's own creator and nonce: an address made of the
/// account's own fields, as a prize's entry is, which the caller passes. The
/// wallet's position derives from the raffle and the wallet, so a client
/// places it. Those are all the IDL knows. Each NFT of a claim brings its
/// accounts after the instruction's own, its receipt last, and a caller
/// appends them to what the client builds.
#[test]
fn the_accounts_of_claim_entries_are_its_own_and_a_callers_nfts() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (creator, nonce, wallet) = (key(7), 0x0807_0605_0403_0201_u64, key(1));
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        "raffle" => raffle.to_bytes().to_vec(),
        "wallet" => wallet.to_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    let at = |account: &str| derived(&idl, "claim_entries", account, &value);

    assert_eq!(at("config"), pda::config());
    assert_eq!(at("raffle"), pda::raffle(&creator, nonce));
    assert_eq!(at("entry_position"), pda::entry_position(&raffle, &wallet));

    let listed: Vec<&str> = idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == "claim_entries")
        .unwrap()["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|account| account["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        listed,
        [
            "wallet",
            "config",
            "raffle",
            "entry_position",
            "system_program",
            "event_authority",
            "program"
        ]
    );

    // A claim with a Token Metadata NFT under the raffle's first rule, and a
    // Core asset under its third: the wallet's token account and the mint's
    // metadata, then the asset, which nobody writes and nobody signs for.
    // After each NFT's own accounts comes its receipt, which the claim
    // creates: writable, at the address of the raffle and the NFT.
    let (token_account, mint, asset) = (key(2), key(3), key(4));
    let mut accounts = client::accounts::ClaimEntries {
        wallet,
        config: pda::config().0,
        raffle,
        entry_position: pda::entry_position(&raffle, &wallet).0,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: ID,
    }
    .to_account_metas(None);
    assert_eq!(accounts.len(), listed.len());
    // What the claim writes of its own: the wallet, which pays, the raffle
    // and the position.
    let written: Vec<bool> = accounts.iter().map(|meta| meta.is_writable).collect();
    assert_eq!(written, [true, false, true, true, false, false, false]);
    accounts.push(AccountMeta::new_readonly(token_account, false));
    accounts.push(AccountMeta::new_readonly(
        pda::token_metadata(&mint).0,
        false,
    ));
    accounts.push(AccountMeta::new(
        pda::entry_receipt(&raffle, &mint).0,
        false,
    ));
    accounts.push(AccountMeta::new_readonly(asset, false));
    accounts.push(AccountMeta::new(
        pda::entry_receipt(&raffle, &asset).0,
        false,
    ));
    let instruction = Instruction::new_with_bytes(
        ID,
        &client::args::ClaimEntries {
            rule_indexes: vec![0, 2],
        }
        .data(),
        accounts,
    );

    // The discriminator, the count and the two indexes.
    assert_eq!(instruction.data.len(), 8 + 4 + 2);
    // The client's parser reads the instruction's own accounts, and passes
    // over the NFTs' after them.
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::ClaimEntries { accounts, args }) => {
            assert_eq!((accounts.wallet, accounts.raffle), (wallet, raffle));
            assert_eq!(
                accounts.entry_position,
                pda::entry_position(&raffle, &wallet).0
            );
            assert_eq!(args.rule_indexes, vec![0, 2]);
        }
        _ => panic!("not read as a ClaimEntries"),
    }
}

/// An optional account that isn't there is the program's own address in its
/// place: Anchor's convention, which the client follows for `create_raffle`'s
/// two, and for `request_draw`'s and `cancel_raffle`'s one each below.
#[test]
fn an_optional_account_that_is_not_passed_is_the_programs_address() {
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let accounts = |creator_entry, prize_metadata| client::accounts::CreateRaffle {
        creator: key(1),
        config: pda::config().0,
        creator_entry,
        prize_entry: key(2),
        raffle: key(3),
        vault: key(12),
        prize_mint: key(4),
        prize_metadata,
        creator_token: key(5),
        escrow: key(6),
        token_program: key(7),
        associated_token_program: key(8),
        system_program: key(9),
        event_authority: pda::event_authority().0,
        program: ID,
    };

    let without = accounts(None, None).to_account_metas(None);
    let with = accounts(Some(key(10)), Some(key(11))).to_account_metas(None);

    // The same accounts in the same places, whichever are there.
    assert_eq!(without.len(), with.len());
    for (index, name) in [(2, "creator_entry"), (7, "prize_metadata")] {
        assert_eq!(without[index].pubkey, ID, "{name}");
        assert!(
            !without[index].is_signer && !without[index].is_writable,
            "{name}"
        );
    }
    assert_eq!((with[2].pubkey, with[7].pubkey), (key(10), key(11)));
}

/// `request_draw` takes `Config` at its one address, the raffle at the
/// address of its own creator and nonce, and the raffle's vault, which the
/// IDL derives from the raffle. The SlotHashes sysvar, the VRF provider's
/// network state and its program are at fixed addresses, which the IDL
/// gives. The provider's treasury and the request account are the caller's:
/// the first is named in the network state's data, and the second derives
/// from the request's seed, which the IDL can't make. So is the previous
/// request of a later one, which derives from the raffle's `vrf_seed`, and
/// is the program's address for a first request. Nothing signs.
#[test]
fn the_accounts_of_request_draw_are_where_the_idl_places_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (creator, nonce) = (key(7), 0x0807_0605_0403_0201_u64);
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        "raffle" => raffle.to_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    let at = |account: &str| derived(&idl, "request_draw", account, &value);

    assert_eq!(at("config"), pda::config());
    assert_eq!(at("raffle"), pda::raffle(&creator, nonce));
    assert_eq!(at("vault"), pda::vault(&raffle));

    let accounts = idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == "request_draw")
        .unwrap()["accounts"]
        .as_array()
        .unwrap();
    let account = |name: &str| accounts.iter().find(|each| each["name"] == name).unwrap();
    assert_eq!(
        account("slot_hashes")["address"],
        "SysvarS1otHashes111111111111111111111111111"
    );
    assert_eq!(
        account("vrf_network_state")["address"],
        pda::vrf_network_state().0.to_string()
    );
    assert_eq!(
        account("vrf_program")["address"],
        "VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y"
    );
    for name in ["vrf_treasury", "vrf_previous_request", "vrf_request"] {
        assert!(account(name)["address"].is_null(), "{name}");
        assert!(account(name)["pda"].is_null(), "{name}");
    }
    assert_eq!(account("vrf_previous_request")["optional"], true);
    assert!(accounts.iter().all(|each| each["signer"].is_null()));

    // A request that names a slot: its seed, the request account at ORAO's
    // address for it, and the treasury that the caller read from ORAO's
    // network state.
    let (slot, slot_hash, treasury) = (512_345_678_u64, [2; 32], key(9));
    let accounts_of = |request: u32, vrf_previous_request: Option<Pubkey>| {
        client::accounts::RequestDraw {
            config: pda::config().0,
            raffle,
            vault: pda::vault(&raffle).0,
            slot_hashes: Pubkey::from_str_const("SysvarS1otHashes111111111111111111111111111"),
            vrf_network_state: pda::vrf_network_state().0,
            vrf_treasury: treasury,
            vrf_previous_request,
            vrf_request: pda::vrf_request(&raffles_client::draw_seed(&raffle, request, &slot_hash))
                .0,
            vrf_program: Pubkey::from_str_const("VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y"),
            system_program: system_program::ID,
            event_authority: pda::event_authority().0,
            program: ID,
        }
        .to_account_metas(None)
    };
    // A first request, and the second, which replaces it.
    let seed = raffles_client::draw_seed(&raffle, 1, &slot_hash);
    let first = accounts_of(1, None);
    let second = accounts_of(2, Some(pda::vrf_request(&seed).0));
    for metas in [&first, &second] {
        assert_eq!(metas.len(), accounts.len());
        assert!(metas.iter().all(|meta| !meta.is_signer));
        // What it writes: the raffle, the vault, and the provider's three.
        let written: Vec<bool> = metas.iter().map(|meta| meta.is_writable).collect();
        assert_eq!(
            written,
            [false, true, true, false, true, true, false, true, false, false, false, false]
        );
    }
    // The previous request's place: the program's address for a first.
    assert_eq!(
        (first[6].pubkey, second[6].pubkey),
        (ID, pda::vrf_request(&seed).0)
    );
    let instruction =
        Instruction::new_with_bytes(ID, &client::args::RequestDraw { slot }.data(), second);

    // The discriminator and the slot.
    assert_eq!(instruction.data.len(), 8 + 8);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::RequestDraw { accounts, args }) => {
            assert_eq!(
                (accounts.raffle, accounts.vault),
                (raffle, pda::vault(&raffle).0)
            );
            assert_eq!(
                accounts.vrf_previous_request,
                Some(pda::vrf_request(&seed).0)
            );
            assert_eq!(
                accounts.vrf_request,
                pda::vrf_request(&raffles_client::draw_seed(&raffle, 2, &slot_hash)).0
            );
            assert_eq!(args.slot, slot);
        }
        _ => panic!("not read as a RequestDraw"),
    }
}

/// `cancel_raffle` takes the authority, which signs, `Config` at its one
/// address, and the raffle where the IDL derives it from its own fields, its
/// creator and its nonce: the caller reads the raffle for them. The
/// break-glass cancel takes ORAO's request account for the raffle's
/// `vrf_seed`, which the IDL can't derive, and a cancel before the request
/// the program's address in its place. Only the raffle is written.
#[test]
fn the_accounts_of_cancel_raffle_are_where_the_idl_places_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (authority, creator, nonce) = (key(1), key(7), 0x0807_0605_0403_0201_u64);
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    let at = |account: &str| derived(&idl, "cancel_raffle", account, &value);

    assert_eq!(at("config"), pda::config());
    assert_eq!(at("raffle"), pda::raffle(&creator, nonce));
    let accounts = idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == "cancel_raffle")
        .unwrap()["accounts"]
        .as_array()
        .unwrap();
    let request = accounts
        .iter()
        .find(|each| each["name"] == "vrf_request")
        .unwrap();
    assert!(request["address"].is_null() && request["pda"].is_null());
    assert_eq!(request["optional"], true);

    let seed = raffles_client::draw_seed(&raffle, 1, &[2; 32]);
    let accounts_of = |vrf_request: Option<Pubkey>| {
        client::accounts::CancelRaffle {
            authority,
            config: pda::config().0,
            raffle,
            vrf_request,
            event_authority: pda::event_authority().0,
            program: ID,
        }
        .to_account_metas(None)
    };
    let before_the_request = accounts_of(None);
    let break_glass = accounts_of(Some(pda::vrf_request(&seed).0));
    for metas in [&before_the_request, &break_glass] {
        assert_eq!(metas.len(), accounts.len());
        let signed: Vec<bool> = metas.iter().map(|meta| meta.is_signer).collect();
        assert_eq!(signed, [true, false, false, false, false, false]);
        let written: Vec<bool> = metas.iter().map(|meta| meta.is_writable).collect();
        assert_eq!(written, [false, false, true, false, false, false]);
    }
    assert_eq!(
        (before_the_request[3].pubkey, break_glass[3].pubkey),
        (ID, pda::vrf_request(&seed).0)
    );
    // `DrawStuck`, a `CancelReason`'s byte.
    let instruction = Instruction::new_with_bytes(
        ID,
        &client::args::CancelRaffle { reason: 4 }.data(),
        break_glass,
    );

    // The discriminator and the reason.
    assert_eq!(instruction.data.len(), 8 + 1);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::CancelRaffle { accounts, args }) => {
            assert_eq!((accounts.authority, accounts.raffle), (authority, raffle));
            assert_eq!(accounts.vrf_request, Some(pda::vrf_request(&seed).0));
            assert_eq!(args.reason, 4);
        }
        _ => panic!("not read as a CancelRaffle"),
    }
}

/// `fulfill_draw` takes the raffle and the winner's position where the IDL
/// derives them from their own fields: the raffle from its creator and its
/// nonce, and the position from the raffle and its wallet. The caller reads
/// both accounts, and passes them with ORAO's request account for the
/// raffle's `vrf_seed`. No account signs, and only the raffle is written.
#[test]
fn the_accounts_of_fulfill_draw_are_where_the_idl_places_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (creator, nonce, wallet) = (key(7), 0x0807_0605_0403_0201_u64, key(8));
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        "raffle" => raffle.to_bytes().to_vec(),
        "entry_position.wallet" => wallet.to_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    let at = |account: &str| derived(&idl, "fulfill_draw", account, &value);

    assert_eq!(at("raffle"), pda::raffle(&creator, nonce));
    assert_eq!(at("entry_position"), pda::entry_position(&raffle, &wallet));

    let accounts = idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == "fulfill_draw")
        .unwrap()["accounts"]
        .as_array()
        .unwrap();
    let request = accounts
        .iter()
        .find(|each| each["name"] == "vrf_request")
        .unwrap();
    assert!(request["address"].is_null() && request["pda"].is_null());
    assert!(accounts.iter().all(|each| each["signer"].is_null()));

    // The raffle's first request, as the raffle's `vrf_seed` names it.
    let seed = raffles_client::draw_seed(&raffle, 1, &[2; 32]);
    let metas = client::accounts::FulfillDraw {
        raffle,
        vrf_request: pda::vrf_request(&seed).0,
        entry_position: pda::entry_position(&raffle, &wallet).0,
        event_authority: pda::event_authority().0,
        program: ID,
    }
    .to_account_metas(None);
    assert_eq!(metas.len(), accounts.len());
    assert!(metas.iter().all(|meta| !meta.is_signer));
    let written: Vec<bool> = metas.iter().map(|meta| meta.is_writable).collect();
    assert_eq!(written, [true, false, false, false, false]);
    let instruction = Instruction::new_with_bytes(ID, &client::args::FulfillDraw {}.data(), metas);

    // The discriminator, and no argument.
    assert_eq!(instruction.data.len(), 8);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::FulfillDraw { accounts, .. }) => {
            assert_eq!(
                (accounts.raffle, accounts.entry_position),
                (raffle, pda::entry_position(&raffle, &wallet).0)
            );
            assert_eq!(accounts.vrf_request, pda::vrf_request(&seed).0);
        }
        _ => panic!("not read as a FulfillDraw"),
    }
}

/// The instruction `name` of the IDL's, as JSON.
fn instruction_of<'a>(idl: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == name)
        .unwrap_or_else(|| panic!("the IDL has no {name}"))
}

/// The account `name` of the IDL's `instruction`, as JSON.
fn account_of<'a>(instruction: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    instruction["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["name"] == name)
        .unwrap_or_else(|| panic!("{} has no {name}", instruction["name"]))
}

/// The classic Token program, the Associated Token program and mpl-core:
/// what a prize's claim and reclaim call.
const TOKEN_PROGRAM: Pubkey = Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const ASSOCIATED_TOKEN_PROGRAM: Pubkey =
    Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
const MPL_CORE: Pubkey = Pubkey::from_str_const("CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d");

/// `claim_prize` takes the winner, which signs, the raffle where the IDL
/// derives it from its own creator and nonce, and the raffle's `prize_mint`,
/// which the caller reads off the raffle. The IDL derives the escrow and the
/// winner's token account from them, each the associated token account of
/// its owner for the mint: `pda` has both. The winner, the raffle and the
/// two token accounts are written.
#[test]
fn the_accounts_of_claim_prize_are_where_the_idl_derives_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (winner, creator, nonce, mint) = (key(1), key(7), 0x0807_0605_0403_0201_u64, key(8));
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        "raffle" => raffle.to_bytes().to_vec(),
        "winner" => winner.to_bytes().to_vec(),
        "prize_mint" => mint.to_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    let at = |account: &str| derived(&idl, "claim_prize", account, &value);

    assert_eq!(at("raffle"), pda::raffle(&creator, nonce));
    assert_eq!(at("escrow"), pda::token_escrow(&raffle, &mint));
    assert_eq!(at("winner_token"), pda::token_account(&winner, &mint));
    let instruction = instruction_of(&idl, "claim_prize");
    let prize_mint = account_of(instruction, "prize_mint");
    assert!(prize_mint["address"].is_null() && prize_mint["pda"].is_null());
    assert!(instruction["args"].as_array().unwrap().is_empty());

    let metas = client::accounts::ClaimPrize {
        winner,
        raffle,
        prize_mint: mint,
        escrow: pda::token_escrow(&raffle, &mint).0,
        winner_token: pda::token_account(&winner, &mint).0,
        token_program: TOKEN_PROGRAM,
        associated_token_program: ASSOCIATED_TOKEN_PROGRAM,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: ID,
    }
    .to_account_metas(None);
    let signed: Vec<bool> = metas.iter().map(|meta| meta.is_signer).collect();
    assert_eq!(
        signed,
        [true, false, false, false, false, false, false, false, false, false]
    );
    let written: Vec<bool> = metas.iter().map(|meta| meta.is_writable).collect();
    assert_eq!(
        written,
        [true, true, false, true, true, false, false, false, false, false]
    );
    let instruction = Instruction::new_with_bytes(ID, &client::args::ClaimPrize {}.data(), metas);

    // The discriminator, and no argument.
    assert_eq!(instruction.data.len(), 8);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::ClaimPrize { accounts, .. }) => {
            assert_eq!((accounts.winner, accounts.raffle), (winner, raffle));
            assert_eq!(accounts.winner_token, pda::token_account(&winner, &mint).0);
        }
        _ => panic!("not read as a ClaimPrize"),
    }
}

/// `reclaim_prize` takes the caller, which signs, the raffle, its `creator`
/// and its `prize_mint`, which the caller reads off the raffle. The IDL
/// derives the escrow and the creator's token account, as for a claim. The
/// caller, the raffle and the two token accounts are written.
#[test]
fn the_accounts_of_reclaim_prize_are_where_the_idl_derives_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (caller, creator, nonce, mint) = (key(1), key(7), 0x0807_0605_0403_0201_u64, key(8));
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        "raffle" => raffle.to_bytes().to_vec(),
        "creator" => creator.to_bytes().to_vec(),
        "prize_mint" => mint.to_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    let at = |account: &str| derived(&idl, "reclaim_prize", account, &value);

    assert_eq!(at("raffle"), pda::raffle(&creator, nonce));
    assert_eq!(at("escrow"), pda::token_escrow(&raffle, &mint));
    assert_eq!(at("creator_token"), pda::token_account(&creator, &mint));
    let instruction = instruction_of(&idl, "reclaim_prize");
    for name in ["creator", "prize_mint"] {
        let account = account_of(instruction, name);
        assert!(
            account["address"].is_null() && account["pda"].is_null(),
            "{name}"
        );
    }

    let metas = client::accounts::ReclaimPrize {
        caller,
        raffle,
        creator,
        prize_mint: mint,
        escrow: pda::token_escrow(&raffle, &mint).0,
        creator_token: pda::token_account(&creator, &mint).0,
        token_program: TOKEN_PROGRAM,
        associated_token_program: ASSOCIATED_TOKEN_PROGRAM,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: ID,
    }
    .to_account_metas(None);
    let signed: Vec<bool> = metas.iter().map(|meta| meta.is_signer).collect();
    assert_eq!(
        signed,
        [true, false, false, false, false, false, false, false, false, false, false]
    );
    let written: Vec<bool> = metas.iter().map(|meta| meta.is_writable).collect();
    assert_eq!(
        written,
        [true, true, false, false, true, true, false, false, false, false, false]
    );
    let instruction = Instruction::new_with_bytes(ID, &client::args::ReclaimPrize {}.data(), metas);

    assert_eq!(instruction.data.len(), 8);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::ReclaimPrize { accounts, .. }) => {
            assert_eq!(
                (accounts.caller, accounts.raffle, accounts.creator),
                (caller, raffle, creator)
            );
            assert_eq!(
                accounts.creator_token,
                pda::token_account(&creator, &mint).0
            );
        }
        _ => panic!("not read as a ReclaimPrize"),
    }
}

/// The two Core instructions take the raffle where the IDL derives it, and
/// the asset, which is the raffle's `prize_mint`, and the collection that the
/// asset names, which the IDL can't derive: the caller passes both, and the
/// program's address for no collection. A reclaim takes the raffle's
/// `creator` too. mpl-core is at the address the IDL gives. The signer, the
/// raffle and the asset are written, and the accounts after the
/// instruction's own, an oracle's, are the caller's to append.
#[test]
fn the_accounts_of_the_core_claim_and_reclaim_are_the_idls_and_a_callers_oracle() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (signer, creator, nonce, asset, collection, oracle) = (
        key(1),
        key(7),
        0x0807_0605_0403_0201_u64,
        key(8),
        key(9),
        key(10),
    );
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };

    for name in ["claim_core_prize", "reclaim_core_prize"] {
        assert_eq!(
            derived(&idl, name, "raffle", &value),
            pda::raffle(&creator, nonce),
            "{name}"
        );
        let instruction = instruction_of(&idl, name);
        for account in ["prize_asset", "prize_collection"] {
            let account = account_of(instruction, account);
            assert!(account["address"].is_null() && account["pda"].is_null());
        }
        assert_eq!(
            account_of(instruction, "prize_collection")["optional"],
            true
        );
        assert_eq!(
            account_of(instruction, "mpl_core_program")["address"],
            MPL_CORE.to_string()
        );
    }

    let claim = |prize_collection| {
        client::accounts::ClaimCorePrize {
            winner: signer,
            raffle,
            prize_asset: asset,
            prize_collection,
            mpl_core_program: MPL_CORE,
            system_program: system_program::ID,
            event_authority: pda::event_authority().0,
            program: ID,
        }
        .to_account_metas(None)
    };
    let reclaim = |prize_collection| {
        client::accounts::ReclaimCorePrize {
            caller: signer,
            raffle,
            creator,
            prize_asset: asset,
            prize_collection,
            mpl_core_program: MPL_CORE,
            system_program: system_program::ID,
            event_authority: pda::event_authority().0,
            program: ID,
        }
        .to_account_metas(None)
    };
    // Where the collection is, and where the program's address stands for
    // none.
    for (metas, place, written) in [
        (
            claim(Some(collection)),
            3,
            vec![true, true, true, false, false, false, false, false],
        ),
        (
            reclaim(Some(collection)),
            4,
            vec![true, true, false, true, false, false, false, false, false],
        ),
    ] {
        assert_eq!(metas[place].pubkey, collection);
        assert!(metas[0].is_signer && metas.iter().skip(1).all(|meta| !meta.is_signer));
        let flags: Vec<bool> = metas.iter().map(|meta| meta.is_writable).collect();
        assert_eq!(flags, written);
    }
    assert_eq!(claim(None)[3].pubkey, ID);
    assert_eq!(reclaim(None)[4].pubkey, ID);

    // An oracle's account after the claim's own: the parser reads the
    // instruction's accounts, and passes over it.
    let mut metas = claim(Some(collection));
    metas.push(AccountMeta::new_readonly(oracle, false));
    let instruction =
        Instruction::new_with_bytes(ID, &client::args::ClaimCorePrize {}.data(), metas);
    assert_eq!(instruction.data.len(), 8);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::ClaimCorePrize { accounts, .. }) => {
            assert_eq!(
                (accounts.winner, accounts.raffle, accounts.prize_asset),
                (signer, raffle, asset)
            );
            assert_eq!(accounts.prize_collection, Some(collection));
        }
        _ => panic!("not read as a ClaimCorePrize"),
    }
    let instruction =
        Instruction::new_with_bytes(ID, &client::args::ReclaimCorePrize {}.data(), reclaim(None));
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::ReclaimCorePrize { accounts, .. }) => {
            assert_eq!((accounts.caller, accounts.creator), (signer, creator));
            assert_eq!(accounts.prize_collection, None);
        }
        _ => panic!("not read as a ReclaimCorePrize"),
    }
}

/// `close_entry_accounts` takes the raffle where the IDL derives it from its
/// own creator and nonce, and nothing else of its own but the event
/// authority and the program. No account signs, and only the raffle is
/// written. The entry accounts are the caller's to append, each writable
/// with the wallet that it names right after it, writable too: the parser
/// reads the instruction's own accounts, and passes over them.
#[test]
fn the_accounts_of_close_entry_accounts_are_the_raffle_and_a_callers_entry_accounts() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (creator, nonce, wallet, nft) = (key(7), 0x0807_0605_0403_0201_u64, key(1), key(3));
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };
    assert_eq!(
        derived(&idl, "close_entry_accounts", "raffle", &value),
        pda::raffle(&creator, nonce)
    );
    let instruction = instruction_of(&idl, "close_entry_accounts");
    let listed: Vec<&str> = instruction["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|account| account["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["raffle", "event_authority", "program"]);
    assert!(instruction["args"].as_array().unwrap().is_empty());

    let mut accounts = client::accounts::CloseEntryAccounts {
        raffle,
        event_authority: pda::event_authority().0,
        program: ID,
    }
    .to_account_metas(None);
    assert!(accounts.iter().all(|meta| !meta.is_signer));
    let written: Vec<bool> = accounts.iter().map(|meta| meta.is_writable).collect();
    assert_eq!(written, [true, false, false]);
    // The wallet's position, and the receipt of its NFT.
    for entry in [
        pda::entry_position(&raffle, &wallet).0,
        pda::entry_receipt(&raffle, &nft).0,
    ] {
        accounts.push(AccountMeta::new(entry, false));
        accounts.push(AccountMeta::new(wallet, false));
    }
    let instruction =
        Instruction::new_with_bytes(ID, &client::args::CloseEntryAccounts {}.data(), accounts);

    // The discriminator, and no argument.
    assert_eq!(instruction.data.len(), 8);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::CloseEntryAccounts { accounts, .. }) => {
            assert_eq!(accounts.raffle, raffle);
        }
        _ => panic!("not read as a CloseEntryAccounts"),
    }
}

/// `close_raffle` takes the raffle where the IDL derives it from its own
/// creator and nonce, and the raffle's `creator` and `prize_mint`, which the
/// caller reads off the raffle. The IDL derives the vault from the raffle,
/// and the escrow, the Raffle's associated token account for the mint:
/// `pda` has both. `close_core_raffle` takes the raffle and its creator, and
/// the vault the same way. No account signs, and every account of the
/// raffle's is written, the creator's too.
#[test]
fn the_accounts_of_the_closes_of_a_raffle_are_where_the_idl_derives_them() {
    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let key = |byte: u8| Pubkey::new_from_array([byte; 32]);
    let (creator, nonce, mint) = (key(7), 0x0807_0605_0403_0201_u64, key(8));
    let (raffle, _) = pda::raffle(&creator, nonce);
    let value = |path: &str| match path {
        "raffle.creator" => creator.to_bytes().to_vec(),
        "raffle.nonce" => nonce.to_le_bytes().to_vec(),
        "raffle" => raffle.to_bytes().to_vec(),
        "prize_mint" => mint.to_bytes().to_vec(),
        other => panic!("no value for {other}"),
    };

    for name in ["close_raffle", "close_core_raffle"] {
        assert_eq!(
            derived(&idl, name, "raffle", &value),
            pda::raffle(&creator, nonce),
            "{name}"
        );
        assert_eq!(
            derived(&idl, name, "vault", &value),
            pda::vault(&raffle),
            "{name}"
        );
        let instruction = instruction_of(&idl, name);
        let account = account_of(instruction, "creator");
        assert!(
            account["address"].is_null() && account["pda"].is_null(),
            "{name}"
        );
        assert!(instruction["args"].as_array().unwrap().is_empty(), "{name}");
    }
    assert_eq!(
        derived(&idl, "close_raffle", "escrow", &value),
        pda::token_escrow(&raffle, &mint)
    );
    let prize_mint = account_of(instruction_of(&idl, "close_raffle"), "prize_mint");
    assert!(prize_mint["address"].is_null() && prize_mint["pda"].is_null());

    let metas = client::accounts::CloseRaffle {
        raffle,
        creator,
        vault: pda::vault(&raffle).0,
        prize_mint: mint,
        escrow: pda::token_escrow(&raffle, &mint).0,
        token_program: TOKEN_PROGRAM,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: ID,
    }
    .to_account_metas(None);
    assert!(metas.iter().all(|meta| !meta.is_signer));
    let written: Vec<bool> = metas.iter().map(|meta| meta.is_writable).collect();
    assert_eq!(
        written,
        [true, true, true, true, true, false, false, false, false]
    );
    let instruction = Instruction::new_with_bytes(ID, &client::args::CloseRaffle {}.data(), metas);

    // The discriminator, and no argument.
    assert_eq!(instruction.data.len(), 8);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::CloseRaffle { accounts, .. }) => {
            assert_eq!(
                (accounts.raffle, accounts.creator, accounts.escrow),
                (raffle, creator, pda::token_escrow(&raffle, &mint).0)
            );
        }
        _ => panic!("not read as a CloseRaffle"),
    }

    let metas = client::accounts::CloseCoreRaffle {
        raffle,
        creator,
        vault: pda::vault(&raffle).0,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: ID,
    }
    .to_account_metas(None);
    assert!(metas.iter().all(|meta| !meta.is_signer));
    let written: Vec<bool> = metas.iter().map(|meta| meta.is_writable).collect();
    assert_eq!(written, [true, true, true, false, false, false]);
    let instruction =
        Instruction::new_with_bytes(ID, &client::args::CloseCoreRaffle {}.data(), metas);
    assert_eq!(instruction.data.len(), 8);
    match parsers::Instruction::parse(&instruction) {
        Ok(parsers::Instruction::CloseCoreRaffle { accounts, .. }) => {
            assert_eq!((accounts.raffle, accounts.creator), (raffle, creator));
        }
        _ => panic!("not read as a CloseCoreRaffle"),
    }
}

/// The winning entry is the first 8 bytes of the randomness as a
/// little-endian `u64`, modulo the raffle's entries. The values are the ones
/// that the program's own test holds `Raffle::winner_index` to: the bytes 1
/// to 64, whose first 8 are 0x0807060504030201.
#[test]
fn a_draws_winning_entry_is_the_programs() {
    let sample: [u8; 64] = core::array::from_fn(|place| u8::try_from(place + 1).unwrap());

    for (total_entries, index) in [(1, 0), (2, 1), (3, 0), (13, 5), (25_000, 7_201)] {
        assert_eq!(
            raffles_client::winner_index(&sample, total_entries),
            Some(index),
            "{total_entries}"
        );
    }
    // The other 56 bytes don't count.
    let mut other = [0xff; 64];
    other[..8].copy_from_slice(&sample[..8]);
    assert_eq!(raffles_client::winner_index(&other, 25_000), Some(7_201));
    // The largest raffle there can be, and one without an entry.
    let mut highest = [0; 64];
    highest[..8].copy_from_slice(&(u64::MAX - 1).to_le_bytes());
    assert_eq!(
        raffles_client::winner_index(&highest, u32::MAX),
        Some(u32::MAX - 1)
    );
    assert_eq!(raffles_client::winner_index(&sample, 0), None);
}

/// A draw's seed is the sha256 of the IDL's prefix, the raffle, the
/// request's number as a little-endian `u32`, and the hash of the slot that
/// the request names. The values are the ones that the program's own test
/// holds its derivation to, and the request account is at ORAO's address for
/// the seed.
#[test]
fn a_draws_seed_and_its_request_account_are_the_programs() {
    let raffle = Pubkey::new_from_array([1; 32]);
    let seed = raffles_client::draw_seed(&raffle, 1, &[2; 32]);

    let hex: String = seed.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        hex,
        "a4b005b44c38d3bf9ccae9cb234a7e45cf05c6535c5467e349c4a0095ac0dc33"
    );
    assert_eq!(raffles_client::constants::VRF_SEED_PREFIX, b"raffle-draw");
    // The raffle's next request, and a request that names another slot,
    // have other seeds.
    assert_ne!(raffles_client::draw_seed(&raffle, 2, &[2; 32]), seed);
    assert_ne!(raffles_client::draw_seed(&raffle, 1, &[3; 32]), seed);

    let vrf_program = Pubkey::from_str_const("VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y");
    assert_eq!(
        pda::vrf_request(&seed),
        Pubkey::find_program_address(&[b"orao-vrf-randomness-request", &seed], &vrf_program)
    );
    assert_eq!(
        pda::vrf_network_state(),
        Pubkey::find_program_address(&[b"orao-vrf-network-configuration"], &vrf_program)
    );
    assert_eq!(
        pda::vrf_network_state().0.to_string(),
        "5ER1oENnV4srxYdAynUfRzWeQCPQaqMiAp4VqyMbSqnK"
    );
}
