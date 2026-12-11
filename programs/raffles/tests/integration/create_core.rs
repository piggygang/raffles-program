//! `create_core_raffle` (docs/instructions.md): `create_raffle` for a prize
//! that is a Metaplex Core asset. What admits the asset, what mpl-core and
//! the program each refuse, what the Raffle and the asset hold afterwards,
//! and who can still reach an asset that a Raffle owns (prize escrow §4, §5).
//!
//! The two creates share the creator's check, the terms, the copy of
//! `Config`, the draw fee and the event. `create` has those in depth, and
//! here each is shown to hold for a Core prize too. The accounts are this
//! instruction's own, so every one of them is checked here.
//!
//! mpl-core is the mainnet program among the fixtures. Where a test says
//! what mpl-core does, it holds for that deploy, and a refreshed fixture
//! runs it again.

use {
    crate::{
        create::{
            allowlist, initialized, no_terms, partner, priority_fee, rent, stored, DAY, NONCE, NOW,
        },
        harness::{
            allowlist_add, allowlist_remove, create_core_raffle, create_core_raffle_accounts,
            create_raffle, create_raffle_accounts, creator_add, custom_error, decode_event,
            failed_account, failed_program, grouped, label, longest_terms, settings, terms,
            update_config, wire_size, Sent, Test, MAX_TRANSACTION_BYTES,
        },
        metaplex::{
            core_add_collection_external_plugin, core_add_collection_plugin,
            core_add_external_plugin, core_add_plugin, core_asset, core_asset_at, core_burn,
            core_collection, core_collection_asset, core_collection_asset_with,
            core_collection_with, core_owner, core_transfer, core_update_collection_plugin,
            core_update_plugin, delegated, give, mainnet_pig, nft, plugin, royalties, token,
        },
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::{
            instruction::{error::InstructionError, AccountMeta, Instruction},
            system_program,
        },
        AnchorSerialize,
    },
    anchor_spl::token::spl_token,
    litesvm::types::FailedTransactionMetadata,
    mpl_core::{
        accounts::{BaseAssetV1, BaseCollectionV1, PluginHeaderV1, PluginRegistryV1},
        errors::MplCoreError,
        instructions::{
            BurnV1Builder, CreateV2Builder, RemovePluginV1Builder, TransferV1Builder,
            UpdateV2Builder,
        },
        types::{
            AppDataInitInfo, Attribute, Attributes, BurnDelegate, ExternalCheckResult,
            ExternalPluginAdapterInitInfo, ExternalValidationResult, FreezeDelegate,
            HookableLifecycleEvent, Key, LifecycleHookInitInfo, LinkedAppDataInitInfo,
            OracleInitInfo, OracleValidation, PermanentBurnDelegate, PermanentFreezeDelegate,
            PermanentFreezeExecute, PermanentTransferDelegate, Plugin, PluginAuthority, PluginType,
            RuleSet, TransferDelegate, UpdateAuthority,
        },
        AuthorityType, DataBlob,
    },
    raffles::{
        error::RaffleError,
        events::RaffleCreated,
        state::{
            CancelReason, ConfigUpdate, Creation, EscrowKind, PrizeKind, Raffle, RaffleState,
            RaffleTerms,
        },
    },
    raffles_client::pda,
    solana_account::Account,
    solana_keypair::Keypair,
    solana_message::Message,
    solana_signer::Signer,
    solana_transaction::TransactionError,
};

const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");

/// mpl-core's errors that the tests meet, by the number a transaction fails
/// with: mpl-core numbers them from zero.
pub const INVALID_AUTHORITY: u32 = MplCoreError::InvalidAuthority as u32;
const NOT_AVAILABLE: u32 = MplCoreError::NotAvailable as u32;
pub const NO_APPROVALS: u32 = MplCoreError::NoApprovals as u32;
const ORACLE_CAN_REJECT_ONLY: u32 = MplCoreError::OracleCanRejectOnly as u32;
const PERMANENT_DELEGATES_PREVENT_MOVE: u32 = MplCoreError::PermanentDelegatesPreventMove as u32;

/// A Core collection like Piggy Gang's, which the allowlist lists, and one
/// asset of it in `owner`'s hands, without a plugin of its own.
fn listed_pig(test: &mut Test, authority: &Keypair, owner: Pubkey) -> (Pubkey, Pubkey) {
    let collection = core_collection(test);
    allowlist(test, authority, PrizeKind::CoreCollection, collection);
    let asset = core_collection_asset(test, collection, owner);
    (collection, asset)
}

/// What an external plugin may do at a transfer or a burn: mpl-core's flags.
const LISTENS: u32 = 1;
const APPROVES: u32 = 2;
pub(crate) const REFUSES: u32 = 4;

/// An oracle with a say in a transfer and in a burn: `flags` is that say.
/// Nothing is at its address.
fn oracle_that(flags: u32) -> ExternalPluginAdapterInitInfo {
    oracle_at(Keypair::new().pubkey(), flags)
}

/// The same, for the oracle whose account is at `base_address`.
pub(crate) fn oracle_at(base_address: Pubkey, flags: u32) -> ExternalPluginAdapterInitInfo {
    ExternalPluginAdapterInitInfo::Oracle(OracleInitInfo {
        base_address,
        init_plugin_authority: None,
        lifecycle_checks: vec![
            (
                HookableLifecycleEvent::Transfer,
                ExternalCheckResult { flags },
            ),
            (HookableLifecycleEvent::Burn, ExternalCheckResult { flags }),
        ],
        base_address_config: None,
        results_offset: None,
    })
}

/// Puts an oracle's account at `oracle`, as mpl-core reads one: what the
/// oracle says of each thing that can happen to an asset. It says `verdict`
/// of a transfer and of a burn, and passes the rest. The account is its own
/// program's, which here is nobody's.
pub(crate) fn set_oracle(test: &mut Test, oracle: Pubkey, verdict: ExternalValidationResult) {
    let mut data = Vec::new();
    OracleValidation::V1 {
        create: ExternalValidationResult::Pass,
        transfer: verdict.clone(),
        burn: verdict,
        update: ExternalValidationResult::Pass,
    }
    .serialize(&mut data)
    .unwrap();
    let account = Account {
        lamports: rent(test, data.len()),
        data,
        owner: Keypair::new().pubkey(),
        executable: false,
        rent_epoch: 0,
    };
    test.svm.set_account(oracle, account).unwrap();
}

/// An external plugin that can refuse a transfer: an oracle (prize escrow
/// §5).
pub fn oracle() -> ExternalPluginAdapterInitInfo {
    oracle_that(REFUSES)
}

/// An external plugin that only holds data, and has no say in a transfer.
fn app_data() -> ExternalPluginAdapterInitInfo {
    ExternalPluginAdapterInitInfo::AppData(AppDataInitInfo {
        data_authority: PluginAuthority::UpdateAuthority,
        init_plugin_authority: None,
        schema: None,
    })
}

/// The three plugins that reach an asset whoever owns it (spec E-C10), the
/// freeze delegate in both of its states.
fn permanent_delegates() -> [Plugin; 4] {
    [
        Plugin::PermanentTransferDelegate(PermanentTransferDelegate {}),
        Plugin::PermanentBurnDelegate(PermanentBurnDelegate {}),
        Plugin::PermanentFreezeDelegate(PermanentFreezeDelegate { frozen: false }),
        Plugin::PermanentFreezeDelegate(PermanentFreezeDelegate { frozen: true }),
    ]
}

/// The failure of `instruction`, which has to be mpl-core's own: the number
/// of its error.
pub fn refused_by_mpl_core(test: &mut Test, instruction: Instruction, signers: &[&Keypair]) -> u32 {
    let failed = match test.try_send(&[instruction], signers) {
        Ok(sent) => panic!("mpl-core let it through:\n{}", sent.meta.pretty_logs()),
        Err(failed) => failed,
    };
    assert_eq!(
        failed_program(&failed),
        mpl_core::ID,
        "{}",
        failed.meta.pretty_logs()
    );
    custom_error(&failed)
}

/// Where the account at `address` has the type of the first plugin its
/// registry lists. mpl-core puts a header after the base record, which is
/// `base_len` bytes, and the header gives the registry's offset. The registry
/// is its key and a count, then the records, each starting with its type.
fn first_plugin_type_at(test: &Test, address: &Pubkey, base_len: usize) -> usize {
    let data = test.svm.get_account(address).unwrap().data;
    let header = PluginHeaderV1::from_bytes(&data[base_len..]).unwrap();
    let registry = usize::try_from(header.plugin_registry_offset).unwrap();
    assert_eq!(data[registry], Key::PluginRegistryV1 as u8);
    registry + 5
}

/// The same for an asset and for a collection, whose base records differ.
pub fn first_plugin_type_of_asset(test: &Test, asset: &Pubkey) -> usize {
    let data = test.svm.get_account(asset).unwrap().data;
    first_plugin_type_at(test, asset, BaseAssetV1::from_bytes(&data).unwrap().len())
}

fn first_plugin_type_of_collection(test: &Test, collection: &Pubkey) -> usize {
    let data = test.svm.get_account(collection).unwrap().data;
    let base = BaseCollectionV1::from_bytes(&data).unwrap();
    first_plugin_type_at(test, collection, base.len())
}

/// Writes `plugin_type` over the byte at `at` of the account at `address`,
/// which has to hold `expected`: a plugin's type in the registry. Returns
/// the account as it was. mpl-core alone writes its accounts, so this is
/// what a later mpl-core could have written there.
pub fn retype_plugin(
    test: &mut Test,
    address: Pubkey,
    at: usize,
    expected: PluginType,
    plugin_type: u8,
) -> Account {
    let genuine = test.svm.get_account(&address).unwrap();
    assert_eq!(genuine.data[at], expected as u8);
    let mut retyped = genuine.clone();
    retyped.data[at] = plugin_type;
    test.svm.set_account(address, retyped).unwrap();
    genuine
}

/// One `create_core_raffle`: its accounts and its arguments. A test changes
/// what it is about.
struct Create {
    accounts: raffles::accounts::CreateCoreRaffle,
    nonce: u64,
    terms: RaffleTerms,
}

impl Create {
    /// By `creator`, with `NONCE`: the asset `prize_asset`, admitted by the
    /// `CoreCollection` entry for `collection`, on terms that the settings
    /// admit at `NOW`. The creator's entry is passed.
    fn new(creator: Pubkey, prize_asset: Pubkey, collection: Pubkey) -> Self {
        Self::with_nonce(creator, NONCE, prize_asset, collection)
    }

    fn with_nonce(creator: Pubkey, nonce: u64, prize_asset: Pubkey, collection: Pubkey) -> Self {
        Self {
            accounts: create_core_raffle_accounts(creator, nonce, prize_asset, collection),
            nonce,
            terms: terms(NOW),
        }
    }

    /// On `terms` instead.
    fn on(mut self, terms: RaffleTerms) -> Self {
        self.terms = terms;
        self
    }

    /// Without the creator's entry: what the authority passes.
    fn without_entry(mut self) -> Self {
        self.accounts.creator_entry = None;
        self
    }

    fn instruction(&self) -> Instruction {
        create_core_raffle(&self.accounts, self.nonce, &self.terms)
    }

    fn send(&self, test: &mut Test, creator: &Keypair) -> Sent {
        test.send(&[self.instruction()], &[creator])
    }

    /// The failure of a create that mustn't go through. The create is one
    /// instruction, so the runtime leaves nothing of one that fails: no
    /// raffle, no fee in the vault, and the asset as it was, with whoever
    /// owned it (spec E-C4, E-C9).
    fn fail(&self, test: &mut Test, creator: &Keypair) -> Box<FailedTransactionMetadata> {
        let asset = test.svm.get_account(&self.accounts.prize_asset);
        let failed = match test.try_send(&[self.instruction()], &[creator]) {
            Ok(sent) => panic!("the create went through:\n{}", sent.meta.pretty_logs()),
            Err(failed) => failed,
        };
        assert_eq!(test.svm.get_account(&self.accounts.prize_asset), asset);
        failed
    }

    /// `fail` for a create that the program refuses with an error of its
    /// own, which names no account: the number of that error.
    fn refused(&self, test: &mut Test, creator: &Keypair) -> u32 {
        let failed = self.fail(test, creator);
        let logs = failed.meta.pretty_logs();
        assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
        assert_eq!(failed_account(&failed), None, "{logs}");
        custom_error(&failed)
    }

    /// `fail` for a create that Anchor refuses for one of its accounts,
    /// which has to be `account`: the number alone could be about another.
    fn refused_at(&self, test: &mut Test, creator: &Keypair, account: &str) -> u32 {
        let failed = self.fail(test, creator);
        let logs = failed.meta.pretty_logs();
        assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
        assert_eq!(failed_account(&failed).as_deref(), Some(account), "{logs}");
        custom_error(&failed)
    }

    /// `fail` for a create that fails in mpl-core, where the asset doesn't
    /// move: the number of mpl-core's error.
    fn refused_by_mpl_core(&self, test: &mut Test, creator: &Keypair) -> u32 {
        let failed = self.fail(test, creator);
        let logs = failed.meta.pretty_logs();
        assert_eq!(failed_program(&failed), mpl_core::ID, "{logs}");
        custom_error(&failed)
    }

    /// The raffle this create makes, as the chain has it.
    fn raffle(&self, test: &Test) -> Option<Raffle> {
        test.raffle(&self.accounts.raffle)
    }

    /// What the create has to leave at the raffle's address, when it runs
    /// at `NOW` under the config as `test` has it: the raffle `create_raffle`
    /// writes, around an asset.
    fn expected(&self, test: &Test) -> Raffle {
        let (address, bump) = pda::raffle(&self.accounts.creator, self.nonce);
        assert_eq!(address, self.accounts.raffle);
        Raffle::new(
            Creation {
                bump,
                vault_bump: pda::vault(&address).1,
                creator: self.accounts.creator,
                nonce: self.nonce,
                escrow_kind: EscrowKind::Core,
                prize_mint: self.accounts.prize_asset,
                prize_amount: 1,
                start_ts: NOW,
                draw_fee_lamports: test.draw_fee(),
            },
            &test.config().settings(),
            &self.terms,
        )
    }

    /// The event the create has to emit for the `raffle` it left: the one
    /// `create_raffle` emits, with the collection's entry as what admitted
    /// the prize.
    fn event(&self, raffle: &Raffle, created_by_authority: bool) -> RaffleCreated {
        RaffleCreated {
            raffle: self.accounts.raffle,
            creator: raffle.creator,
            nonce: raffle.nonce,
            created_by_authority,
            escrow_kind: raffle.escrow_kind,
            prize_mint: raffle.prize_mint,
            prize_amount: raffle.prize_amount,
            allowlist_kind: PrizeKind::CoreCollection.into(),
            allowlist_address: self.accounts.prize_collection,
            start_ts: raffle.start_ts,
            end_ts: raffle.end_ts,
            draw_fee_lamports: raffle.draw_fee_lamports,
            membership_rules: raffle.membership_rules,
            entry_cap: raffle.entry_cap,
            full_gang_bonus: raffle.full_gang_bonus,
            min_duration: raffle.min_duration,
            max_duration: raffle.max_duration,
            rules_hash: raffle.rules_hash,
            rules_uri: raffle.rules_uri.clone(),
            title: raffle.title.clone(),
            description: self.terms.description.clone(),
        }
    }
}

// A raffle and its prize.

#[test]
fn create_core_raffle_creates_the_raffle_and_makes_it_the_assets_owner() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection);
    let (address, bump) = pda::raffle(&creator.pubkey(), NONCE);
    let (vault, vault_bump) = pda::vault(&address);
    let before = test.lamports(&creator.pubkey());
    let asset_before = test.svm.get_account(&asset).unwrap();
    let collection_before = test.svm.get_account(&collection).unwrap();
    assert_eq!(core_owner(&test, &asset), creator.pubkey());
    assert!(test.raffle(&address).is_none());
    assert!(test.svm.get_account(&vault).is_none());
    let draw_fee = test.draw_fee();

    let sent = create.send(&mut test, &creator);

    // Every field: the raffle `create_raffle` writes, with the asset where a
    // token prize has its mint, one of it, and the Raffle itself as the
    // escrow.
    let raffle = Raffle {
        bump,
        vault_bump,
        creator: creator.pubkey(),
        nonce: NONCE,
        state: RaffleState::Active.into(),
        cancel_reason: CancelReason::NotCancelled.into(),
        escrow_kind: EscrowKind::Core.into(),
        prize_out: false,
        prize_mint: asset,
        prize_amount: 1,
        start_ts: NOW,
        end_ts: NOW + 7 * DAY,
        total_entries: 0,
        open_entry_accounts: 0,
        draw_fee_lamports: draw_fee,
        draw_requested_at: 0,
        vrf_requests: 0,
        vrf_requested_slot: 0,
        vrf_seed: [0; 32],
        vrf_randomness: [0; 64],
        winner_index: 0,
        winner: Pubkey::default(),
        drawn_at: 0,
        membership_rules: settings(0).membership_rules,
        entry_cap: 10,
        full_gang_bonus: 3,
        min_duration: 3_600,
        max_duration: 2_592_000,
        _reserved: [0; 32],
        rules_hash: [9; 32],
        rules_uri: "ar://bNbA3TEQVL60xlgCcqdz4ZPHFZ711cZ3hmkpGttDt_U".into(),
        title: "Piggy Gang #4521".into(),
    };
    assert_eq!(test.raffle(&address), Some(raffle.clone()));
    assert_eq!(raffle, create.expected(&test));
    assert!(raffle.is_live(NOW) && !raffle.has_ended(NOW));
    let account = test.svm.get_account(&address).unwrap();
    assert_eq!(account.owner, raffles::ID);
    assert_eq!(account.data, stored(&raffle));
    assert_eq!(account.lamports, rent(&test, Raffle::SPACE));

    // The Raffle owns the asset. Nothing else about the asset changed: it is
    // the same account of mpl-core's, of the same collection, with the same
    // lamports. The owner is the 32 bytes after its key.
    let escrowed = test.svm.get_account(&asset).unwrap();
    let mut moved = asset_before;
    moved.data[1..33].copy_from_slice(address.as_ref());
    assert_eq!(escrowed, moved);
    let base = core_asset_at(&test, &asset).base;
    assert_eq!(base.owner, address);
    assert_eq!(
        base.update_authority,
        UpdateAuthority::Collection(collection)
    );
    // The collection is as it was: a transfer writes nothing to it.
    assert_eq!(test.svm.get_account(&collection), Some(collection_before));
    // A Core prize has no token account: nothing is at the address where a
    // token prize's escrow would be.
    let token_escrow = pda::token_escrow(&address, &asset).0;
    assert!(test.svm.get_account(&token_escrow).is_none());

    // The draw fee is in the raffle's vault, as for a token prize.
    assert_eq!((vault, vault_bump), Raffle::find_vault_address(&address));
    let vault_account = test.svm.get_account(&vault).unwrap();
    assert_eq!(vault_account.owner, system_program::ID);
    assert!(vault_account.data.is_empty());
    assert_eq!(vault_account.lamports, draw_fee);

    // The creator paid the Raffle's rent and the draw fee, and nothing else:
    // there is no escrow to pay for, and mpl-core takes no fee for a
    // transfer.
    assert_eq!(
        test.lamports(&creator.pubkey()),
        before - account.lamports - draw_fee
    );

    let event = sent.event::<RaffleCreated>();
    assert_eq!(event, create.event(&raffle, false));
    assert_eq!(
        (
            event.escrow_kind,
            event.prize_mint,
            event.prize_amount,
            event.allowlist_kind,
            event.allowlist_address
        ),
        (1, asset, 1, 2, collection)
    );
    // Right under the instruction a wallet sent.
    assert_eq!(sent.events()[0].stack_height, 2);
}

/// Piggy Gang's own (prize escrow §3, §7): a pig and its collection as
/// mainnet has them, among the fixtures. The collection has its royalties
/// and nothing else, without a rule set, and the pig has no plugin of its
/// own. So a pig is a prize: at mainnet's rent the create goes through, and
/// the Raffle owns the pig.
///
/// `scripts/dump-fixtures.sh` reads both again. A collection that has gained
/// a plugin by then shows here, before a pig is put up for a raffle.
#[test]
fn a_mainnet_pig_is_escrowed() {
    let (mut test, deployer) = initialized();
    // The pig holds the rent that mainnet asks of it, and not LiteSVM's.
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let creator = partner(&mut test, &deployer);
    let (collection, pig) = mainnet_pig(&mut test, creator.pubkey());
    allowlist(&mut test, &deployer, PrizeKind::CoreCollection, collection);

    // What mainnet has. The collection's one plugin is its royalties, 5% and
    // no rule set, and it has no external one.
    let data = test.svm.get_account(&collection).unwrap().data;
    let registry = first_plugin_type_of_collection(&test, &collection) - 5;
    let registry = PluginRegistryV1::from_bytes(&data[registry..]).unwrap();
    let plugins: Vec<PluginType> = registry
        .registry
        .iter()
        .map(|record| record.plugin_type.clone())
        .collect();
    assert_eq!(plugins, [PluginType::Royalties]);
    assert!(registry.external_registry.is_empty());
    let listed = mpl_core::Collection::deserialize(&data).unwrap();
    assert_eq!(listed.base.name, "Piggy Gang");
    let royalties = listed.plugin_list.royalties.unwrap().royalties;
    assert_eq!(
        (royalties.basis_points, royalties.rule_set),
        (500, RuleSet::None)
    );
    // The pig is of that collection, and its account ends with its record.
    let before = core_asset_at(&test, &pig);
    assert_eq!(
        before.base.update_authority,
        UpdateAuthority::Collection(collection)
    );
    assert!(before.plugin_header.is_none());
    assert_eq!(test.lamports(&pig), rent(&test, 166));

    let create = Create::new(creator.pubkey(), pig, collection);
    let balance = test.lamports(&creator.pubkey());
    let sent = create.send(&mut test, &creator);

    let raffle = create.raffle(&test).unwrap();
    assert_eq!(raffle, create.expected(&test));
    assert_eq!(sent.event::<RaffleCreated>(), create.event(&raffle, false));
    let after = core_asset_at(&test, &pig).base;
    assert_eq!(
        after,
        BaseAssetV1 {
            owner: create.accounts.raffle,
            ..before.base
        }
    );
    // The Raffle's rent and the draw fee, at today's rate (section 3).
    assert_eq!(balance - test.lamports(&creator.pubkey()), 19_991_200);
    assert_eq!(test.svm.get_account(&collection).unwrap().data, data);
}

/// The raffle of a Core prize is the raffle of a token prize in everything
/// but the prize: the two creates write it, and its event, with the same
/// code.
#[test]
fn a_core_raffle_differs_from_a_token_raffle_only_in_its_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let mint = token(&mut test, 6);
    give(&mut test, mint, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, mint);
    let terms = RaffleTerms {
        end_ts: NOW + DAY,
        entry_cap: 2,
        title: "GM #7".into(),
        ..terms(NOW)
    };
    let core = Create::with_nonce(creator.pubkey(), 1, asset, collection).on(terms.clone());
    let token_accounts = create_raffle_accounts(creator.pubkey(), 2, mint, PrizeKind::Mint, mint);

    let of_core = core.send(&mut test, &creator).event::<RaffleCreated>();
    let of_token = test
        .send(
            &[create_raffle(&token_accounts, 2, 400, &terms)],
            &[&creator],
        )
        .event::<RaffleCreated>();

    let (core_raffle, token_raffle) = (
        core.raffle(&test).unwrap(),
        test.raffle(&token_accounts.raffle).unwrap(),
    );
    assert_eq!(
        core_raffle,
        Raffle {
            // Each address has its own bumps.
            bump: core_raffle.bump,
            vault_bump: core_raffle.vault_bump,
            nonce: 1,
            escrow_kind: EscrowKind::Core.into(),
            prize_mint: asset,
            prize_amount: 1,
            ..token_raffle
        }
    );
    assert_eq!(
        of_core,
        RaffleCreated {
            raffle: core.accounts.raffle,
            nonce: 1,
            escrow_kind: EscrowKind::Core.into(),
            prize_mint: asset,
            prize_amount: 1,
            allowlist_kind: PrizeKind::CoreCollection.into(),
            allowlist_address: collection,
            ..of_token
        }
    );
}

/// The figures the documents give are at today's rent, which LiteSVM's
/// sysvar isn't at. A Core prize fronts the Raffle's rent and the draw fee,
/// and no escrow's (docs/account-model.md, section 3).
#[test]
fn at_todays_rent_a_core_create_fronts_what_the_documents_say() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    test.svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let create = Create::new(creator.pubkey(), asset, collection);
    let before = test.lamports(&creator.pubkey());

    create.send(&mut test, &creator);

    let (raffle, draw_fee) = (
        test.lamports(&create.accounts.raffle),
        test.lamports(&create.accounts.vault),
    );
    assert_eq!((raffle, draw_fee), (4_475_480, 15_515_720));
    let fronted = before - test.lamports(&creator.pubkey());
    assert_eq!(fronted, raffle + draw_fee);
    assert_eq!(fronted, 19_991_200);
    let figure = "The creator pays 19,991,200 lamports";
    assert!(INSTRUCTIONS.contains(figure), "{figure}");
}

/// mpl-core moves an asset for its owner. A creator that names an asset of
/// somebody else's gets mpl-core's error, and nothing is created.
#[test]
fn a_creator_escrows_only_an_asset_it_owns() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let other = test.stranger();
    let (collection, asset) = listed_pig(&mut test, &deployer, other.pubkey());

    let create = Create::new(creator.pubkey(), asset, collection);

    assert_eq!(
        create.refused_by_mpl_core(&mut test, &creator),
        NO_APPROVALS
    );
    assert!(create.raffle(&test).is_none());
    assert!(test.svm.get_account(&create.accounts.vault).is_none());
    assert_eq!(core_owner(&test, &asset), other.pubkey());

    // Its owner raffles it, once it is in the registry.
    test.send(
        &[creator_add(
            deployer.pubkey(),
            other.pubkey(),
            label("Partner Y"),
        )],
        &[&deployer],
    );
    Create::new(other.pubkey(), asset, collection).send(&mut test, &other);
}

/// Anchor creates the Raffle at the creator's cost before the program checks
/// anything, and the program moves the draw fee last. A creator that can't
/// pay for either fails with the system program's error, and the asset stays
/// its own: no raffle exists whose draw isn't paid for (spec E-C9).
#[test]
fn a_creator_without_the_rent_and_the_draw_fee_escrows_nothing() {
    let (mut test, deployer) = initialized();
    let raffle_rent = rent(&test, Raffle::SPACE);
    let draw_fee = test.draw_fee();
    let least = rent(&test, 0);
    let collection = core_collection(&mut test);
    allowlist(&mut test, &deployer, PrizeKind::CoreCollection, collection);
    // A creator of the registry with `balance` lamports, and its create: how
    // it went, what the creator then has, and whether the Raffle owns the
    // asset.
    let mut create_with = |balance: u64| {
        let creator = Keypair::new();
        test.svm.airdrop(&creator.pubkey(), balance).unwrap();
        test.send(
            &[creator_add(
                deployer.pubkey(),
                creator.pubkey(),
                label("Partner X"),
            )],
            &[&deployer],
        );
        let asset = core_collection_asset(&mut test, collection, creator.pubkey());
        let create = Create::new(creator.pubkey(), asset, collection);
        let result = test.try_send(&[create.instruction()], &[&creator]);
        let escrowed = core_owner(&test, &asset) == create.accounts.raffle;
        assert_eq!(escrowed, create.raffle(&test).is_some());
        assert_eq!(escrowed, test.lamports(&create.accounts.vault) > 0);
        (result, test.lamports(&creator.pubkey()), escrowed)
    };

    // One lamport short of the Raffle's rent, the rent and nothing for the
    // fee, and one lamport short of the fee.
    for balance in [
        raffle_rent - 1,
        raffle_rent,
        raffle_rent + least,
        raffle_rent + draw_fee - 1,
    ] {
        let (result, left, escrowed) = create_with(balance);
        let failed = result.unwrap_err();
        assert_eq!(failed_program(&failed), system_program::ID, "{balance}");
        assert_eq!(custom_error(&failed), 1, "{balance}");
        assert_eq!(left, balance);
        assert!(!escrowed, "{balance}");
    }

    // The rent, the fee and a remainder that no account may hold.
    let (result, _, escrowed) = create_with(raffle_rent + draw_fee + 1);
    assert!(matches!(
        result.unwrap_err().err,
        TransactionError::InsufficientFundsForRent { .. }
    ));
    assert!(!escrowed);

    // All of it to the lamport, and with the least an account holds on top.
    for left in [0, least] {
        let (result, balance, escrowed) = create_with(raffle_rent + draw_fee + left);
        assert!(result.is_ok(), "{left}");
        assert_eq!(balance, left);
        assert!(escrowed, "{left}");
    }
}

/// Anyone can send lamports to the raffle's address and to its vault's
/// before either exists, and neither keeps the raffle from being created.
#[test]
fn lamports_sent_to_a_core_raffles_addresses_are_no_obstacle() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection);
    let (raffle_rent, draw_fee) = (rent(&test, Raffle::SPACE), test.draw_fee());
    // The least an empty address can be sent.
    let gift = rent(&test, 0);
    for address in [create.accounts.raffle, create.accounts.vault] {
        test.svm.airdrop(&address, gift).unwrap();
    }
    let before = test.lamports(&creator.pubkey());

    create.send(&mut test, &creator);

    assert_eq!(create.raffle(&test), Some(create.expected(&test)));
    assert_eq!(core_owner(&test, &asset), create.accounts.raffle);
    assert_eq!(test.lamports(&create.accounts.raffle), raffle_rent);
    // The gift is in the vault with the fee, and isn't counted as fee.
    assert_eq!(test.lamports(&create.accounts.vault), gift + draw_fee);
    assert_eq!(
        test.lamports(&creator.pubkey()),
        before - (raffle_rent - gift) - draw_fee
    );
}

/// A Raffle's address is known before the raffle exists, and anyone can make
/// it the owner of an asset. That doesn't make the asset a prize: the prize
/// is the asset the create names, which its creator signs over.
#[test]
fn an_asset_sent_to_a_raffles_address_is_not_its_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let stray = core_collection_asset(&mut test, collection, creator.pubkey());
    let (address, _) = pda::raffle(&creator.pubkey(), NONCE);
    let send = core_transfer(&test, stray, collection, creator.pubkey(), address);
    test.send(&[send], &[&creator]);
    assert_eq!(core_owner(&test, &stray), address);

    // The creator no longer owns it, so it can't put it up.
    assert_eq!(
        Create::new(creator.pubkey(), stray, collection).refused_by_mpl_core(&mut test, &creator),
        NO_APPROVALS
    );

    let create = Create::new(creator.pubkey(), asset, collection);
    create.send(&mut test, &creator);

    // The Raffle now owns both, and names one.
    assert_eq!(create.raffle(&test).unwrap().prize_mint, asset);
    assert_eq!(core_owner(&test, &asset), address);
    assert_eq!(core_owner(&test, &stray), address);
}

// The nonce.

/// A creator's nonces are one series, whatever the prizes: a raffle of a
/// token and one of an asset can't share a nonce while either exists.
#[test]
fn a_creator_uses_a_nonce_once_at_a_time_whatever_the_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let second = core_collection_asset(&mut test, collection, creator.pubkey());
    let mint = token(&mut test, 6);
    give(&mut test, mint, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, mint);
    let of_token = |nonce| {
        let accounts = create_raffle_accounts(creator.pubkey(), nonce, mint, PrizeKind::Mint, mint);
        create_raffle(&accounts, nonce, 400, &terms(NOW))
    };
    // The system program's "already in use": Anchor creates the Raffle
    // before the program checks anything.
    let in_use = |failed: Box<FailedTransactionMetadata>| {
        assert_eq!(failed_program(&failed), system_program::ID);
        assert_eq!(custom_error(&failed), 0);
    };

    // An asset first, then a token and another asset under its nonce.
    Create::with_nonce(creator.pubkey(), 1, asset, collection).send(&mut test, &creator);
    in_use(test.try_send(&[of_token(1)], &[&creator]).unwrap_err());
    in_use(Create::with_nonce(creator.pubkey(), 1, second, collection).fail(&mut test, &creator));

    // A token first, then an asset under its nonce.
    test.send(&[of_token(2)], &[&creator]);
    in_use(Create::with_nonce(creator.pubkey(), 2, second, collection).fail(&mut test, &creator));

    // Under a nonce of its own it is a raffle like the first.
    let third = Create::with_nonce(creator.pubkey(), 3, second, collection);
    third.send(&mut test, &creator);
    assert_eq!(third.raffle(&test), Some(third.expected(&test)));
    assert_eq!(
        core_owner(&test, &asset),
        pda::raffle(&creator.pubkey(), 1).0
    );
}

/// A raffle has one address, and `create_core_raffle` creates it nowhere
/// else.
#[test]
fn create_core_raffle_creates_the_raffle_only_at_its_seeds() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let other = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());

    for elsewhere in [
        pda::raffle(&creator.pubkey(), NONCE + 1).0,
        pda::raffle(&other.pubkey(), NONCE).0,
        Keypair::new().pubkey(),
    ] {
        let mut create = Create::new(creator.pubkey(), asset, collection);
        create.accounts.raffle = elsewhere;
        // The vault a client would derive for the address it names.
        create.accounts.vault = pda::vault(&elsewhere).0;

        assert_eq!(
            create.refused_at(&mut test, &creator, "raffle"),
            u32::from(ErrorCode::ConstraintSeeds),
            "{elsewhere}"
        );
    }
}

// The creator.

/// Registries RD4: the authority creates without an entry, with the address
/// one would have or without it, and its create says so.
#[test]
fn the_authority_raffles_an_asset_without_an_entry() {
    let (mut test, deployer) = initialized();
    let collection = core_collection(&mut test);
    allowlist(&mut test, &deployer, PrizeKind::CoreCollection, collection);
    assert!(test.creator_entry(&deployer.pubkey()).is_none());

    for (nonce, with_the_address) in [(1, false), (2, true)] {
        let asset = core_collection_asset(&mut test, collection, deployer.pubkey());
        let mut create = Create::with_nonce(deployer.pubkey(), nonce, asset, collection);
        if !with_the_address {
            create = create.without_entry();
        }

        let sent = create.send(&mut test, &deployer);

        let raffle = create.raffle(&test).unwrap();
        assert_eq!(raffle, create.expected(&test));
        assert_eq!(sent.event::<RaffleCreated>(), create.event(&raffle, true));
    }
}

/// Spec E-C1: a wallet that is neither the authority nor in the Creator
/// Registry creates nothing, whatever it passes for an entry. An entry is an
/// account of the program's that reads as one. `create` has everything else
/// that can be at the address.
#[test]
fn a_wallet_outside_the_registry_raffles_no_asset() {
    let (mut test, deployer) = initialized();
    let stranger = test.stranger();
    let (collection, asset) = listed_pig(&mut test, &deployer, stranger.pubkey());
    let create = Create::new(stranger.pubkey(), asset, collection);
    let entry = pda::creator_entry(&stranger.pubkey()).0;

    // No entry, and the address one would have, where nothing is.
    assert_eq!(
        Create::new(stranger.pubkey(), asset, collection)
            .without_entry()
            .refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );
    assert_eq!(
        create.refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );
    // Lamports that someone sent there, and another account of the
    // program's put there: the prize's entry.
    test.svm.airdrop(&entry, 2_000_000).unwrap();
    assert_eq!(
        create.refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );
    let prize_entry = test.svm.get_account(&create.accounts.prize_entry).unwrap();
    test.svm.set_account(entry, prize_entry).unwrap();
    assert_eq!(
        create.refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );

    // An entry admits it.
    test.svm.set_account(entry, Account::default()).unwrap();
    test.send(
        &[creator_add(
            deployer.pubkey(),
            stranger.pubkey(),
            label("Partner Y"),
        )],
        &[&deployer],
    );
    create.send(&mut test, &stranger);
}

/// An entry admits the wallet it was added for: the seeds tie its address to
/// the creator.
#[test]
fn an_entry_admits_only_its_own_wallet_to_a_core_create() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let stranger = test.stranger();
    let (collection, asset) = listed_pig(&mut test, &deployer, stranger.pubkey());

    for other in [
        pda::creator_entry(&creator.pubkey()).0,
        pda::config().0,
        stranger.pubkey(),
    ] {
        let mut create = Create::new(stranger.pubkey(), asset, collection);
        create.accounts.creator_entry = Some(other);
        assert_eq!(
            create.refused_at(&mut test, &stranger, "creator_entry"),
            u32::from(ErrorCode::ConstraintSeeds),
            "{other}"
        );
    }
}

/// Naming a creator isn't enough: it has to sign.
#[test]
fn create_core_raffle_needs_the_creators_signature() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection);
    let mut instruction = create.instruction();
    assert_eq!(instruction.accounts[0].pubkey, creator.pubkey());
    instruction.accounts[0].is_signer = false;

    let failed = test.try_send(&[instruction], &[]).unwrap_err();

    assert_eq!(failed_program(&failed), raffles::ID);
    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::AccountNotSigner)
    );
    assert_eq!(failed_account(&failed).as_deref(), Some("creator"));
    assert!(create.raffle(&test).is_none());
    assert_eq!(core_owner(&test, &asset), creator.pubkey());
}

// The prize.

/// A `CoreCollection` entry admits every asset of its collection, each
/// under the one entry, and the event names the entry (registries §5).
#[test]
fn a_core_collection_entry_admits_the_assets_of_its_collection() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, first) = listed_pig(&mut test, &deployer, creator.pubkey());
    let second = core_collection_asset(&mut test, collection, creator.pubkey());

    for (nonce, asset) in [(1, first), (2, second)] {
        let create = Create::with_nonce(creator.pubkey(), nonce, asset, collection);

        let sent = create.send(&mut test, &creator);

        let raffle = create.raffle(&test).unwrap();
        assert_eq!(raffle, create.expected(&test));
        assert_eq!(sent.event::<RaffleCreated>(), create.event(&raffle, false));
        assert_eq!(core_owner(&test, &asset), create.accounts.raffle);
    }
}

/// Spec E-C2: an asset is of the collection its update authority names, and
/// the entry admits no other. One of another collection, one of none, and
/// one that names the collection's address as a plain update authority are
/// all refused: the last is what anyone can make.
#[test]
fn a_core_collection_entry_refuses_an_asset_that_is_not_of_its_collection() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, _) = listed_pig(&mut test, &deployer, creator.pubkey());
    let other = core_collection(&mut test);
    let of_another = core_collection_asset(&mut test, other, creator.pubkey());
    // The payer owns the two that are in no collection.
    let payer = test.payer.insecure_clone();
    test.send(
        &[creator_add(
            deployer.pubkey(),
            payer.pubkey(),
            label("Payer"),
        )],
        &[&deployer],
    );
    let of_none = core_asset(&mut test);
    let look_alike = Keypair::new();
    let made = CreateV2Builder::new()
        .asset(look_alike.pubkey())
        .payer(payer.pubkey())
        .update_authority(Some(collection))
        .name("Test Core Prize #1".into())
        .uri("https://example.com/nft.json".into())
        .instruction();
    test.send(&[made], &[&look_alike]);
    assert_eq!(
        core_asset_at(&test, &look_alike.pubkey())
            .base
            .update_authority,
        UpdateAuthority::Address(collection)
    );

    assert_eq!(
        Create::new(creator.pubkey(), of_another, collection).refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );
    for asset in [of_none, look_alike.pubkey()] {
        assert_eq!(
            Create::new(payer.pubkey(), asset, collection).refused(&mut test, &payer),
            u32::from(RaffleError::PrizeNotAllowlisted),
            "{asset}"
        );
    }
}

/// The collection is the account at the entry's address, and no other
/// account in its place: not even the collection the asset is really of.
#[test]
fn the_collection_is_the_account_the_entry_names() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let other = core_collection(&mut test);
    let of_another = core_collection_asset(&mut test, other, creator.pubkey());

    // An asset of an unlisted collection, with its own collection next to
    // the listed one's entry.
    let mut create = Create::new(creator.pubkey(), of_another, collection);
    create.accounts.prize_collection = other;
    assert_eq!(
        create.refused_at(&mut test, &creator, "prize_collection"),
        u32::from(ErrorCode::ConstraintAddress)
    );
    // The listed collection's asset with any other account.
    for elsewhere in [other, asset, creator.pubkey(), pda::config().0] {
        let mut create = Create::new(creator.pubkey(), asset, collection);
        create.accounts.prize_collection = elsewhere;
        assert_eq!(
            create.refused_at(&mut test, &creator, "prize_collection"),
            u32::from(ErrorCode::ConstraintAddress),
            "{elsewhere}"
        );
    }

    Create::new(creator.pubkey(), asset, collection).send(&mut test, &creator);
}

/// A collection that the allowlist doesn't list has no entry: the address
/// one would have holds nothing. The authority gets no way around that
/// either (registries RD5).
#[test]
fn an_asset_of_an_unlisted_collection_is_refused() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let collection = core_collection(&mut test);

    for wallet in [&creator, &deployer] {
        let asset = core_collection_asset(&mut test, collection, wallet.pubkey());
        let create = Create::new(wallet.pubkey(), asset, collection);
        assert_eq!(
            create.refused_at(&mut test, wallet, "prize_entry"),
            u32::from(ErrorCode::AccountNotInitialized)
        );
    }
}

/// Only a `CoreCollection` entry admits an asset. The other kinds name a
/// mint, and an entry of theirs admits no asset, whatever the instruction
/// is given next to it.
#[test]
fn only_a_core_collection_entry_admits_an_asset() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let mint = nft(&mut test);
    for kind in [PrizeKind::Mint, PrizeKind::Collection] {
        allowlist(&mut test, &deployer, kind, mint);
    }

    for kind in [PrizeKind::Mint, PrizeKind::Collection] {
        // The entry of a mint, with the mint where the collection goes: the
        // account at the entry's address.
        let mut create = Create::new(creator.pubkey(), asset, collection);
        create.accounts.prize_entry = pda::prize_entry(kind.into(), &mint).0;
        create.accounts.prize_collection = mint;
        assert_eq!(
            create.refused(&mut test, &creator),
            u32::from(RaffleError::PrizeNotAllowlisted),
            "{kind:?}"
        );
        // With the asset's collection there instead, the instruction names
        // an account the entry doesn't.
        create.accounts.prize_collection = collection;
        assert_eq!(
            create.refused_at(&mut test, &creator, "prize_collection"),
            u32::from(ErrorCode::ConstraintAddress),
            "{kind:?}"
        );
    }
}

/// The prize's entry is an account that `allowlist_add` created, at the
/// address it created it at. Nothing else in its place admits a prize.
#[test]
fn only_an_entry_of_the_allowlist_admits_an_asset() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let entry = pda::prize_entry(PrizeKind::CoreCollection.into(), &collection).0;
    let mut create = Create::new(creator.pubkey(), asset, collection);

    // The program's accounts that are no `PrizeEntry`.
    for other in [pda::config().0, pda::creator_entry(&creator.pubkey()).0] {
        create.accounts.prize_entry = other;
        assert_eq!(
            create.refused_at(&mut test, &creator, "prize_entry"),
            u32::from(ErrorCode::AccountDiscriminatorMismatch),
            "{other}"
        );
    }
    // The entry's bytes under another program.
    let mut copy = test.svm.get_account(&entry).unwrap();
    copy.owner = spl_token::ID;
    let copied = Keypair::new().pubkey();
    test.svm.set_account(copied, copy).unwrap();
    create.accounts.prize_entry = copied;
    assert_eq!(
        create.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::AccountOwnedByWrongProgram)
    );
    // An account of the program's that reads as the entry, away from the
    // entry's address. No instruction creates one: the seeds would catch it.
    let forged = Keypair::new().pubkey();
    test.svm
        .set_account(forged, test.svm.get_account(&entry).unwrap())
        .unwrap();
    create.accounts.prize_entry = forged;
    assert_eq!(
        create.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::ConstraintSeeds)
    );

    create.accounts.prize_entry = entry;
    create.send(&mut test, &creator);
}

/// The prize is an asset as mpl-core keeps one. Any other account in its
/// place is no asset of the collection: a wallet, a mint, the collection
/// itself, an asset's bytes under another program, and what mpl-core leaves
/// of an asset it burned.
#[test]
fn the_prize_is_an_asset_of_mpl_core() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let mint = nft(&mut test);
    let genuine = test.svm.get_account(&asset).unwrap();
    // The same bytes in an account of the Token program's.
    let elsewhere = Keypair::new().pubkey();
    let copy = Account {
        owner: spl_token::ID,
        ..genuine.clone()
    };
    test.svm.set_account(elsewhere, copy).unwrap();
    // An asset of the collection that its owner burned: mpl-core keeps the
    // account, as one byte that is no key.
    let burned = core_collection_asset(&mut test, collection, creator.pubkey());
    let burn = core_burn(&test, burned, collection, creator.pubkey());
    test.send(&[burn], &[&creator]);
    let remains = test.svm.get_account(&burned).unwrap();
    assert_eq!(remains.owner, mpl_core::ID);
    assert_eq!(remains.data, [Key::Uninitialized as u8]);

    for (what, in_its_place) in [
        ("a wallet", creator.pubkey()),
        ("a mint", mint),
        ("the collection", collection),
        ("an asset's bytes under another program", elsewhere),
        ("a burned asset", burned),
        ("nothing", Keypair::new().pubkey()),
    ] {
        let create = Create::new(creator.pubkey(), in_its_place, collection);
        assert_eq!(
            create.refused(&mut test, &creator),
            u32::from(RaffleError::PrizeNotAllowlisted),
            "{what}"
        );
    }
    // An asset cut short of its last byte reads as none either. Only
    // mpl-core writes its accounts, so no instruction leaves one.
    let mut cut_short = genuine.clone();
    cut_short.data.pop();
    test.svm.set_account(asset, cut_short).unwrap();
    assert_eq!(
        Create::new(creator.pubkey(), asset, collection).refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );

    test.svm.set_account(asset, genuine).unwrap();
    Create::new(creator.pubkey(), asset, collection).send(&mut test, &creator);
}

/// The asset has to be writable: mpl-core writes its new owner into it.
#[test]
fn the_prize_asset_is_passed_as_writable() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection);
    let mut instruction = create.instruction();
    let meta = instruction
        .accounts
        .iter_mut()
        .find(|meta| meta.pubkey == asset)
        .unwrap();
    meta.is_writable = false;

    let failed = test.try_send(&[instruction], &[&creator]).unwrap_err();

    assert_eq!(failed_program(&failed), raffles::ID);
    assert_eq!(custom_error(&failed), u32::from(ErrorCode::ConstraintMut));
    assert_eq!(failed_account(&failed).as_deref(), Some("prize_asset"));
    assert_eq!(core_owner(&test, &asset), creator.pubkey());
}

/// `allowlist_add` took the entry's address for a collection of mpl-core's.
/// The create reads the account again, with its plugins: an entry whose
/// address holds no collection any more admits nothing. mpl-core burns only
/// a collection without assets, so nothing leaves an asset next to such an
/// account: each check is what would catch one.
#[test]
fn an_entry_whose_collection_is_no_collection_admits_nothing() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let genuine = test.svm.get_account(&collection).unwrap();
    let create = Create::new(creator.pubkey(), asset, collection);

    for (what, account) in [
        (
            "a collection's bytes under another program",
            Account {
                owner: spl_token::ID,
                ..genuine.clone()
            },
        ),
        (
            "what mpl-core leaves of an account it closed",
            Account {
                data: vec![Key::Uninitialized as u8],
                ..genuine.clone()
            },
        ),
        ("an asset", test.svm.get_account(&asset).unwrap()),
    ] {
        test.svm.set_account(collection, account).unwrap();
        assert_eq!(
            create.refused(&mut test, &creator),
            u32::from(RaffleError::PrizeNotAllowlisted),
            "{what}"
        );
    }

    test.svm.set_account(collection, genuine).unwrap();
    create.send(&mut test, &creator);
}

/// Spec E-C7: delisting a collection gates the next create with one of its
/// assets, and nothing else. The raffle that holds one stays as it is, and
/// so does the asset: the raffle keeps no reference to the entry.
#[test]
fn a_delisted_collection_keeps_its_raffle_and_enters_no_other() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let second = core_collection_asset(&mut test, collection, creator.pubkey());
    let first = Create::with_nonce(creator.pubkey(), 1, asset, collection);
    let entry = test.svm.get_account(&first.accounts.prize_entry);
    first.send(&mut test, &creator);
    // The create read the entry and wrote nothing to it.
    assert_eq!(test.svm.get_account(&first.accounts.prize_entry), entry);
    let live = [first.accounts.raffle, asset].map(|address| test.svm.get_account(&address));
    // Neither the entry nor the collection is anywhere in the Raffle: the
    // event is where they are.
    let raffle = test.svm.get_account(&first.accounts.raffle).unwrap();
    for absent in [first.accounts.prize_entry, collection] {
        assert!(!raffle
            .data
            .windows(32)
            .any(|window| window == absent.as_ref()));
    }

    test.send(
        &[allowlist_remove(
            deployer.pubkey(),
            PrizeKind::CoreCollection,
            collection,
        )],
        &[&deployer],
    );

    assert_eq!(
        [first.accounts.raffle, asset].map(|address| test.svm.get_account(&address)),
        live
    );
    let next = Create::with_nonce(creator.pubkey(), 2, second, collection);
    assert_eq!(
        next.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
}

// Spec E-C10: plugins that reach an asset in escrow.

/// Spec E-C10: a permanent transfer, burn or freeze delegate on the asset.
/// Its authority could take, destroy or lock the prize while the Raffle owns
/// it. The freeze delegate is refused whether or not it has frozen the asset
/// yet, and each of them whoever holds it.
#[test]
fn a_permanent_delegate_on_the_asset_refuses_the_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, _) = listed_pig(&mut test, &deployer, creator.pubkey());
    let holder = Keypair::new().pubkey();

    for delegate in permanent_delegates() {
        // Under the update authority, which is the default, and in the
        // hands of an address.
        for pair in [plugin(delegate.clone()), delegated(delegate, holder)] {
            let asset = core_collection_asset_with(
                &mut test,
                collection,
                creator.pubkey(),
                vec![pair.clone()],
                Vec::new(),
            );
            let create = Create::new(creator.pubkey(), asset, collection);
            assert_eq!(
                create.refused(&mut test, &creator),
                u32::from(RaffleError::PrizePermanentDelegate),
                "{pair:?}"
            );
        }
    }
}

/// Spec E-C10: the same on the collection, where the delegate reaches every
/// asset of it: none of them is a prize, though no asset has a plugin of its
/// own.
#[test]
fn a_permanent_delegate_on_the_collection_refuses_its_assets() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);

    for delegate in permanent_delegates() {
        let piggy = royalties(&test, RuleSet::None);
        let collection =
            core_collection_with(&mut test, vec![piggy, plugin(delegate.clone())], Vec::new());
        allowlist(&mut test, &deployer, PrizeKind::CoreCollection, collection);
        let asset = core_collection_asset(&mut test, collection, creator.pubkey());
        assert!(core_asset_at(&test, &asset).plugin_header.is_none());

        let create = Create::new(creator.pubkey(), asset, collection);

        assert_eq!(
            create.refused(&mut test, &creator),
            u32::from(RaffleError::PrizePermanentDelegate),
            "{delegate:?}"
        );
    }
}

/// Spec E-C10: an external plugin on the asset or on its collection, whatever
/// it does: an oracle that can refuse a transfer, and data that has no say in
/// one.
#[test]
fn an_external_plugin_refuses_the_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (plain, _) = listed_pig(&mut test, &deployer, creator.pubkey());
    let linked = ExternalPluginAdapterInitInfo::LinkedAppData(LinkedAppDataInitInfo {
        data_authority: PluginAuthority::UpdateAuthority,
        init_plugin_authority: None,
        schema: None,
    });

    for external in [oracle(), app_data()] {
        let asset = core_collection_asset_with(
            &mut test,
            plain,
            creator.pubkey(),
            Vec::new(),
            vec![external.clone()],
        );
        assert_eq!(
            Create::new(creator.pubkey(), asset, plain).refused(&mut test, &creator),
            u32::from(RaffleError::PrizeExternalPlugin),
            "{external:?}"
        );
    }
    // On a collection, also the kind that only a collection takes.
    for external in [oracle(), app_data(), linked] {
        let piggy = royalties(&test, RuleSet::None);
        let collection = core_collection_with(&mut test, vec![piggy], vec![external.clone()]);
        allowlist(&mut test, &deployer, PrizeKind::CoreCollection, collection);
        let asset = core_collection_asset(&mut test, collection, creator.pubkey());
        assert_eq!(
            Create::new(creator.pubkey(), asset, collection).refused(&mut test, &creator),
            u32::from(RaffleError::PrizeExternalPlugin),
            "{external:?}"
        );
    }
}

/// A collection is read at every create, and not when it is listed: one
/// that gains an external plugin admits no further prize. The raffle it
/// already has a prize in runs on.
#[test]
fn a_collection_that_gains_an_external_plugin_admits_no_further_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let second = core_collection_asset(&mut test, collection, creator.pubkey());
    let first = Create::with_nonce(creator.pubkey(), 1, asset, collection);
    first.send(&mut test, &creator);
    let live = test.svm.get_account(&first.accounts.raffle);

    // By the collection's update authority, the payer.
    let add = core_add_collection_external_plugin(&test, collection, app_data());
    test.send(&[add], &[]);

    assert_eq!(
        Create::with_nonce(creator.pubkey(), 2, second, collection).refused(&mut test, &creator),
        u32::from(RaffleError::PrizeExternalPlugin)
    );
    assert_eq!(test.svm.get_account(&first.accounts.raffle), live);
    assert_eq!(core_owner(&test, &asset), first.accounts.raffle);
}

/// mpl-core is upgradeable. A plugin of a type this build doesn't know could
/// be the next permanent delegate (spec E-C10), so it is refused, on the
/// asset and on the collection. The mpl-core among the fixtures writes no
/// such type: the byte is put into an account it wrote.
#[test]
fn a_plugin_the_program_does_not_know_refuses_the_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let with_attributes = core_collection_asset_with(
        &mut test,
        collection,
        creator.pubkey(),
        vec![plugin(Plugin::Attributes(Attributes {
            attribute_list: Vec::new(),
        }))],
        Vec::new(),
    );
    // The type after the last that mpl-core 0.12 has.
    let unknown = PluginType::Groups as u8 + 1;

    // On the asset, whose one plugin is its attributes.
    let at = first_plugin_type_of_asset(&test, &with_attributes);
    let genuine = retype_plugin(
        &mut test,
        with_attributes,
        at,
        PluginType::Attributes,
        unknown,
    );
    let create = Create::with_nonce(creator.pubkey(), 1, with_attributes, collection);
    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeUnknownPlugin)
    );
    test.svm.set_account(with_attributes, genuine).unwrap();
    create.send(&mut test, &creator);

    // On the collection, whose one plugin is its royalties.
    let at = first_plugin_type_of_collection(&test, &collection);
    let genuine = retype_plugin(&mut test, collection, at, PluginType::Royalties, unknown);
    let create = Create::with_nonce(creator.pubkey(), 2, asset, collection);
    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeUnknownPlugin)
    );
    test.svm.set_account(collection, genuine).unwrap();
    create.send(&mut test, &creator);
}

/// Every other plugin leaves the prize a prize. The owner's own plugins pass
/// to the Raffle with the asset, and the update authority's change what the
/// asset says, and not who holds it (prize escrow §3, §5).
#[test]
fn plugins_that_cannot_reach_an_escrowed_asset_are_no_obstacle() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let attributes = || {
        plugin(Plugin::Attributes(Attributes {
            attribute_list: vec![Attribute {
                key: "Background".into(),
                value: "Mud".into(),
            }],
        }))
    };
    // A permanent plugin that is no delegate: it keeps the asset's owner
    // from acting through the asset, and moves, burns and freezes nothing.
    let freeze_execute = || {
        plugin(Plugin::PermanentFreezeExecute(PermanentFreezeExecute {
            frozen: true,
        }))
    };
    let piggy = royalties(&test, RuleSet::None);
    let collection = core_collection_with(
        &mut test,
        vec![piggy, attributes(), freeze_execute()],
        Vec::new(),
    );
    allowlist(&mut test, &deployer, PrizeKind::CoreCollection, collection);
    let asset = core_collection_asset_with(
        &mut test,
        collection,
        creator.pubkey(),
        vec![
            attributes(),
            freeze_execute(),
            plugin(Plugin::FreezeDelegate(FreezeDelegate { frozen: false })),
            plugin(Plugin::TransferDelegate(TransferDelegate {})),
            plugin(Plugin::BurnDelegate(BurnDelegate {})),
        ],
        Vec::new(),
    );

    let create = Create::new(creator.pubkey(), asset, collection);
    create.send(&mut test, &creator);

    assert_eq!(create.raffle(&test), Some(create.expected(&test)));
    assert_eq!(core_owner(&test, &asset), create.accounts.raffle);
}

/// An asset keeps traces of the plugins it had, and they are no obstacle.
/// mpl-core keeps the header and an empty registry in an asset whose plugins
/// were all removed. It leaves bytes behind the registry of one whose
/// delegates a transfer took back: their authorities take less room in the
/// registry than they did, and the account stays as long as it was.
#[test]
fn an_asset_that_had_plugins_is_a_prize_like_any_other() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (first_owner, delegate) = (test.stranger(), Keypair::new().pubkey());
    let (collection, _) = listed_pig(&mut test, &deployer, creator.pubkey());
    let payer = test.payer.pubkey();
    // What follows the base record in the asset's account.
    let after_the_record = |test: &Test, asset: &Pubkey| {
        let data = test.svm.get_account(asset).unwrap().data;
        let record = BaseAssetV1::from_bytes(&data).unwrap().len();
        data[record..].to_vec()
    };

    // One whose only plugin its owner removed again.
    let stripped = core_collection_asset_with(
        &mut test,
        collection,
        creator.pubkey(),
        vec![plugin(Plugin::FreezeDelegate(FreezeDelegate {
            frozen: false,
        }))],
        Vec::new(),
    );
    let remove = RemovePluginV1Builder::new()
        .asset(stripped)
        .collection(Some(collection))
        .payer(payer)
        .authority(Some(creator.pubkey()))
        .plugin_type(PluginType::FreezeDelegate)
        .instruction();
    test.send(&[remove], &[&creator]);
    // The header, and a registry of no plugin and no external one.
    let left = after_the_record(&test, &stripped);
    assert_eq!(left.len(), PluginHeaderV1::LEN + 9);
    assert_eq!(left[0], Key::PluginHeaderV1 as u8);
    assert_eq!(
        left[PluginHeaderV1::LEN..],
        [Key::PluginRegistryV1 as u8, 0, 0, 0, 0, 0, 0, 0, 0]
    );

    // One that changed hands with two delegates on it, which the transfer
    // gave to its new owner, the creator.
    let handed_on = core_collection_asset_with(
        &mut test,
        collection,
        first_owner.pubkey(),
        vec![
            delegated(Plugin::TransferDelegate(TransferDelegate {}), delegate),
            delegated(Plugin::BurnDelegate(BurnDelegate {}), delegate),
        ],
        Vec::new(),
    );
    let before = after_the_record(&test, &handed_on);
    let hand_on = core_transfer(
        &test,
        handed_on,
        collection,
        first_owner.pubkey(),
        creator.pubkey(),
    );
    test.send(&[hand_on], &[&first_owner]);
    // As long as it was, with a registry that is two addresses shorter:
    // their bytes are what follows it now.
    let after = after_the_record(&test, &handed_on);
    assert_eq!(after.len(), before.len());
    let registry = first_plugin_type_of_asset(&test, &handed_on) - 5;
    let data = test.svm.get_account(&handed_on).unwrap().data;
    let listed = PluginRegistryV1::from_bytes(&data[registry..]).unwrap();
    let mut read = Vec::new();
    AnchorSerialize::serialize(&listed, &mut read).unwrap();
    assert_eq!(data.len() - registry - read.len(), 2 * 32);

    for (nonce, asset) in [(1, stripped), (2, handed_on)] {
        let create = Create::with_nonce(creator.pubkey(), nonce, asset, collection);
        create.send(&mut test, &creator);
        assert_eq!(create.raffle(&test), Some(create.expected(&test)));
        assert_eq!(core_owner(&test, &asset), create.accounts.raffle);
    }
}

// What mpl-core refuses on its own (spec E-C4).

/// A frozen asset doesn't move: mpl-core refuses the transfer, and the
/// create fails with it. Thawed, the same asset is a prize.
#[test]
fn a_frozen_asset_is_not_escrowed() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, _) = listed_pig(&mut test, &deployer, creator.pubkey());
    let asset = core_collection_asset_with(
        &mut test,
        collection,
        creator.pubkey(),
        vec![plugin(Plugin::FreezeDelegate(FreezeDelegate {
            frozen: true,
        }))],
        Vec::new(),
    );
    let create = Create::new(creator.pubkey(), asset, collection);

    assert_eq!(
        create.refused_by_mpl_core(&mut test, &creator),
        INVALID_AUTHORITY
    );
    assert!(create.raffle(&test).is_none());

    let thaw = core_update_plugin(
        &test,
        asset,
        collection,
        creator.pubkey(),
        Plugin::FreezeDelegate(FreezeDelegate { frozen: false }),
    );
    test.send(&[thaw], &[&creator]);
    create.send(&mut test, &creator);
}

/// A collection's royalties can name the programs its assets may move
/// between. mpl-core asks that of the program that owns the sender and of
/// the one that owns the receiver: a creator's wallet is the system
/// program's, and a Raffle is this program's. A rule set that lets an asset
/// into escrow therefore names both, and lets it out to a wallet again
/// (prize escrow §5).
#[test]
fn royalties_that_refuse_the_program_keep_an_asset_out_of_escrow() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let mut nonce = 0;
    // Whether an asset of a collection under `rule_set` is escrowed, and
    // mpl-core's error when it isn't.
    let mut create_under = |rule_set: RuleSet| {
        nonce += 1;
        let rules = royalties(&test, rule_set);
        let collection = core_collection_with(&mut test, vec![rules], Vec::new());
        allowlist(&mut test, &deployer, PrizeKind::CoreCollection, collection);
        let asset = core_collection_asset(&mut test, collection, creator.pubkey());
        let create = Create::with_nonce(creator.pubkey(), nonce, asset, collection);
        match test.try_send(&[create.instruction()], &[&creator]) {
            Ok(_) => {
                assert_eq!(core_owner(&test, &asset), create.accounts.raffle);
                None
            }
            Err(failed) => {
                assert_eq!(failed_program(&failed), mpl_core::ID);
                assert!(create.raffle(&test).is_none());
                assert_eq!(core_owner(&test, &asset), creator.pubkey());
                Some(custom_error(&failed))
            }
        }
    };

    for refuses in [
        RuleSet::ProgramDenyList(vec![raffles::ID]),
        RuleSet::ProgramDenyList(vec![system_program::ID]),
        // An allow list has to name both.
        RuleSet::ProgramAllowList(vec![spl_token::ID]),
        RuleSet::ProgramAllowList(vec![raffles::ID]),
        RuleSet::ProgramAllowList(vec![system_program::ID]),
    ] {
        assert_eq!(
            create_under(refuses.clone()),
            Some(INVALID_AUTHORITY),
            "{refuses:?}"
        );
    }
    for admits in [
        RuleSet::None,
        RuleSet::ProgramDenyList(vec![spl_token::ID]),
        RuleSet::ProgramAllowList(vec![system_program::ID, raffles::ID]),
    ] {
        assert_eq!(create_under(admits.clone()), None, "{admits:?}");
    }
}

// What can happen to an asset that a Raffle owns (prize escrow §5).

/// Only the program signs for a Raffle. Neither the creator that put the
/// asset up, nor the update authority of its collection, nor anyone else
/// moves or burns it.
#[test]
fn nobody_but_the_raffle_moves_or_burns_an_escrowed_asset() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let stranger = test.stranger();
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection);
    create.send(&mut test, &creator);
    let escrowed = test.svm.get_account(&asset);
    // The payer is the collection's update authority.
    let update_authority = test.payer.insecure_clone();

    for who in [&creator, &update_authority, &stranger] {
        let transfer = core_transfer(&test, asset, collection, who.pubkey(), who.pubkey());
        assert_eq!(
            refused_by_mpl_core(&mut test, transfer, &[who]),
            NO_APPROVALS
        );
        let burn = core_burn(&test, asset, collection, who.pubkey());
        assert_eq!(refused_by_mpl_core(&mut test, burn, &[who]), NO_APPROVALS);
    }
    // The Raffle's address without its signature is a name: mpl-core asks
    // for the authority's.
    let mut unsigned = core_transfer(
        &test,
        asset,
        collection,
        create.accounts.raffle,
        creator.pubkey(),
    );
    for meta in &mut unsigned.accounts {
        if meta.pubkey == create.accounts.raffle {
            meta.is_signer = false;
        }
    }
    let failed = test.try_send(&[unsigned], &[]).unwrap_err();
    assert_eq!(
        failed.err,
        TransactionError::InstructionError(0, InstructionError::MissingRequiredSignature),
        "{}",
        failed.meta.pretty_logs()
    );

    assert_eq!(test.svm.get_account(&asset), escrowed);
}

/// A transfer, burn or freeze delegate that the creator granted before the
/// create has no power afterwards: mpl-core hands an owner's plugins to the
/// new owner with the asset. The Raffle grants nothing, and nobody else can
/// (prize escrow §3).
#[test]
fn a_delegate_the_creator_granted_has_no_power_over_an_escrowed_asset() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let delegate = test.stranger();
    let (collection, _) = listed_pig(&mut test, &deployer, creator.pubkey());
    let asset = core_collection_asset_with(
        &mut test,
        collection,
        creator.pubkey(),
        vec![
            delegated(
                Plugin::TransferDelegate(TransferDelegate {}),
                delegate.pubkey(),
            ),
            delegated(Plugin::BurnDelegate(BurnDelegate {}), delegate.pubkey()),
            delegated(
                Plugin::FreezeDelegate(FreezeDelegate { frozen: false }),
                delegate.pubkey(),
            ),
        ],
        Vec::new(),
    );
    // Who holds the asset's three plugins of the owner's.
    let authorities = |test: &Test| {
        let plugins = core_asset_at(test, &asset).plugin_list;
        [
            plugins.transfer_delegate.unwrap().base.authority,
            plugins.burn_delegate.unwrap().base.authority,
            plugins.freeze_delegate.unwrap().base.authority,
        ]
        .map(|authority| (authority.authority_type, authority.address))
    };
    assert_eq!(
        authorities(&test),
        [(AuthorityType::Address, Some(delegate.pubkey())); 3]
    );
    let create = Create::new(creator.pubkey(), asset, collection);

    create.send(&mut test, &creator);

    // Each plugin is the owner's again, and the owner is the Raffle.
    assert_eq!(core_owner(&test, &asset), create.accounts.raffle);
    assert_eq!(authorities(&test), [(AuthorityType::Owner, None); 3]);
    let escrowed = test.svm.get_account(&asset);
    for who in [&delegate, &creator] {
        let freeze = Plugin::FreezeDelegate(FreezeDelegate { frozen: true });
        // It grants itself no new one either: an owner's plugin is the
        // owner's to hand out.
        let grant = delegated(Plugin::TransferDelegate(TransferDelegate {}), who.pubkey());
        for instruction in [
            core_transfer(&test, asset, collection, who.pubkey(), who.pubkey()),
            core_burn(&test, asset, collection, who.pubkey()),
            core_update_plugin(&test, asset, collection, who.pubkey(), freeze),
            core_add_plugin(&test, asset, collection, who.pubkey(), grant),
        ] {
            assert_eq!(
                refused_by_mpl_core(&mut test, instruction, &[who]),
                NO_APPROVALS
            );
        }
    }
    assert_eq!(test.svm.get_account(&asset), escrowed);
}

/// The check at create holds for as long as the raffle does: mpl-core takes
/// a permanent delegate only where it creates an asset or a collection, and
/// moves no asset into a collection that has one (prize escrow §3). The
/// update authority of an escrowed asset's collection gets none onto the
/// asset or the collection.
#[test]
fn no_permanent_delegate_reaches_an_asset_after_it_is_escrowed() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection);
    create.send(&mut test, &creator);
    let escrowed = test.svm.get_account(&asset);
    let listed = test.svm.get_account(&collection);
    let update_authority = test.payer.pubkey();

    for delegate in permanent_delegates() {
        let on_the_asset = core_add_plugin(
            &test,
            asset,
            collection,
            update_authority,
            plugin(delegate.clone()),
        );
        assert_eq!(
            refused_by_mpl_core(&mut test, on_the_asset, &[]),
            INVALID_AUTHORITY,
            "{delegate:?}"
        );
        let on_the_collection =
            core_add_collection_plugin(&test, collection, plugin(delegate.clone()));
        assert_eq!(
            refused_by_mpl_core(&mut test, on_the_collection, &[]),
            INVALID_AUTHORITY,
            "{delegate:?}"
        );

        // A collection that was created with one takes no asset from
        // another.
        let with_delegate = core_collection_with(&mut test, vec![plugin(delegate)], Vec::new());
        let moved = UpdateV2Builder::new()
            .asset(asset)
            .collection(Some(collection))
            .payer(update_authority)
            .authority(Some(update_authority))
            .new_collection(Some(with_delegate))
            .new_update_authority(UpdateAuthority::Collection(with_delegate))
            .instruction();
        assert_eq!(
            refused_by_mpl_core(&mut test, moved, &[]),
            PERMANENT_DELEGATES_PREVENT_MOVE
        );
    }
    assert_eq!(test.svm.get_account(&asset), escrowed);
    assert_eq!(test.svm.get_account(&collection), listed);
}

/// The update authority of the collection can't take an escrowed asset,
/// whatever it changes about it (prize escrow §5). Each change here leaves a
/// transfer open, so nothing stands in its way but its own standing: its
/// transfer and its burn fail with mpl-core's `NoApprovals`, the error of an
/// instruction that nobody with a say in the asset approved.
///
/// It puts an oracle on the asset, which passes, moves the asset into
/// another collection of its own, and takes it out of any. Each attempt
/// brings the oracle's account, so the oracle isn't what refuses it.
#[test]
fn the_update_authority_cannot_take_an_escrowed_asset() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection);
    create.send(&mut test, &creator);
    // The payer is the collection's update authority.
    let me = test.payer.pubkey();
    let oracle = Keypair::new().pubkey();
    set_oracle(&mut test, oracle, ExternalValidationResult::Pass);
    let update = |collection: Pubkey| {
        let mut update = UpdateV2Builder::new();
        update
            .asset(asset)
            .collection(Some(collection))
            .payer(me)
            .authority(Some(me));
        update
    };
    // The update authority's transfer and burn of the asset, with the
    // collection the asset then has: neither is its to make.
    let takes_nothing = |test: &mut Test, collection: Option<Pubkey>| {
        let transfer = TransferV1Builder::new()
            .asset(asset)
            .collection(collection)
            .payer(me)
            .authority(Some(me))
            .new_owner(me)
            .add_remaining_account(AccountMeta::new_readonly(oracle, false))
            .instruction();
        let burn = BurnV1Builder::new()
            .asset(asset)
            .collection(collection)
            .payer(me)
            .authority(Some(me))
            .add_remaining_account(AccountMeta::new_readonly(oracle, false))
            .instruction();
        for instruction in [transfer, burn] {
            assert_eq!(refused_by_mpl_core(test, instruction, &[]), NO_APPROVALS);
        }
        assert_eq!(core_owner(test, &asset), create.accounts.raffle);
    };
    takes_nothing(&mut test, Some(collection));

    // An oracle on the asset: from here on mpl-core asks it about every
    // transfer and every burn, and it passes each.
    let add = core_add_external_plugin(&test, asset, collection, oracle_at(oracle, REFUSES));
    test.send(&[add], &[]);
    let oracles = core_asset_at(&test, &asset)
        .external_plugin_adapter_list
        .oracles;
    assert_eq!(oracles.len(), 1);
    takes_nothing(&mut test, Some(collection));

    // Into another collection under the same authority.
    let other = core_collection(&mut test);
    let moved = update(collection)
        .new_collection(Some(other))
        .new_update_authority(UpdateAuthority::Collection(other))
        .instruction();
    test.send(&[moved], &[]);
    assert_eq!(
        core_asset_at(&test, &asset).base.update_authority,
        UpdateAuthority::Collection(other)
    );
    takes_nothing(&mut test, Some(other));

    // Out of any collection, under the authority itself.
    let taken_out = update(other)
        .new_update_authority(UpdateAuthority::Address(me))
        .instruction();
    test.send(&[taken_out], &[]);
    assert_eq!(
        core_asset_at(&test, &asset).base.update_authority,
        UpdateAuthority::Address(me)
    );
    takes_nothing(&mut test, None);

    // The raffle still names the asset, and knows nothing of all this.
    assert_eq!(create.raffle(&test), Some(create.expected(&test)));
}

/// The one risk the program can't close (prize escrow §5, spec E-S10): the
/// update authority of the collection can block an escrowed asset, as a
/// token's issuer can freeze an escrow.
///
/// It puts an oracle on the asset after the create. While the oracle
/// refuses, mpl-core refuses every transfer of the asset, before it asks who
/// wants one: the same oracle on an asset outside escrow stops that asset's
/// own owner, and so it stops the Raffle. A rule set for the collection's
/// royalties that names this program does the same for every asset of the
/// collection.
#[test]
fn the_update_authority_can_block_an_escrowed_asset() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    // Two more of the collection, which stay their owner's.
    let outside = core_collection_asset(&mut test, collection, creator.pubkey());
    let next = core_collection_asset(&mut test, collection, creator.pubkey());
    let create = Create::with_nonce(creator.pubkey(), 1, asset, collection);
    create.send(&mut test, &creator);
    // The payer is the collection's update authority.
    let me = test.payer.pubkey();
    let buyer = Keypair::new().pubkey();
    let oracle = Keypair::new().pubkey();
    // `authority` moves `asset` to `new_owner`, with the oracle's account.
    let transfer = |asset: Pubkey, authority: Pubkey, new_owner: Pubkey| {
        TransferV1Builder::new()
            .asset(asset)
            .collection(Some(collection))
            .payer(me)
            .authority(Some(authority))
            .new_owner(new_owner)
            .add_remaining_account(AccountMeta::new_readonly(oracle, false))
            .instruction()
    };

    // The same oracle on the escrowed asset and on the one outside: mpl-core
    // takes it from the update authority, whoever owns the asset.
    set_oracle(&mut test, oracle, ExternalValidationResult::Rejected);
    for each in [asset, outside] {
        let add = core_add_external_plugin(&test, each, collection, oracle_at(oracle, REFUSES));
        test.send(&[add], &[]);
    }

    // While the oracle refuses, the owner of the asset outside can't move it:
    // mpl-core's refusal, where its transfer was the owner's to make.
    assert_eq!(
        refused_by_mpl_core(
            &mut test,
            transfer(outside, creator.pubkey(), buyer),
            &[&creator]
        ),
        INVALID_AUTHORITY
    );
    // A transfer of the escrowed one is refused the same way, before the
    // question of who asks.
    assert_eq!(
        refused_by_mpl_core(&mut test, transfer(asset, me, me), &[]),
        INVALID_AUTHORITY
    );

    // Once the oracle passes, the owner's transfer goes through, and the
    // update authority's attempt is the one nobody approved.
    set_oracle(&mut test, oracle, ExternalValidationResult::Pass);
    test.send(&[transfer(outside, creator.pubkey(), buyer)], &[&creator]);
    assert_eq!(core_owner(&test, &outside), buyer);
    assert_eq!(
        refused_by_mpl_core(&mut test, transfer(asset, me, me), &[]),
        NO_APPROVALS
    );

    // A rule set that names this program, given to the collection's
    // royalties after the create: mpl-core moves no asset of the collection
    // to a Raffle, and so none from one (prize escrow §5).
    let deny = royalties(&test, RuleSet::ProgramDenyList(vec![raffles::ID])).plugin;
    let ruled = core_update_collection_plugin(&test, collection, deny);
    test.send(&[ruled], &[]);
    assert_eq!(
        Create::with_nonce(creator.pubkey(), 2, next, collection)
            .refused_by_mpl_core(&mut test, &creator),
        INVALID_AUTHORITY
    );

    // The Raffle owns its asset through all of it.
    assert_eq!(core_owner(&test, &asset), create.accounts.raffle);
    assert_eq!(create.raffle(&test), Some(create.expected(&test)));
}

/// An external plugin that could approve a transfer would let whoever adds
/// it take an escrowed asset. The mpl-core among the fixtures has none: it
/// takes no lifecycle hook at all, and an oracle only to refuse. A fixture
/// of a later deploy that takes one fails here, and prize escrow §5 has to
/// be read again before that mpl-core is trusted with a prize.
#[test]
fn mpl_core_takes_no_external_plugin_that_approves_a_transfer() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    Create::new(creator.pubkey(), asset, collection).send(&mut test, &creator);
    let escrowed = test.svm.get_account(&asset);
    let listed = test.svm.get_account(&collection);
    let hook_that = |flags: u32| {
        ExternalPluginAdapterInitInfo::LifecycleHook(LifecycleHookInitInfo {
            hooked_program: Keypair::new().pubkey(),
            init_plugin_authority: None,
            lifecycle_checks: vec![
                (
                    HookableLifecycleEvent::Transfer,
                    ExternalCheckResult { flags },
                ),
                (HookableLifecycleEvent::Burn, ExternalCheckResult { flags }),
            ],
            extra_accounts: None,
            data_authority: None,
            schema: None,
        })
    };
    // Each as the update authority, the payer, adds it to the escrowed
    // asset and to its collection.
    let mut refused = |external: ExternalPluginAdapterInitInfo| {
        let on_the_asset = core_add_external_plugin(&test, asset, collection, external.clone());
        let on_the_collection = core_add_collection_external_plugin(&test, collection, external);
        [on_the_asset, on_the_collection]
            .map(|instruction| refused_by_mpl_core(&mut test, instruction, &[]))
    };

    // A hook, whatever it would do.
    for flags in [APPROVES, APPROVES | LISTENS, APPROVES | REFUSES, REFUSES] {
        assert_eq!(refused(hook_that(flags)), [NOT_AVAILABLE; 2], "{flags}");
    }
    // An oracle that would do anything but refuse.
    for flags in [APPROVES, APPROVES | LISTENS, APPROVES | REFUSES, LISTENS] {
        assert_eq!(
            refused(oracle_that(flags)),
            [ORACLE_CAN_REJECT_ONLY; 2],
            "{flags}"
        );
    }
    assert_eq!(test.svm.get_account(&asset), escrowed);
    assert_eq!(test.svm.get_account(&collection), listed);
}

// The terms, the pause and the order of the checks.

/// The terms are `create_raffle`'s, checked by the same code after the
/// prize and before anything moves: in the order of their fields, with an
/// asset that mpl-core wouldn't move.
#[test]
fn a_core_creates_terms_are_checked_after_its_prize_and_before_it_moves() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let other = test.stranger();
    let (collection, not_its_own) = listed_pig(&mut test, &deployer, other.pubkey());
    let unlisted = core_collection(&mut test);
    let of_another = core_collection_asset(&mut test, unlisted, creator.pubkey());
    let create =
        |asset, terms: RaffleTerms| Create::new(creator.pubkey(), asset, collection).on(terms);

    // An asset that the entry doesn't admit, with terms that are all wrong.
    assert_eq!(
        create(of_another, no_terms()).refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );

    // The terms, one field after the other, with an asset of the collection
    // that the creator doesn't own.
    let good = terms(NOW);
    let mut wrong = no_terms();
    let mut refused =
        |terms: &RaffleTerms| create(not_its_own, terms.clone()).refused(&mut test, &creator);
    assert_eq!(refused(&wrong), u32::from(RaffleError::InvalidDuration));
    wrong.end_ts = good.end_ts;
    assert_eq!(refused(&wrong), u32::from(RaffleError::InvalidRaffleCap));
    wrong.entry_cap = good.entry_cap;
    assert_eq!(
        refused(&wrong),
        u32::from(RaffleError::FullGangBonusMismatch)
    );
    wrong.full_gang_bonus = good.full_gang_bonus;
    assert_eq!(refused(&wrong), u32::from(RaffleError::InvalidRulesHash));
    wrong.rules_hash = good.rules_hash;
    assert_eq!(refused(&wrong), u32::from(RaffleError::InvalidRulesUri));
    wrong.rules_uri = good.rules_uri.clone();
    assert_eq!(refused(&wrong), u32::from(RaffleError::InvalidTitle));
    wrong.title = good.title.clone();
    assert_eq!(refused(&wrong), u32::from(RaffleError::InvalidDescription));
    wrong.description = good.description.clone();
    assert_eq!(wrong, good);

    // With terms that hold, the asset is what fails, in mpl-core.
    assert_eq!(
        create(not_its_own, good).refused_by_mpl_core(&mut test, &creator),
        NO_APPROVALS
    );

    // The asset moves before the fee does. A creator with the Raffle's rent
    // and without the fee gets mpl-core's error for an asset it doesn't own,
    // and the system program's for one it does.
    let poor = Keypair::new();
    test.svm
        .airdrop(&poor.pubkey(), rent(&test, Raffle::SPACE))
        .unwrap();
    test.send(
        &[creator_add(
            deployer.pubkey(),
            poor.pubkey(),
            label("Partner Y"),
        )],
        &[&deployer],
    );
    let its_own = core_collection_asset(&mut test, collection, poor.pubkey());
    assert_eq!(
        Create::new(poor.pubkey(), not_its_own, collection).refused_by_mpl_core(&mut test, &poor),
        NO_APPROVALS
    );
    let failed = Create::new(poor.pubkey(), its_own, collection).fail(&mut test, &poor);
    assert_eq!(failed_program(&failed), system_program::ID);
    assert_eq!(custom_error(&failed), 1);
}

/// Each rule of the terms holds for a Core prize as for a token: an end
/// within the config's bounds, a cap under the config's, the config's bonus,
/// and the raffle's rules.
#[test]
fn a_core_raffle_is_created_on_its_creators_terms() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let second = core_collection_asset(&mut test, collection, creator.pubkey());

    for (terms, error) in [
        (
            RaffleTerms {
                end_ts: NOW + 3_599,
                ..terms(NOW)
            },
            RaffleError::InvalidDuration,
        ),
        (
            RaffleTerms {
                entry_cap: 11,
                ..terms(NOW)
            },
            RaffleError::InvalidRaffleCap,
        ),
        (
            RaffleTerms {
                full_gang_bonus: 2,
                ..terms(NOW)
            },
            RaffleError::FullGangBonusMismatch,
        ),
        (
            RaffleTerms {
                rules_uri: String::new(),
                ..terms(NOW)
            },
            RaffleError::InvalidRulesUri,
        ),
    ] {
        assert_eq!(
            Create::new(creator.pubkey(), asset, collection)
                .on(terms)
                .refused(&mut test, &creator),
            u32::from(error)
        );
    }

    // The shortest raffle with a cap of one, and the longest strings.
    let shortest = Create::with_nonce(creator.pubkey(), 1, asset, collection).on(RaffleTerms {
        end_ts: NOW + 3_600,
        entry_cap: 1,
        ..terms(NOW)
    });
    let longest =
        Create::with_nonce(creator.pubkey(), 2, second, collection).on(longest_terms(NOW));
    for create in [shortest, longest] {
        let sent = create.send(&mut test, &creator);
        let raffle = create.raffle(&test).unwrap();
        assert_eq!(raffle, create.expected(&test));
        assert_eq!(sent.event::<RaffleCreated>(), create.event(&raffle, false));
    }
}

/// Spec E-C5: a pause blocks the create for everyone, the authority
/// included, before anything else the program checks itself.
#[test]
fn create_core_raffle_is_blocked_while_the_program_is_paused() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let stranger = test.stranger();
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let authoritys = core_collection_asset(&mut test, collection, deployer.pubkey());
    let pause = |paused| {
        update_config(
            deployer.pubkey(),
            ConfigUpdate {
                paused: Some(paused),
                ..ConfigUpdate::default()
            },
        )
    };
    let by_the_partner = Create::new(creator.pubkey(), asset, collection);
    let by_the_authority = Create::new(deployer.pubkey(), authoritys, collection).without_entry();
    // A wallet outside the registry, with an asset it doesn't own and terms
    // that no config admits.
    let by_a_stranger = Create::new(stranger.pubkey(), asset, collection)
        .without_entry()
        .on(no_terms());

    test.send(&[pause(true)], &[&deployer]);

    assert_eq!(
        by_the_partner.refused(&mut test, &creator),
        u32::from(RaffleError::Paused)
    );
    assert_eq!(
        by_the_authority.refused(&mut test, &deployer),
        u32::from(RaffleError::Paused)
    );
    assert_eq!(
        by_a_stranger.refused(&mut test, &stranger),
        u32::from(RaffleError::Paused)
    );

    test.send(&[pause(false)], &[&deployer]);

    assert_eq!(
        by_a_stranger.refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );
    by_the_partner.send(&mut test, &creator);
    by_the_authority.send(&mut test, &deployer);
}

/// A create with several things wrong fails at the first that is checked
/// (docs/instructions.md, section 3). Anchor reads the arguments and the
/// accounts, creates the Raffle, and checks the other accounts. Then the
/// program checks the pause, the creator and the prize: what the entry
/// admits, then the plugins it can't read, a permanent delegate, and an
/// external plugin.
/// `a_core_creates_terms_are_checked_after_its_prize_and_before_it_moves`
/// has the rest.
#[test]
fn a_core_create_fails_at_the_first_thing_that_is_checked() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let stranger = test.stranger();
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let spare = core_collection_asset(&mut test, collection, creator.pubkey());
    let unlisted = core_collection(&mut test);
    let create = |nonce, asset| Create::with_nonce(creator.pubkey(), nonce, asset, collection);
    let pause = |paused| {
        update_config(
            deployer.pubkey(),
            ConfigUpdate {
                paused: Some(paused),
                ..ConfigUpdate::default()
            },
        )
    };
    // Nonce 1 is in use, and the program is paused from here on.
    create(1, asset).send(&mut test, &creator);
    test.send(&[pause(true)], &[&deployer]);

    // The arguments are read before any account is: data that stops short,
    // with a collection that has no entry.
    let no_entry = Create::with_nonce(creator.pubkey(), 1, spare, unlisted);
    let mut cut_short = no_entry.instruction();
    cut_short.data.pop();
    let failed = test.try_send(&[cut_short], &[&creator]).unwrap_err();
    assert_eq!(failed_program(&failed), raffles::ID);
    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::InstructionDidNotDeserialize)
    );
    assert_eq!(failed_account(&failed), None);

    // The accounts are read before the Raffle is created: a nonce in use,
    // with a collection without an entry, with an account in the vault's
    // place that isn't the system program's, and with another program in
    // mpl-core's.
    assert_eq!(
        no_entry.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
    let mut no_system_account = create(1, spare);
    no_system_account.accounts.vault = pda::config().0;
    assert_eq!(
        no_system_account.refused_at(&mut test, &creator, "vault"),
        u32::from(ErrorCode::AccountNotSystemOwned)
    );
    let mut no_mpl_core = create(1, spare);
    no_mpl_core.accounts.mpl_core_program = spl_token::ID;
    assert_eq!(
        no_mpl_core.refused_at(&mut test, &creator, "mpl_core_program"),
        u32::from(ErrorCode::InvalidProgramId)
    );

    // The Raffle is created before the other accounts are checked: a nonce
    // in use, with a system account that isn't the raffle's vault, and with
    // a collection that isn't the entry's.
    let mut in_use = create(1, spare);
    in_use.accounts.vault = creator.pubkey();
    let failed = in_use.fail(&mut test, &creator);
    assert_eq!(failed_program(&failed), system_program::ID);
    assert_eq!(custom_error(&failed), 0);
    let mut in_use = create(1, spare);
    in_use.accounts.prize_collection = unlisted;
    let failed = in_use.fail(&mut test, &creator);
    assert_eq!(failed_program(&failed), system_program::ID);
    assert_eq!(custom_error(&failed), 0);

    // The other accounts are checked before the pause, in their order: the
    // vault's address before the collection's.
    let mut not_its_vault = create(2, spare);
    not_its_vault.accounts.vault = creator.pubkey();
    not_its_vault.accounts.prize_collection = unlisted;
    assert_eq!(
        not_its_vault.refused_at(&mut test, &creator, "vault"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    let mut not_its_collection = create(2, spare);
    not_its_collection.accounts.prize_collection = unlisted;
    assert_eq!(
        not_its_collection.refused_at(&mut test, &creator, "prize_collection"),
        u32::from(ErrorCode::ConstraintAddress)
    );

    // The pause before the creator, and the creator before the prize: a
    // wallet outside the registry, with an asset that is none.
    let by_a_stranger = Create::new(stranger.pubkey(), stranger.pubkey(), collection);
    assert_eq!(
        by_a_stranger.refused(&mut test, &stranger),
        u32::from(RaffleError::Paused)
    );
    test.send(&[pause(false)], &[&deployer]);
    assert_eq!(
        by_a_stranger.refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );

    // The prize, in the order of `PrizeEntry::admits_asset`. A collection
    // with a permanent delegate and an external plugin, and an asset of it
    // with both as well.
    let both = |test: &mut Test| {
        let delegate = plugin(Plugin::PermanentBurnDelegate(PermanentBurnDelegate {}));
        let collection = core_collection_with(test, vec![delegate], vec![oracle()]);
        let delegate = plugin(Plugin::PermanentTransferDelegate(
            PermanentTransferDelegate {},
        ));
        let asset = core_collection_asset_with(
            test,
            collection,
            creator.pubkey(),
            vec![delegate],
            vec![app_data()],
        );
        (collection, asset)
    };
    let (guarded, its_asset) = both(&mut test);
    allowlist(&mut test, &deployer, PrizeKind::CoreCollection, guarded);
    // An asset of another collection under the guarded collection's entry:
    // what the entry doesn't admit comes before any plugin.
    let (_, of_another) = both(&mut test);
    assert_eq!(
        Create::new(creator.pubkey(), of_another, guarded).refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );
    // A plugin the program can't read comes before the delegate: the
    // collection's delegate, under a type mpl-core doesn't have.
    let at = first_plugin_type_of_collection(&test, &guarded);
    let genuine = retype_plugin(
        &mut test,
        guarded,
        at,
        PluginType::PermanentBurnDelegate,
        u8::MAX,
    );
    let create = Create::new(creator.pubkey(), its_asset, guarded);
    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeUnknownPlugin)
    );
    // And the delegate before the external plugin.
    test.svm.set_account(guarded, genuine).unwrap();
    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizePermanentDelegate)
    );
}

/// The two programs a create calls are taken at their addresses, and the
/// event authority is the program's own.
#[test]
fn the_programs_of_a_core_create_are_the_ones_it_names() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = || Create::new(creator.pubkey(), asset, collection);
    // A program that is neither.
    let other = spl_token::ID;

    let mut wrong = create();
    wrong.accounts.mpl_core_program = other;
    assert_eq!(
        wrong.refused_at(&mut test, &creator, "mpl_core_program"),
        u32::from(ErrorCode::InvalidProgramId)
    );
    // An account that is no program at all: the collection, which mpl-core
    // owns.
    let mut wrong = create();
    wrong.accounts.mpl_core_program = collection;
    assert_eq!(
        wrong.refused_at(&mut test, &creator, "mpl_core_program"),
        u32::from(ErrorCode::InvalidProgramId)
    );
    let mut wrong = create();
    wrong.accounts.system_program = other;
    assert_eq!(
        wrong.refused_at(&mut test, &creator, "system_program"),
        u32::from(ErrorCode::InvalidProgramId)
    );
    let mut wrong = create();
    wrong.accounts.event_authority = creator.pubkey();
    assert_eq!(
        wrong.refused_at(&mut test, &creator, "event_authority"),
        u32::from(ErrorCode::ConstraintAddress)
    );
    // The last account is the program itself, which the runtime needs among
    // the accounts for the event.
    let mut wrong = create();
    wrong.accounts.program = other;
    let failed = wrong.fail(&mut test, &creator);
    assert_eq!(
        failed.err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount),
        "{}",
        failed.meta.pretty_logs()
    );

    create().send(&mut test, &creator);
}

/// The draw fee goes to the raffle's own vault, the account at
/// `[b"vault", raffle]`, and to no other account in its place.
#[test]
fn the_draw_fee_of_a_core_raffle_goes_to_its_own_vault() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = || Create::new(creator.pubkey(), asset, collection);
    let other_raffle = pda::raffle(&creator.pubkey(), NONCE + 1).0;

    for elsewhere in [
        pda::vault(&other_raffle).0,
        creator.pubkey(),
        Keypair::new().pubkey(),
    ] {
        let mut wrong = create();
        wrong.accounts.vault = elsewhere;
        assert_eq!(
            wrong.refused_at(&mut test, &creator, "vault"),
            u32::from(ErrorCode::ConstraintSeeds),
            "{elsewhere}"
        );
    }
    // An account of another program's: the config, and the asset.
    for elsewhere in [pda::config().0, asset] {
        let mut wrong = create();
        wrong.accounts.vault = elsewhere;
        assert_eq!(
            wrong.refused_at(&mut test, &creator, "vault"),
            u32::from(ErrorCode::AccountNotSystemOwned),
            "{elsewhere}"
        );
    }
    // The vault itself, which the instruction doesn't let be written.
    let mut instruction = create().instruction();
    let vault = instruction
        .accounts
        .iter_mut()
        .find(|meta| meta.pubkey == create().accounts.vault)
        .unwrap();
    vault.is_writable = false;
    let failed = test.try_send(&[instruction], &[&creator]).unwrap_err();
    assert_eq!(failed_program(&failed), raffles::ID);
    assert_eq!(custom_error(&failed), u32::from(ErrorCode::ConstraintMut));
    assert_eq!(failed_account(&failed).as_deref(), Some("vault"));

    create().send(&mut test, &creator);
    assert_eq!(test.lamports(&create().accounts.vault), test.draw_fee());
}

/// Without a config there is no authority, no pause flag and no registry.
#[test]
fn create_core_raffle_needs_a_config() {
    let mut test = Test::new();
    let creator = test.stranger();
    let collection = core_collection(&mut test);
    let asset = core_collection_asset(&mut test, collection, creator.pubkey());

    let create = Create::new(creator.pubkey(), asset, collection);

    assert_eq!(
        create.refused_at(&mut test, &creator, "config"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
}

/// A create whose data doesn't read as its two arguments fails in Anchor,
/// before any account is read: a string that isn't UTF-8, and data that
/// stops short.
#[test]
fn a_core_create_whose_data_is_not_its_arguments_is_refused() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection);
    let mut cut_short = create.instruction();
    cut_short.data.pop();
    let mut not_text = create.instruction();
    let title = create.terms.title.as_bytes();
    let at = not_text
        .data
        .windows(title.len())
        .position(|window| window == title)
        .unwrap();
    not_text.data[at] = 0xff;

    for (what, instruction) in [("cut short", cut_short), ("not UTF-8", not_text)] {
        let failed = test.try_send(&[instruction], &[&creator]).unwrap_err();
        assert_eq!(failed_program(&failed), raffles::ID, "{what}");
        assert_eq!(
            custom_error(&failed),
            u32::from(ErrorCode::InstructionDidNotDeserialize),
            "{what}"
        );
        assert_eq!(failed_account(&failed), None, "{what}");
        assert!(create.raffle(&test).is_none());
    }

    create.send(&mut test, &creator);
}

/// A collection's entry has to exist before the raffle, and one transaction
/// can do both: a DAO Drop lists the collection and raffles one of its
/// assets together (registries RD5). Each instruction emits its event.
#[test]
fn a_collection_is_allowlisted_and_its_asset_raffled_in_one_transaction() {
    let (mut test, deployer) = initialized();
    let collection = core_collection(&mut test);
    let asset = core_collection_asset(&mut test, collection, deployer.pubkey());
    let create = Create::new(deployer.pubkey(), asset, collection).without_entry();

    let sent = test.send(
        &[
            allowlist_add(deployer.pubkey(), PrizeKind::CoreCollection, collection),
            create.instruction(),
        ],
        &[&deployer],
    );

    let raffle = create.raffle(&test).unwrap();
    assert_eq!(raffle, create.expected(&test));
    let events = sent.events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        decode_event::<RaffleCreated>(&events[1].data),
        create.event(&raffle, true)
    );
}

/// The largest Core create there is: an entry for the creator, and every
/// string at its longest. It fits one transaction, also behind the two
/// instructions that set a priority fee, and the compute budget an
/// instruction has by default.
#[test]
fn the_largest_core_create_fits_a_transaction_and_the_default_compute_budget() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, asset) = listed_pig(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), asset, collection).on(longest_terms(NOW));
    assert!(create.accounts.creator_entry.is_some());
    let shortest = Create::new(creator.pubkey(), asset, collection).on(RaffleTerms {
        rules_uri: "u".into(),
        title: "t".into(),
        description: String::new(),
        ..terms(NOW)
    });
    let [limit, price] = priority_fee(200_000, 1_000);

    // As a creator sends it: the creator pays the fee.
    let size = |instructions: &[Instruction]| {
        let message = Message::new_with_blockhash(
            instructions,
            Some(&creator.pubkey()),
            &test.svm.latest_blockhash(),
        );
        wire_size(&message)
    };
    let (least, data) = (
        shortest.instruction().data.len(),
        create.instruction().data.len(),
    );
    let bytes = size(&[create.instruction()]);
    let with_a_priority_fee = size(&[limit.clone(), price.clone(), create.instruction()]);
    let sent = test.send(&[limit, price, create.instruction()], &[&creator]);

    // The figures docs/instructions.md gives.
    assert_eq!(
        (least, data, bytes, with_a_priority_fee),
        (72, 330, 832, 884)
    );
    for figure in [
        format!("`create_core_raffle`'s data is {least} to {data} bytes"),
        format!(
            "is {bytes} bytes of the {} a transaction has, and {with_a_priority_fee} with a \
             priority fee",
            grouped(MAX_TRANSACTION_BYTES)
        ),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
    assert_eq!(create.raffle(&test), Some(create.expected(&test)));
    // mpl-core of a later deploy may cost more than the one among the
    // fixtures, so the bar is half of the budget.
    let units = sent.meta.compute_units_consumed;
    assert!(units < 100_000, "{units}");
}
