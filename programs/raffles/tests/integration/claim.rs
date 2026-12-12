//! `claim_entries` (docs/instructions.md): when a raffle takes a claim, how a
//! claim's batch of NFTs is read, what makes a Token Metadata NFT or a Core
//! asset a Piggy that its wallet holds, what entering one writes, each way a
//! claim fails, and the event it emits.
//!
//! An NFT that a claim proves is entered (PIG-144): it gets its receipt, and
//! is an entry of the wallet's position, which the raffle's cap limits. The
//! claim that completes a wallet's Full Gang set adds the raffle's bonus,
//! once, and a wallet at its cap still completes it (PIG-145).
//!
//! mpl-core is the mainnet program among the fixtures. Where a test says what
//! mpl-core does, it holds for that deploy, and a refreshed fixture runs it
//! again.

use {
    crate::{
        create::{allowlist, partner, priority_fee, rent, stored, DAY, NONCE, NOW},
        create_core::{
            first_plugin_type_of_asset, oracle, refused_by_mpl_core, retype_plugin,
            INVALID_AUTHORITY, NO_APPROVALS,
        },
        harness::{
            claim_entries, create_raffle, create_raffle_accounts, custom_error, decode_event,
            dumped_account, failed_account, failed_program, fixture_account, grouped,
            mainnet_rules, piggy_rules, settings, terms, update_config, wire_size, Nft, Sent, Test,
            CLAIM_ACCOUNTS, GIRL_GANG, MAX_TRANSACTION_BYTES, PIGGY_GANG, SOL_GANG, UNITS_PER_TRY,
        },
        metaplex::{
            approve, burn_nft, cloned_asset, cloned_piggy, core_add_collection_plugin,
            core_add_plugin, core_approve_plugin_authority, core_asset_at, core_burn,
            core_collection, core_collection_asset, core_collection_asset_with,
            core_collection_with, core_owner, core_revoke_plugin_authority, core_transfer,
            core_update_plugin, create_associated_token_account, delegated, freeze_delegated, give,
            hand_update_authority, mainnet_pig, mainnet_piggy, metadata, other_token_account,
            piggy, piggy_with, plugin, print_edition_under, programmable_nft, revoke, royalties,
            set_token_standard, thaw_delegated, token, update_token_standard, Piggy,
        },
        squads::Vault,
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::{
            instruction::{error::InstructionError, AccountMeta, Instruction},
            system_program,
        },
        AccountSerialize, InstructionData,
    },
    anchor_spl::{
        associated_token::get_associated_token_address,
        metadata::mpl_token_metadata::{
            self,
            accounts::{MasterEdition, Metadata},
            instructions::VerifyCreatorV1Builder,
            types::TokenStandard,
        },
        token::spl_token,
    },
    litesvm::types::FailedTransactionMetadata,
    mpl_core::{
        instructions::{CreateCollectionV2Builder, CreateV2Builder, UpdateV2Builder},
        types::{
            Attribute, Attributes, BurnDelegate, FreezeDelegate, PermanentBurnDelegate,
            PermanentFreezeDelegate, PermanentFreezeExecute, PermanentTransferDelegate, Plugin,
            PluginAuthority, PluginAuthorityPair, PluginType, RuleSet, TransferDelegate,
            UpdateAuthority, UpdateDelegate,
        },
        AuthorityType,
    },
    raffles::{
        constants::{FULL_GANG, MAX_ENTRY_CAP, MAX_ENTRY_RANGES},
        error::RaffleError,
        events::EntriesClaimed,
        state::{
            ConfigSettings, ConfigUpdate, EntryPosition, EntryRange, EntryReceipt, MembershipRule,
            PrizeKind, Raffle, RaffleState, RaffleTerms,
        },
    },
    raffles_client::{pda, EVENT_TAG},
    solana_account::Account,
    solana_keypair::Keypair,
    solana_message::Message,
    solana_signer::Signer,
    solana_transaction::TransactionError,
};

// The fuzz test of a claim's batch, which builds on the helpers here.
mod fuzz;

const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");
const ACCOUNT_MODEL: &str = include_str!("../../../../docs/account-model.md");

/// The Full Gang bonus of the harness's settings, which the spec decides
/// (D2): what every raffle here adds for the set, unless a test gives its
/// config another.
const BONUS: u8 = 3;

/// `event`, of a claim that entered its NFTs each for an entry, as the claim
/// that completes its wallet's Full Gang set has it: `bonus` entries more at
/// the end of its range, and the position's flag set.
fn with_the_bonus(event: EntriesClaimed, bonus: u8) -> EntriesClaimed {
    EntriesClaimed {
        range: EntryRange {
            start: event.range.start,
            count: event.range.count + bonus,
        },
        bonus_entries: bonus,
        bonus_awarded: true,
        total_entries: event.total_entries + u32::from(bonus),
        ..event
    }
}

/// `event`, as a claim after that one has it: the flag stays set, and no
/// claim adds the bonus again.
fn after_the_bonus(event: EntriesClaimed) -> EntriesClaimed {
    EntriesClaimed {
        bonus_awarded: true,
        ..event
    }
}

/// A raffle that `authority`, the config's, creates at the cluster's time: a
/// week long, with a token of its own for a prize, and the config's cap.
/// Returns its address.
fn raffle(test: &mut Test, authority: &Keypair, nonce: u64) -> Pubkey {
    let terms = terms(test.now());
    raffle_on(test, authority, nonce, &terms)
}

/// `raffle`, on `terms`: with a cap of its creator's, for one.
fn raffle_on(test: &mut Test, authority: &Keypair, nonce: u64, terms: &RaffleTerms) -> Pubkey {
    let prize = token(test, 6);
    give(test, prize, authority.pubkey(), 1_000);
    allowlist(test, authority, PrizeKind::Mint, prize);
    raffle_by(test, authority, nonce, prize, terms)
}

/// A raffle that `creator` creates with `nonce` on `terms`: the config's
/// authority, or a wallet of the Creator Registry. Its prize is 100 of
/// `prize`, a token that the allowlist lists by its mint and that the creator
/// holds.
fn raffle_by(
    test: &mut Test,
    creator: &Keypair,
    nonce: u64,
    prize: Pubkey,
    terms: &RaffleTerms,
) -> Pubkey {
    let accounts = create_raffle_accounts(creator.pubkey(), nonce, prize, PrizeKind::Mint, prize);
    test.send(&[create_raffle(&accounts, nonce, 100, terms)], &[creator]);
    accounts.raffle
}

/// The account at `address` as the program stores it: who owns it, what it
/// holds and its lamports. `None` while nothing is there.
fn stored_at(test: &Test, address: &Pubkey) -> Option<(Pubkey, Vec<u8>, u64)> {
    test.svm
        .get_account(address)
        .map(|account| (account.owner, account.data, account.lamports))
}

/// A position's ranges as the account holds them: `ranges`, then the ones
/// that aren't in use, which are zero.
fn padded(ranges: &[EntryRange]) -> [EntryRange; MAX_ENTRY_RANGES] {
    let mut all = [EntryRange::default(); MAX_ENTRY_RANGES];
    all[..ranges.len()].copy_from_slice(ranges);
    all
}

/// The failure of a claim that mustn't go through.
fn fail(
    test: &mut Test,
    instructions: &[Instruction],
    signers: &[&Keypair],
) -> Box<FailedTransactionMetadata> {
    match test.try_send(instructions, signers) {
        Ok(sent) => panic!("the claim went through:\n{}", sent.meta.pretty_logs()),
        Err(failed) => failed,
    }
}

/// `fail` for a claim that the program's handler refuses: with an error of
/// the program's own, or with Anchor's for a claim that is short of an NFT's
/// account. Neither names an account. The number of the error.
fn refused(test: &mut Test, instruction: Instruction, signer: &Keypair) -> u32 {
    let failed = fail(test, &[instruction], &[signer]);
    let logs = failed.meta.pretty_logs();
    assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
    assert_eq!(failed_account(&failed), None, "{logs}");
    custom_error(&failed)
}

/// `fail` for a claim whose error names one of the instruction's own
/// accounts, which has to be `account`: Anchor's, for an account that isn't
/// what its place asks for. The number alone could be about another account.
fn refused_at(test: &mut Test, instruction: Instruction, signer: &Keypair, account: &str) -> u32 {
    let failed = fail(test, &[instruction], &[signer]);
    let logs = failed.meta.pretty_logs();
    assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
    assert_eq!(failed_account(&failed).as_deref(), Some(account), "{logs}");
    custom_error(&failed)
}

/// A claim by `wallet` in `raffle` with `nfts`, where a test asks whether it
/// goes through: `Ok`, or the number of the error it fails with. The error
/// has to be the program's own, since other programs number theirs from the
/// same 6000.
fn try_claim(test: &mut Test, wallet: &Keypair, raffle: Pubkey, nfts: &[Nft]) -> Result<(), u32> {
    test.try_send(&[claim_entries(wallet.pubkey(), raffle, nfts)], &[wallet])
        .map(|_| ())
        .map_err(|failed| {
            let logs = failed.meta.pretty_logs();
            assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
            custom_error(&failed)
        })
}

/// Rewrites the account at `address` in place.
fn edit(test: &mut Test, address: &Pubkey, edit: impl FnOnce(&mut Account)) {
    let mut account = test.svm.get_account(address).unwrap();
    edit(&mut account);
    test.svm.set_account(*address, account).unwrap();
}

/// What a look-alike has that no Piggy of SOL Gang's rule has (holder-proof
/// §7). What it leaves out is as a Piggy has it.
#[derive(Default)]
struct LookAlike<'a> {
    /// Another symbol than `PSG`.
    symbol: Option<&'a str>,
    /// Another first creator than the rule's.
    creator: Option<&'a Keypair>,
    /// The first creator hasn't signed for it.
    unverified: bool,
    /// Another update authority than the rule's.
    update_authority: Option<&'a Keypair>,
}

/// A live raffle whose rules a test can make Piggies for, and a wallet that
/// holds them.
struct Claims {
    test: Test,
    /// The config's authority, which created the raffle.
    deployer: Keypair,
    /// The rules' creator. Its signature is what makes an NFT a Piggy, as
    /// that of `Pigv3g…` does on mainnet. The rules' update authority is the
    /// payer.
    creator: Keypair,
    /// The Core collection of the third rule.
    collection: Pubkey,
    /// Created at `NOW`, with `NONCE`.
    raffle: Pubkey,
    /// Holds the Piggies, and claims with them.
    wallet: Keypair,
}

impl Claims {
    fn new() -> Self {
        Self::of(core_collection)
    }

    /// `new`, with the collection that `collection` makes as the one of the
    /// third rule: Piggy Gang's has its royalties and no other plugin.
    fn of(collection: impl FnOnce(&mut Test) -> Pubkey) -> Self {
        let mut test = Test::new();
        let creator = Keypair::new();
        let collection = collection(&mut test);
        test.init_config(ConfigSettings {
            membership_rules: piggy_rules(creator.pubkey(), test.payer.pubkey(), collection),
            ..settings(0)
        });
        test.set_time(NOW);
        let deployer = test.deployer.insecure_clone();
        let raffle = raffle(&mut test, &deployer, NONCE);
        let wallet = test.stranger();
        Self {
            test,
            deployer,
            creator,
            collection,
            raffle,
            wallet,
        }
    }

    /// A Piggy of the rule at `rule_index` that the wallet holds: SOL Gang's
    /// or Girl Gang's.
    fn piggy(&mut self, rule_index: u8) -> Nft {
        let symbol = match rule_index {
            SOL_GANG => "PSG",
            GIRL_GANG => "PGG",
            other => panic!("rule {other} isn't a Token Metadata rule"),
        };
        let holder = self.wallet.pubkey();
        let mint = piggy(&mut self.test, &self.creator, symbol, holder);
        Nft::token(rule_index, &holder, &mint)
    }

    /// A pig of the third rule's collection that the wallet owns: a Core
    /// asset without a plugin of its own, as every pig of Piggy Gang's is
    /// (prize escrow §3).
    fn pig(&mut self) -> Nft {
        let holder = self.wallet.pubkey();
        let asset = core_collection_asset(&mut self.test, self.collection, holder);
        Nft::asset(PIGGY_GANG, &asset)
    }

    /// A pig of the wallet's that mpl-core created with `plugins` of its
    /// own.
    fn pig_with(&mut self, plugins: Vec<PluginAuthorityPair>) -> Nft {
        let holder = self.wallet.pubkey();
        let asset = core_collection_asset_with(
            &mut self.test,
            self.collection,
            holder,
            plugins,
            Vec::new(),
        );
        Nft::asset(PIGGY_GANG, &asset)
    }

    /// An NFT of the wallet's, claimed under SOL Gang's rule: a Piggy of
    /// that rule but for what `look_alike` says.
    fn look_alike(&mut self, look_alike: LookAlike) -> Nft {
        let payer = self.test.payer.insecure_clone();
        let holder = self.wallet.pubkey();
        let mint = piggy_with(
            &mut self.test,
            Piggy {
                symbol: look_alike.symbol.unwrap_or("PSG"),
                creator: look_alike.creator.unwrap_or(&self.creator),
                verified: !look_alike.unverified,
                update_authority: look_alike.update_authority.unwrap_or(&payer),
                owner: holder,
                print_supply: 0,
            },
        );
        Nft::token(SOL_GANG, &holder, &mint)
    }

    /// The wallet's claim with `nfts`.
    fn instruction(&self, nfts: &[Nft]) -> Instruction {
        claim_entries(self.wallet.pubkey(), self.raffle, nfts)
    }

    fn claim(&mut self, nfts: &[Nft]) -> Sent {
        let (instruction, wallet) = (self.instruction(nfts), self.wallet.insecure_clone());
        self.test.send(&[instruction], &[&wallet])
    }

    /// The error with which the handler refuses the wallet's claim with
    /// `nfts`.
    fn refused(&mut self, nfts: &[Nft]) -> u32 {
        let (instruction, wallet) = (self.instruction(nfts), self.wallet.insecure_clone());
        refused(&mut self.test, instruction, &wallet)
    }

    /// Another wallet, which holds no NFT yet.
    fn holder(&mut self) -> Keypair {
        self.test.stranger()
    }

    /// A Piggy of the rule at `rule_index` that `holder` holds.
    fn piggy_of(&mut self, rule_index: u8, holder: &Pubkey) -> Nft {
        let symbol = match rule_index {
            SOL_GANG => "PSG",
            GIRL_GANG => "PGG",
            other => panic!("rule {other} isn't a Token Metadata rule"),
        };
        let mint = piggy(&mut self.test, &self.creator, symbol, *holder);
        Nft::token(rule_index, holder, &mint)
    }

    /// A pig of the third rule's collection that `holder` owns.
    fn pig_of(&mut self, holder: &Pubkey) -> Nft {
        let asset = core_collection_asset(&mut self.test, self.collection, *holder);
        Nft::asset(PIGGY_GANG, &asset)
    }

    /// `count` pigs of the wallet's: a claim of ten Core assets fits a
    /// transaction where one of ten Token Metadata NFTs doesn't.
    fn pigs(&mut self, count: usize) -> Vec<Nft> {
        (0..count).map(|_| self.pig()).collect()
    }

    /// `holder`'s claim with `nfts`, in the raffle.
    fn claim_by(&mut self, holder: &Keypair, nfts: &[Nft]) -> Sent {
        let claim = claim_entries(holder.pubkey(), self.raffle, nfts);
        self.test.send(&[claim], &[holder])
    }

    /// The error with which the handler refuses `holder`'s claim with
    /// `nfts`.
    fn refused_by(&mut self, holder: &Keypair, nfts: &[Nft]) -> u32 {
        let claim = claim_entries(holder.pubkey(), self.raffle, nfts);
        refused(&mut self.test, claim, holder)
    }

    /// Another raffle of the deployer's, with `nonce`, under the same rules:
    /// an NFT enters each raffle on its own (spec E-E11).
    fn another_raffle(&mut self, nonce: u64) -> Pubkey {
        let deployer = self.deployer.insecure_clone();
        raffle(&mut self.test, &deployer, nonce)
    }

    /// The raffle as the program stores it.
    fn stored_raffle(&self) -> Raffle {
        self.test.raffle(&self.raffle).unwrap()
    }

    /// The raffle's two counts: its entries, and its open entry accounts.
    fn counts(&self) -> (u32, u32) {
        let raffle = self.stored_raffle();
        (raffle.total_entries, raffle.open_entry_accounts)
    }

    /// The position of `wallet` in the raffle, or `None` while it has none.
    fn position_of(&self, wallet: &Pubkey) -> Option<EntryPosition> {
        self.test.entry_position(&self.raffle, wallet)
    }

    /// The wallet's position in the raffle.
    fn position(&self) -> Option<EntryPosition> {
        self.position_of(&self.wallet.pubkey())
    }

    /// The receipt of `nft` in the raffle, or `None` while it has none.
    fn receipt(&self, nft: &Nft) -> Option<EntryReceipt> {
        self.test.entry_receipt(&self.raffle, &nft.mint)
    }

    /// Whether nothing is at the address of the wallet's position, nor at
    /// the receipt's of any of `nfts`: no account, and no lamports.
    fn nothing_at(&self, wallet: &Pubkey, nfts: &[Nft]) -> bool {
        let (position, _) = pda::entry_position(&self.raffle, wallet);
        let receipts = nfts
            .iter()
            .map(|nft| pda::entry_receipt(&self.raffle, &nft.mint).0);
        std::iter::once(position)
            .chain(receipts)
            .all(|address| self.test.svm.get_account(&address).is_none())
    }

    /// The event of a claim by the wallet that entered `nfts`, each for an
    /// entry: the range they are, from `start`, and what the wallet's
    /// position and the raffle hold after it. It is of a claim before the
    /// one that completes the Full Gang set: `with_the_bonus` and
    /// `after_the_bonus` make it that one's, or a later one's.
    fn entered(
        &self,
        start: u32,
        nfts: &[Nft],
        entries_claimed: u8,
        collections_seen: u8,
    ) -> EntriesClaimed {
        let count = u8::try_from(nfts.len()).unwrap();
        EntriesClaimed {
            raffle: self.raffle,
            wallet: self.wallet.pubkey(),
            range: EntryRange { start, count },
            bonus_entries: 0,
            entries_claimed,
            collections_seen,
            bonus_awarded: false,
            total_entries: start + u32::from(count),
            nfts: nfts.iter().map(|nft| nft.mint).collect(),
        }
    }

    /// The wallet buys `nft` from `seller`, which holds it: a Token Metadata
    /// NFT moves into the wallet's token account, and a Core asset gets the
    /// wallet as its owner. The NFT as the wallet then claims with it.
    fn buy(&mut self, seller: &Keypair, nft: &Nft) -> Nft {
        let buyer = self.wallet.pubkey();
        if nft.accounts.len() == 1 {
            let sell = core_transfer(
                &self.test,
                nft.mint,
                self.collection,
                seller.pubkey(),
                buyer,
            );
            self.test.send(&[sell], &[seller]);
            assert_eq!(core_owner(&self.test, &nft.mint), buyer);
            return nft.clone();
        }
        let bought = Nft::token(nft.rule_index, &buyer, &nft.mint);
        let create = create_associated_token_account(&self.test, &nft.mint, &buyer);
        let sell = spl_token::instruction::transfer_checked(
            &spl_token::ID,
            &nft.accounts[0],
            &nft.mint,
            &bought.accounts[0],
            &seller.pubkey(),
            &[],
            1,
            0,
        )
        .unwrap();
        self.test.send(&[create, sell], &[seller]);
        assert_eq!(self.test.tokens(&bought.accounts[0]), 1);
        bought
    }

    /// The wallet moves its NFT `mint` to the token account at `to`.
    fn move_nft(&mut self, mint: Pubkey, to: Pubkey) {
        let wallet = self.wallet.insecure_clone();
        let transfer = spl_token::instruction::transfer_checked(
            &spl_token::ID,
            &get_associated_token_address(&wallet.pubkey(), &mint),
            &mint,
            &to,
            &wallet.pubkey(),
            &[],
            1,
            0,
        )
        .unwrap();
        self.test.send(&[transfer], &[&wallet]);
    }

    fn pause(&mut self, paused: bool) {
        let deployer = self.deployer.insecure_clone();
        let update = ConfigUpdate {
            paused: Some(paused),
            ..ConfigUpdate::default()
        };
        self.test
            .send(&[update_config(deployer.pubkey(), update)], &[&deployer]);
    }
}

// What a claim does.

/// The bytes of an account of the program's that holds `account`.
fn bytes_of(account: &impl AccountSerialize) -> Vec<u8> {
    let mut data = Vec::new();
    account.try_serialize(&mut data).unwrap();
    data
}

/// A claim enters each NFT it proves (PIG-144). Each gets its receipt, at
/// the address of the raffle and the NFT, and is one entry: together they
/// are the range that the wallet's position gains, which starts where the
/// raffle's entries ended. The raffle counts the entries, and the accounts
/// that a close has to find again. The wallet pays the rent of all of it,
/// and the event says what the accounts then hold.
#[test]
fn a_claim_enters_its_nfts() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let nfts = [claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG)];
    let created = claims.stored_raffle();
    assert_eq!((created.total_entries, created.open_entry_accounts), (0, 0));
    let lamports_before = claims.test.lamports(&wallet);
    // What a claim reads of its NFTs: each one's token account and metadata.
    let read: Vec<Pubkey> = nfts.iter().flat_map(|nft| nft.accounts.clone()).collect();
    let as_read = |claims: &Claims| -> Vec<Option<Account>> {
        read.iter()
            .map(|address| claims.test.svm.get_account(address))
            .collect()
    };
    let nfts_before = as_read(&claims);
    assert!(claims.nothing_at(&wallet, &nfts));

    let sent = claims.claim(&nfts);

    // One event, right under the instruction a wallet sent.
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        EntriesClaimed {
            raffle: claims.raffle,
            wallet,
            range: EntryRange { start: 0, count: 2 },
            bonus_entries: 0,
            entries_claimed: 2,
            collections_seen: 0b011,
            bonus_awarded: false,
            total_entries: 2,
            nfts: vec![nfts[0].mint, nfts[1].mint],
        }
    );

    // The wallet's position: its two entries, the collections they are of,
    // and the one range they make.
    let (position_address, bump) = pda::entry_position(&claims.raffle, &wallet);
    let position = EntryPosition {
        bump,
        raffle: claims.raffle,
        wallet,
        entries_claimed: 2,
        collections_seen: 0b011,
        bonus_awarded: false,
        range_count: 1,
        ranges: padded(&[EntryRange { start: 0, count: 2 }]),
    };
    let position_rent = rent(&claims.test, EntryPosition::SPACE);
    assert_eq!(claims.position(), Some(position.clone()));
    assert_eq!(bytes_of(&position).len(), EntryPosition::SPACE);
    assert_eq!(
        stored_at(&claims.test, &position_address),
        Some((raffles::ID, bytes_of(&position), position_rent))
    );

    // Each NFT's receipt: the raffle, the wallet that entered it, and the
    // NFT, which is the mint that its token account names.
    let receipt_rent = rent(&claims.test, EntryReceipt::SPACE);
    for nft in &nfts {
        let (address, bump) = pda::entry_receipt(&claims.raffle, &nft.mint);
        let receipt = EntryReceipt {
            bump,
            raffle: claims.raffle,
            wallet,
            nft: nft.mint,
        };
        assert_eq!(claims.receipt(nft), Some(receipt.clone()));
        assert_eq!(bytes_of(&receipt).len(), EntryReceipt::SPACE);
        assert_eq!(
            stored_at(&claims.test, &address),
            Some((raffles::ID, bytes_of(&receipt), receipt_rent))
        );
    }

    // The raffle counts two entries and three accounts, and nothing else
    // about it moved, byte for byte.
    let counted = Raffle {
        total_entries: 2,
        open_entry_accounts: 3,
        ..created
    };
    assert_eq!(claims.stored_raffle(), counted);
    assert_eq!(
        claims.test.svm.get_account(&claims.raffle).unwrap().data,
        stored(&counted)
    );
    // The wallet paid the rent of the three accounts, and nothing else: the
    // payer paid the fee.
    assert_eq!(
        lamports_before - claims.test.lamports(&wallet),
        position_rent + 2 * receipt_rent
    );
    // The NFTs are as they were: a claim reads them.
    assert_eq!(as_read(&claims), nfts_before);
}

/// A wallet that claims in several transactions gains a range with each,
/// and other wallets claim in between: its ranges aren't one run (spec R4).
/// The ranges of all positions never overlap and leave no gap. Every index
/// below the raffle's `total_entries` is in exactly one position's ranges,
/// which is how the draw finds the winner, and no position holds the index
/// after the last. The entries of a Full Gang bonus are indexes like any
/// other: the range of the claim that completes the set is that much longer,
/// and the next wallet's range starts behind it.
#[test]
fn claims_across_transactions_gain_ranges_that_never_overlap() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let other = claims.holder();
    let their = |event: EntriesClaimed| EntriesClaimed {
        wallet: other.pubkey(),
        ..event
    };
    let (position_rent, receipt_rent) = (
        rent(&claims.test, EntryPosition::SPACE),
        rent(&claims.test, EntryReceipt::SPACE),
    );
    let lamports_before = claims.test.lamports(&wallet);

    // The wallet enters two, the other three, the wallet one, the other two,
    // and the wallet three.
    let first = [claims.piggy(SOL_GANG), claims.pig()];
    let sent = claims.claim(&first);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(0, &first, 2, 0b101)
    );
    let paid_for_the_first = lamports_before - claims.test.lamports(&wallet);
    assert_eq!(paid_for_the_first, position_rent + 2 * receipt_rent);

    let theirs = [
        claims.piggy_of(GIRL_GANG, &other.pubkey()),
        claims.pig_of(&other.pubkey()),
        claims.piggy_of(GIRL_GANG, &other.pubkey()),
    ];
    let sent = claims.claim_by(&other, &theirs);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        their(claims.entered(2, &theirs, 3, 0b110))
    );

    // The wallet's third collection: its one entry, and the bonus behind it.
    let second = [claims.piggy(GIRL_GANG)];
    let sent = claims.claim(&second);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        with_the_bonus(claims.entered(5, &second, 3, FULL_GANG), BONUS)
    );
    // The position was there: the second claim cost its one receipt.
    assert_eq!(
        lamports_before - claims.test.lamports(&wallet),
        paid_for_the_first + receipt_rent
    );

    // The other's range starts behind the bonus.
    let more_of_theirs = [
        claims.pig_of(&other.pubkey()),
        claims.pig_of(&other.pubkey()),
    ];
    let sent = claims.claim_by(&other, &more_of_theirs);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        their(claims.entered(9, &more_of_theirs, 5, 0b110))
    );

    let third = claims.pigs(3);
    let sent = claims.claim(&third);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        after_the_bonus(claims.entered(11, &third, 6, FULL_GANG))
    );

    // Each position has its ranges in claim order, with the first index of
    // each and how many follow it.
    let range = |start, count| EntryRange { start, count };
    let (ours, theirs) = (
        claims.position().unwrap(),
        claims.position_of(&other.pubkey()).unwrap(),
    );
    assert_eq!(
        ours.ranges(),
        [range(0, 2), range(5, 1 + BONUS), range(11, 3)]
    );
    assert_eq!(theirs.ranges(), [range(2, 3), range(9, 2)]);
    assert_eq!((ours.entries_claimed, theirs.entries_claimed), (6, 5));
    assert_eq!((ours.bonus_awarded, theirs.bonus_awarded), (true, false));
    assert_eq!((ours.wallet, theirs.wallet), (wallet, other.pubkey()));
    // Fourteen entries, the bonus among them, and thirteen accounts: two
    // positions and a receipt for each NFT.
    assert_eq!(claims.counts(), (14, 13));

    // The boundaries: every index has one holder, and the first that isn't
    // handed out has none.
    for index in 0..14 {
        let ours_holds = [0, 1, 5, 6, 7, 8, 11, 12, 13].contains(&index);
        assert_eq!(ours.holds_entry(index), ours_holds, "{index}");
        assert_eq!(theirs.holds_entry(index), !ours_holds, "{index}");
    }
    for index in [14, 15, u32::MAX] {
        assert!(!ours.holds_entry(index) && !theirs.holds_entry(index));
    }
}

/// A wallet holds an NFT in any token account of its own, not only in the
/// associated one. The claim takes the account it is given, and the receipt
/// is the mint's whichever account held the token.
#[test]
fn an_nft_counts_in_any_token_account_of_the_wallets() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let nft = claims.piggy(SOL_GANG);
    let elsewhere = other_token_account(&mut claims.test, nft.mint, wallet);
    claims.move_nft(nft.mint, elsewhere);
    let moved = Nft {
        accounts: vec![elsewhere, nft.accounts[1]],
        ..nft.clone()
    };

    claims.claim(std::slice::from_ref(&moved));
    assert_eq!(claims.receipt(&nft).unwrap().nft, nft.mint);
    // The associated account is still the wallet's, and empty.
    assert_eq!(claims.test.tokens(&nft.accounts[0]), 0);
    assert_eq!(claims.refused(&[nft]), u32::from(RaffleError::NftNotHeld));
}

/// Two claims in one transaction are two claims. The second finds the
/// position that the first opened, and its range follows the first's. An NFT
/// that both name is entered by the first, which fails the second, and the
/// transaction with it.
#[test]
fn two_claims_in_one_transaction_are_two_claims() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let pigs = claims.pigs(3);

    let twice = [
        claims.instruction(&pigs[2..]),
        claims.instruction(&pigs[2..]),
    ];
    let failed = fail(&mut claims.test, &twice, &[&wallet]);
    assert_eq!(
        failed.err,
        TransactionError::InstructionError(
            1,
            InstructionError::Custom(RaffleError::NftAlreadyEntered.into())
        ),
        "{}",
        failed.meta.pretty_logs()
    );
    assert!(claims.nothing_at(&wallet.pubkey(), &pigs));

    let both = [
        claims.instruction(&pigs[..1]),
        claims.instruction(&pigs[1..2]),
    ];
    let sent = claims.test.send(&both, &[&wallet]);

    // An event each, in the order the claims ran.
    let events = sent.events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        decode_event::<EntriesClaimed>(&events[0].data),
        claims.entered(0, &pigs[..1], 1, 0b100)
    );
    assert_eq!(
        decode_event::<EntriesClaimed>(&events[1].data),
        claims.entered(1, &pigs[1..2], 2, 0b100)
    );
    assert_eq!(
        claims.position().unwrap().ranges(),
        [
            EntryRange { start: 0, count: 1 },
            EntryRange { start: 1, count: 1 }
        ]
    );
    // One position, and two receipts.
    assert_eq!(claims.counts(), (2, 3));
}

/// A Squads vault enters like a wallet. The vault holds the NFT, signs the
/// claim inside its vault transaction, and pays the rent from its own
/// balance: the position and the receipt name the vault, which is where
/// their rent returns to. The claim is then an inner instruction, and its
/// event one level further down (docs/events.md, section 1).
#[test]
fn a_squads_vault_enters_with_the_nfts_it_holds() {
    let mut claims = Claims::new();
    let vault = Vault::new(&mut claims.test);
    let pig = claims.pig_of(&vault.address);
    let rents = rent(&claims.test, EntryPosition::SPACE) + rent(&claims.test, EntryReceipt::SPACE);
    let before = claims.test.lamports(&vault.address);
    let claim = claim_entries(vault.address, claims.raffle, std::slice::from_ref(&pig));

    let sent = vault.run(&mut claims.test, claim.clone());

    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 3);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        EntriesClaimed {
            wallet: vault.address,
            ..claims.entered(0, std::slice::from_ref(&pig), 1, 0b100)
        }
    );
    let position = claims.position_of(&vault.address).unwrap();
    assert_eq!(
        (position.wallet, position.entries_claimed),
        (vault.address, 1)
    );
    assert_eq!(claims.receipt(&pig).unwrap().wallet, vault.address);
    // The vault paid the two rents, and nothing else: the members' payer
    // paid for the vault transaction.
    assert_eq!(before - claims.test.lamports(&vault.address), rents);

    // And once, like any wallet.
    assert_eq!(
        vault.run_err(&mut claims.test, claim),
        u32::from(RaffleError::NftAlreadyEntered)
    );
    assert_eq!(claims.counts(), (1, 2));
}

// An NFT enters once.

/// Spec E-E3 and E-E9: an NFT enters a raffle once. Its receipt is the mark,
/// at the one address that the raffle and the NFT have, so a claim that
/// brings an NFT with a receipt fails, whoever holds the NFT by then. A
/// wallet doesn't enter its own NFT twice, in one claim or in two. Selling a
/// Piggy after entering it gives its buyer no entry in that raffle, and of
/// two claims that race for one NFT the second fails, with an error of its
/// own: the app's cue to recheck the batch (spec E-I1).
#[test]
fn an_nft_enters_a_raffle_once() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let buyer = claims.holder();
    let already = u32::from(RaffleError::NftAlreadyEntered);
    let (piggy, pig) = (claims.piggy(SOL_GANG), claims.pig());
    let fresh = claims.piggy(GIRL_GANG);

    claims.claim(&[piggy.clone(), pig.clone()]);
    let entered = (claims.counts(), claims.position());
    assert_eq!(entered.0, (2, 3));

    // The same wallet again: each alone, both, and next to an NFT that
    // isn't entered, before it and after it.
    for again in [
        vec![piggy.clone()],
        vec![pig.clone()],
        vec![pig.clone(), piggy.clone()],
        vec![fresh.clone(), piggy.clone()],
        vec![pig.clone(), fresh.clone()],
    ] {
        assert_eq!(claims.refused(&again), already, "{again:?}");
    }
    // An NFT twice in one claim: the second finds the receipt that the
    // first has just been given. Nothing of the claim stands.
    for twice in [claims.piggy(SOL_GANG), claims.pig()] {
        assert_eq!(claims.refused(&[twice.clone(), twice.clone()]), already);
        assert_eq!(claims.receipt(&twice), None);
    }
    assert_eq!(claims.receipt(&fresh), None);

    // Both are sold. The buyer holds them, and proves it.
    let create = create_associated_token_account(&claims.test, &piggy.mint, &buyer.pubkey());
    claims.test.send(&[create], &[]);
    claims.move_nft(
        piggy.mint,
        get_associated_token_address(&buyer.pubkey(), &piggy.mint),
    );
    let sell = core_transfer(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        buyer.pubkey(),
    );
    claims.test.send(&[sell], &[&wallet]);
    let bought = [
        Nft::token(SOL_GANG, &buyer.pubkey(), &piggy.mint),
        pig.clone(),
    ];
    assert_eq!(claims.test.tokens(&bought[0].accounts[0]), 1);
    assert_eq!(core_owner(&claims.test, &pig.mint), buyer.pubkey());

    for nft in &bought {
        assert_eq!(
            claims.refused_by(&buyer, std::slice::from_ref(nft)),
            already
        );
    }
    assert_eq!(claims.refused_by(&buyer, &bought), already);
    // The receipts are what keeps them out, and nothing about the buyer: in
    // another raffle it enters both (spec E-E11).
    let next = claims.another_raffle(NONCE + 1);
    assert_eq!(try_claim(&mut claims.test, &buyer, next, &bought), Ok(()));

    // The first raffle is as the seller's claim left it. Its entries stand,
    // in the name of the wallet that entered them (spec E-E8), and the buyer
    // has nothing there.
    assert_eq!((claims.counts(), claims.position()), entered);
    for nft in [&piggy, &pig] {
        assert_eq!(claims.receipt(nft).unwrap().wallet, wallet.pubkey());
    }
    assert!(claims.nothing_at(&buyer.pubkey(), &[]));
    // The seller no longer holds them: that is what its claim would fail
    // on now, before the receipt is looked at.
    assert_eq!(claims.refused(&[pig]), u32::from(RaffleError::NftNotHeld));
}

/// Spec E-E11: receipts are a raffle's own, and so are positions. A wallet
/// enters the same NFTs in every raffle that is live, each time for a
/// receipt and a position at that raffle's addresses, and against that
/// raffle's cap.
#[test]
fn the_same_nfts_enter_every_raffle_on_their_own() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let nfts = [claims.piggy(SOL_GANG), claims.pig()];
    let raffles = [
        claims.raffle,
        claims.another_raffle(NONCE + 1),
        claims.another_raffle(NONCE + 2),
    ];

    for raffle in raffles {
        assert_eq!(try_claim(&mut claims.test, &wallet, raffle, &nfts), Ok(()));
    }

    let mut addresses = Vec::new();
    for raffle in raffles {
        let position = claims
            .test
            .entry_position(&raffle, &wallet.pubkey())
            .unwrap();
        assert_eq!((position.raffle, position.entries_claimed), (raffle, 2));
        assert_eq!(position.ranges(), [EntryRange { start: 0, count: 2 }]);
        addresses.push(pda::entry_position(&raffle, &wallet.pubkey()).0);
        for nft in &nfts {
            let receipt = claims.test.entry_receipt(&raffle, &nft.mint).unwrap();
            assert_eq!((receipt.raffle, receipt.nft), (raffle, nft.mint));
            addresses.push(pda::entry_receipt(&raffle, &nft.mint).0);
        }
        let stored = claims.test.raffle(&raffle).unwrap();
        assert_eq!((stored.total_entries, stored.open_entry_accounts), (2, 3));
    }
    // Nine accounts at nine addresses.
    addresses.sort_unstable();
    addresses.dedup();
    assert_eq!(addresses.len(), 9);
    // And in each of them once.
    for raffle in raffles {
        assert_eq!(
            try_claim(&mut claims.test, &wallet, raffle, &nfts[..1]),
            Err(u32::from(RaffleError::NftAlreadyEntered))
        );
    }
}

/// Spec E-E10: a pig that is entered, burned and minted again as a Core
/// asset, as the migration to Piggy Gang does, enters the same raffle a
/// second time. The re-skin is another NFT, with a receipt of its own, and
/// the burned pig's receipt and entry stand: nothing on the chain ties the
/// two together. The spec accepts that, since the cap bounds it: in a GM
/// raffle, whose cap is one, the re-skin enters nothing.
#[test]
fn a_migrated_pig_enters_again_within_the_cap() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let deployer = claims.deployer.insecure_clone();
    let gm = raffle_on(
        &mut claims.test,
        &deployer,
        NONCE + 1,
        &RaffleTerms {
            entry_cap: 1,
            ..terms(NOW)
        },
    );
    let piggy = claims.piggy(SOL_GANG);
    claims.claim(std::slice::from_ref(&piggy));
    assert_eq!(
        try_claim(&mut claims.test, &wallet, gm, std::slice::from_ref(&piggy)),
        Ok(())
    );

    // The migration: the wallet burns its SOL Gang pig, and holds its
    // re-skin, a pig of Piggy Gang's collection.
    burn_nft(&mut claims.test, piggy.mint, &wallet, None);
    assert_eq!(claims.test.token_account(&piggy.accounts[0]), None);
    let reskin = claims.pig();
    // The burned pig's receipt stands.
    assert!(claims.receipt(&piggy).is_some());

    // The re-skin enters as an NFT of its own: a receipt, and a second entry
    // under Piggy Gang's rule.
    let sent = claims.claim(std::slice::from_ref(&reskin));
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(1, std::slice::from_ref(&reskin), 2, 0b101)
    );
    assert_eq!(claims.receipt(&reskin).unwrap().wallet, wallet.pubkey());
    assert_eq!(claims.counts(), (2, 3));

    // In the GM raffle the wallet is at its cap, and the re-skin completes no
    // set: it is refused.
    assert_eq!(
        try_claim(&mut claims.test, &wallet, gm, std::slice::from_ref(&reskin)),
        Err(u32::from(RaffleError::EntryCapExceeded))
    );
}

// The cap.

/// Spec E-E1: the cap is on what a wallet entered in the raffle, across all
/// of its claims. A claim with more NFTs than the wallet has left fails
/// whole: nothing of it is entered, not even the NFTs that would have fit.
/// The wallet's earlier claims stand, and it goes on from there (spec E-I3):
/// the same NFTs enter in a claim that fits. At the cap a wallet enters
/// nothing more of the collection it has entered: what still completes its
/// Full Gang set has its own tests below.
#[test]
fn the_cap_holds_across_a_wallets_claims() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    assert_eq!(claims.stored_raffle().entry_cap, MAX_ENTRY_CAP);
    let exceeded = u32::from(RaffleError::EntryCapExceeded);
    let pigs = claims.pigs(13);

    // One more than the cap in a wallet's first claim.
    assert_eq!(claims.refused(&pigs[..11]), exceeded);
    assert!(claims.nothing_at(&wallet, &pigs));
    assert_eq!(claims.counts(), (0, 0));

    // Six, and then five are one too many.
    claims.claim(&pigs[..6]);
    let after_six = (claims.counts(), claims.position());
    assert_eq!(after_six.0, (6, 7));
    assert_eq!(claims.refused(&pigs[6..11]), exceeded);
    assert_eq!((claims.counts(), claims.position()), after_six);
    for pig in &pigs[6..] {
        assert_eq!(claims.receipt(pig), None);
    }

    // Four of those five fit, to the last entry of the cap.
    let sent = claims.claim(&pigs[6..10]);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(6, &pigs[6..10], 10, 0b100)
    );
    let position = claims.position().unwrap();
    assert_eq!(position.entries_claimed, MAX_ENTRY_CAP);
    assert_eq!(
        position.ranges(),
        [
            EntryRange { start: 0, count: 6 },
            EntryRange { start: 6, count: 4 }
        ]
    );
    assert_eq!(claims.counts(), (10, 11));

    // At the cap: not one more, in a claim of one or of several.
    let at_the_cap = (claims.counts(), claims.position());
    for more in [&pigs[10..11], &pigs[10..], &pigs[11..12]] {
        assert_eq!(claims.refused(more), exceeded);
    }
    assert_eq!((claims.counts(), claims.position()), at_the_cap);

    // The cap is each wallet's own: another one enters the same raffle.
    let other = claims.holder();
    let theirs = claims.pig_of(&other.pubkey());
    claims.claim_by(&other, &[theirs]);
    assert_eq!(claims.counts(), (11, 13));
}

/// Spec D6, D14, E-A2 and E-A4: the cap is the raffle's own, the one its
/// creator set when the raffle was created, and a claim reads no other. A
/// raffle with a cap of two takes two NFTs of a wallet under a config that
/// allows ten, and a GM raffle one. A config whose cap changes afterwards
/// changes no raffle that exists: not one with a lower cap, and not the one
/// that has the cap the config used to have.
#[test]
fn the_cap_is_the_raffles_own() {
    let mut claims = Claims::new();
    let deployer = claims.deployer.insecure_clone();
    let wallet = claims.wallet.insecure_clone();
    let capped = |claims: &mut Claims, nonce, entry_cap| {
        let terms = RaffleTerms {
            entry_cap,
            ..terms(NOW)
        };
        raffle_on(&mut claims.test, &deployer, nonce, &terms)
    };
    let (pair, gm) = (
        capped(&mut claims, NONCE + 1, 2),
        capped(&mut claims, NONCE + 2, 1),
    );
    let pigs = claims.pigs(11);
    let exceeded = Err(u32::from(RaffleError::EntryCapExceeded));

    // The config's cap drops to one, under all three raffles.
    let update = ConfigUpdate {
        entry_cap: Some(1),
        ..ConfigUpdate::default()
    };
    claims
        .test
        .send(&[update_config(deployer.pubkey(), update)], &[&deployer]);
    assert_eq!(claims.test.config().entry_cap, 1);
    let caps =
        [claims.raffle, pair, gm].map(|raffle| claims.test.raffle(&raffle).unwrap().entry_cap);
    assert_eq!(caps, [MAX_ENTRY_CAP, 2, 1]);

    let claim = |claims: &mut Claims, raffle, nfts: &[Nft]| {
        try_claim(&mut claims.test, &wallet, raffle, nfts)
    };
    let first = claims.raffle;
    // A cap of two. A claim's size is held to it before any of its NFTs is
    // read: three that aren't NFTs are past the cap, and of two the first is
    // none.
    let nowhere = Nft {
        rule_index: 9,
        mint: Pubkey::default(),
        accounts: Vec::new(),
    };
    assert_eq!(
        claim(&mut claims, pair, &vec![nowhere.clone(); 3]),
        exceeded
    );
    assert_eq!(
        claim(&mut claims, pair, &vec![nowhere; 2]),
        Err(u32::from(RaffleError::InvalidRuleIndex))
    );
    assert_eq!(claim(&mut claims, pair, &pigs[..3]), exceeded);
    assert_eq!(claim(&mut claims, pair, &pigs[..2]), Ok(()));
    assert_eq!(claim(&mut claims, pair, &pigs[2..3]), exceeded);
    // A cap of one, in two claims and in one.
    assert_eq!(claim(&mut claims, gm, &pigs[..2]), exceeded);
    assert_eq!(claim(&mut claims, gm, &pigs[..1]), Ok(()));
    assert_eq!(claim(&mut claims, gm, &pigs[1..2]), exceeded);
    // The first raffle has the ten it was created with.
    assert_eq!(claim(&mut claims, first, &pigs), exceeded);
    assert_eq!(claim(&mut claims, first, &pigs[..10]), Ok(()));
    assert_eq!(claim(&mut claims, first, &pigs[10..]), exceeded);

    let entered = [first, pair, gm].map(|raffle| {
        let position = claims.test.entry_position(&raffle, &wallet.pubkey());
        position.unwrap().entries_claimed
    });
    assert_eq!(entered, [10, 2, 1]);
}

/// Spec E-E2: a wallet that holds NFTs which an earlier holder entered
/// loses nothing of its own allowance to them. Those NFTs are out of this
/// raffle, and fail a claim that brings one. The cap counts what this
/// wallet entered: of ten pigs with three that their seller entered it
/// enters seven, and then three more of its own.
#[test]
fn nfts_that_an_earlier_holder_entered_take_nothing_off_the_allowance() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let seller = claims.holder();
    let used: Vec<Nft> = (0..3).map(|_| claims.pig_of(&seller.pubkey())).collect();
    claims.claim_by(&seller, &used);
    for pig in &used {
        let sell = core_transfer(
            &claims.test,
            pig.mint,
            claims.collection,
            seller.pubkey(),
            wallet,
        );
        claims.test.send(&[sell], &[&seller]);
        assert_eq!(core_owner(&claims.test, &pig.mint), wallet);
    }
    let fresh = claims.pigs(7);

    // All ten it holds: the three fail the claim, wherever they stand.
    for all in [
        [used.clone(), fresh.clone()].concat(),
        [fresh.clone(), used.clone()].concat(),
    ] {
        assert_eq!(
            claims.refused(&all),
            u32::from(RaffleError::NftAlreadyEntered)
        );
    }
    assert!(claims.nothing_at(&wallet, &fresh));

    // The seven that nobody entered, for seven entries after the seller's.
    let sent = claims.claim(&fresh);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(3, &fresh, 7, 0b100)
    );
    // Three more of its own take it to the cap, and a fourth past it.
    let more = claims.pigs(4);
    assert_eq!(
        claims.refused(&more),
        u32::from(RaffleError::EntryCapExceeded)
    );
    claims.claim(&more[..3]);
    assert_eq!(claims.position().unwrap().entries_claimed, MAX_ENTRY_CAP);
    assert_eq!(
        claims.refused(&more[3..]),
        u32::from(RaffleError::EntryCapExceeded)
    );

    // The seller's entries stand, sold as the pigs are (spec E-E8).
    let sellers = claims.position_of(&seller.pubkey()).unwrap();
    assert_eq!(sellers.ranges(), [EntryRange { start: 0, count: 3 }]);
    for pig in &used {
        assert_eq!(claims.receipt(pig).unwrap().wallet, seller.pubkey());
    }
    assert_eq!(claims.counts(), (13, 15));
}

/// Spec E-E14: a whale holds far more pigs than a raffle takes of a wallet,
/// and enters ten of them in two claims: the eight Token Metadata NFTs that
/// a claim's transaction fits, then two more. It pays its own fees, as a
/// wallet does, and signs alone. The cap counts what the wallet entered, not
/// what it holds: from then on each further pig of the whale's is refused,
/// and only the claim that completes its Full Gang set goes past the cap
/// (spec E-E16). The pigs that didn't enter here enter another raffle.
#[test]
fn a_whale_enters_ten_of_its_pigs_in_two_claims_and_no_more() {
    let mut claims = Claims::new();
    let whale = claims.wallet.insecure_clone();
    let other = claims.another_raffle(NONCE + 1);
    let sol_gang: Vec<Nft> = (0..BATCH + 4).map(|_| claims.piggy(SOL_GANG)).collect();
    let completing = [claims.piggy(GIRL_GANG), claims.pig()];
    let exceeded = u32::from(RaffleError::EntryCapExceeded);
    claims.test.payer = whale.insecure_clone();
    // Nine don't fit the transaction that the whale signs.
    let nine = Message::new(
        &[claims.instruction(&sol_gang[..=BATCH])],
        Some(&whale.pubkey()),
    );
    assert!(wire_size(&nine) > MAX_TRANSACTION_BYTES);

    claims.claim(&sol_gang[..BATCH]);
    claims.claim(&sol_gang[BATCH..10]);

    let at_the_cap = claims.position().unwrap();
    assert_eq!(at_the_cap.entries_claimed, MAX_ENTRY_CAP);
    assert_eq!(
        at_the_cap.ranges(),
        [
            EntryRange { start: 0, count: 8 },
            EntryRange { start: 8, count: 2 }
        ]
    );
    // Not one more, whatever the whale holds.
    assert_eq!(claims.refused(&sol_gang[10..11]), exceeded);
    assert_eq!(claims.refused(&sol_gang[10..]), exceeded);
    // The claim that completes the set adds the bonus, and no entry of its
    // own. After it, still not one more.
    claims.claim(&completing);
    let position = claims.position().unwrap();
    assert_eq!(
        (
            position.entries_claimed,
            position.collections_seen,
            position.bonus_awarded
        ),
        (MAX_ENTRY_CAP, FULL_GANG, true)
    );
    assert_eq!(claims.counts(), (13, 13));
    assert_eq!(claims.refused(&sol_gang[10..11]), exceeded);
    // The two pigs that entered nothing here enter another raffle.
    assert_eq!(
        try_claim(&mut claims.test, &whale, other, &sol_gang[10..]),
        Ok(())
    );
}

// The creator.

/// Spec D10 and E-E12: a raffle's creator can't enter it, with whatever it
/// holds. Nothing else about the creator's key is refused: it enters
/// another creator's raffle, and that creator enters its own. The config's
/// authority is refused where it is the creator, and nowhere else.
#[test]
fn a_raffles_creator_cannot_enter_it() {
    let mut claims = Claims::new();
    let creator = claims.deployer.insecure_clone();
    assert_eq!(claims.stored_raffle().creator, creator.pubkey());
    assert_eq!(claims.test.config().authority, creator.pubkey());
    let own = [
        claims.piggy_of(SOL_GANG, &creator.pubkey()),
        claims.pig_of(&creator.pubkey()),
    ];
    let not_the_creator = u32::from(RaffleError::CreatorCannotEnter);

    assert_eq!(claims.refused_by(&creator, &own), not_the_creator);
    for nft in &own {
        assert_eq!(
            claims.refused_by(&creator, std::slice::from_ref(nft)),
            not_the_creator
        );
    }
    // Nothing of the claim stays. Anchor had created the creator's position
    // before the program refused, and it is gone with the instruction.
    assert!(claims.nothing_at(&creator.pubkey(), &own));
    assert_eq!(claims.counts(), (0, 0));

    // A partner's raffle: the authority created none of it, and enters it
    // like any wallet. The partner doesn't.
    let partner = partner(&mut claims.test, &creator);
    let prize = token(&mut claims.test, 6);
    give(&mut claims.test, prize, partner.pubkey(), 1_000);
    allowlist(&mut claims.test, &creator, PrizeKind::Mint, prize);
    let partners = raffle_by(&mut claims.test, &partner, NONCE, prize, &terms(NOW));
    assert_eq!(
        claims.test.raffle(&partners).unwrap().creator,
        partner.pubkey()
    );
    let partners_own = claims.piggy_of(GIRL_GANG, &partner.pubkey());

    assert_eq!(
        try_claim(&mut claims.test, &creator, partners, &own),
        Ok(())
    );
    assert_eq!(
        try_claim(
            &mut claims.test,
            &partner,
            partners,
            std::slice::from_ref(&partners_own)
        ),
        Err(not_the_creator)
    );
    // In the authority's raffle the partner is a wallet like any other.
    claims.claim_by(&partner, &[partners_own]);
    assert_eq!(claims.counts(), (1, 2));
}

// Who pays.

/// What an entrant fronts (docs/account-model.md, section 3). The figures
/// there are at today's rent, 5,080 lamports per byte, and LiteSVM still has
/// the rate from before it dropped. The program reads the Rent sysvar: at
/// today's rate a wallet's first pig costs it a position and a receipt, and
/// each further pig a receipt: the two that complete the Full Gang set past
/// the cap too, which are no entries. The bonus itself costs nothing.
#[test]
fn at_todays_rent_an_entrant_fronts_what_the_account_model_says() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    claims
        .test
        .svm
        .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080));
    let pigs = claims.pigs(10);
    let completing = [claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG)];
    let start = claims.test.lamports(&wallet);
    let fronted = |claims: &Claims| start - claims.test.lamports(&wallet);

    claims.claim(&pigs[..1]);
    assert_eq!(fronted(&claims), 2_504_440);
    let (position, _) = pda::entry_position(&claims.raffle, &wallet);
    let (receipt, _) = pda::entry_receipt(&claims.raffle, &pigs[0].mint);
    assert_eq!(
        (
            claims.test.lamports(&position),
            claims.test.lamports(&receipt)
        ),
        (1_320_800, 1_183_640)
    );

    claims.claim(&pigs[1..2]);
    assert_eq!(fronted(&claims), 2_504_440 + 1_183_640);

    // The other eight, to the cap.
    claims.claim(&pigs[2..]);
    assert_eq!(fronted(&claims), 13_157_200);

    // And two that complete the set past it, which is the most a wallet
    // enters in a raffle: two receipts more, and three entries for nothing.
    let sent = claims.claim(&completing);
    assert_eq!(sent.event::<EntriesClaimed>().bonus_entries, BONUS);
    assert_eq!(fronted(&claims), 13_157_200 + 2 * 1_183_640);
    assert_eq!(fronted(&claims), 15_524_480);
    for figure in [
        "| A wallet's first pig in a raffle | 1 position, 1 receipt | 2,504,440 |",
        "| Each further pig | 1 receipt | 1,183,640 |",
        "| Ten pigs, the cap | 1 position, 10 receipts | 13,157,200 |",
        "| Twelve pigs, the most: the cap plus two that complete the Full Gang set | 1 position, 12 receipts | 15,524,480 |",
    ] {
        assert!(ACCOUNT_MODEL.contains(figure), "{figure}");
    }
}

/// PIG-133 §6: lamports that someone sends to a receipt's address, or to a
/// position's, are no obstacle. Anyone knows both addresses before the
/// claim: the raffle's with the NFT's, and the raffle's with the wallet's.
/// The least one can send is what an account without data has to hold. A
/// plain create fails on an address that holds anything, so one transfer
/// would keep an NFT, or a wallet, out of a raffle for good. The claim pays
/// what is missing of the rent instead, and what was sent stays the
/// account's.
#[test]
fn lamports_at_a_receipts_or_a_positions_address_are_no_obstacle() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let nfts = [claims.piggy(SOL_GANG), claims.pig(), claims.pig()];
    let least = rent(&claims.test, 0);
    let (position_rent, receipt_rent) = (
        rent(&claims.test, EntryPosition::SPACE),
        rent(&claims.test, EntryReceipt::SPACE),
    );
    let (position, _) = pda::entry_position(&claims.raffle, &wallet);
    let receipts: Vec<Pubkey> = nfts
        .iter()
        .map(|nft| pda::entry_receipt(&claims.raffle, &nft.mint).0)
        .collect();
    // The least for the position and for the first receipt, more than its
    // rent for the second, and nothing for the third.
    for (address, lamports) in [
        (position, least),
        (receipts[0], least),
        (receipts[1], receipt_rent + 5),
    ] {
        claims.test.svm.airdrop(&address, lamports).unwrap();
    }
    let before = claims.test.lamports(&wallet);

    claims.claim(&nfts);

    assert_eq!(claims.position().unwrap().entries_claimed, 3);
    for nft in &nfts {
        assert_eq!(claims.receipt(nft).unwrap().wallet, wallet);
    }
    assert_eq!(claims.test.lamports(&position), position_rent);
    assert_eq!(
        receipts
            .iter()
            .map(|receipt| claims.test.lamports(receipt))
            .collect::<Vec<u64>>(),
        [receipt_rent, receipt_rent + 5, receipt_rent]
    );
    // The wallet paid what was missing, and nothing for the receipt that
    // held its rent already.
    assert_eq!(
        before - claims.test.lamports(&wallet),
        (position_rent - least) + (receipt_rent - least) + receipt_rent
    );

    // A position's address that holds more than a position's rent: the
    // wallet pays for its receipt alone, and the position keeps what it was
    // sent.
    let other = claims.holder();
    let theirs = claims.pig_of(&other.pubkey());
    let (their_position, _) = pda::entry_position(&claims.raffle, &other.pubkey());
    claims
        .test
        .svm
        .airdrop(&their_position, position_rent + 7)
        .unwrap();
    let before = claims.test.lamports(&other.pubkey());

    claims.claim_by(&other, &[theirs]);

    assert_eq!(before - claims.test.lamports(&other.pubkey()), receipt_rent);
    assert_eq!(claims.test.lamports(&their_position), position_rent + 7);
    let position = claims.position_of(&other.pubkey()).unwrap();
    assert_eq!(
        (position.wallet, position.entries_claimed),
        (other.pubkey(), 1)
    );
}

/// The wallet that signs pays the rent of what its claim creates, and no
/// one else does: the model has no separate payer (docs/account-model.md,
/// section 8). A wallet that can't pay enters nothing, with the system
/// program's "insufficient funds": from Anchor for the position, and from
/// the claim for a receipt. What the claim leaves the wallet has to be
/// nothing, or what an account may hold.
#[test]
fn a_wallet_that_cannot_pay_the_rent_enters_nothing() {
    let mut claims = Claims::new();
    let (position_rent, receipt_rent) = (
        rent(&claims.test, EntryPosition::SPACE),
        rent(&claims.test, EntryReceipt::SPACE),
    );
    let least = rent(&claims.test, 0);
    // A wallet with `balance` lamports and two pigs, and its claim with
    // them: how it went, and what the wallet then has.
    let claim_with = |claims: &mut Claims, balance: u64| {
        let wallet = Keypair::new();
        if balance > 0 {
            claims.test.svm.airdrop(&wallet.pubkey(), balance).unwrap();
        }
        let nfts = [
            claims.pig_of(&wallet.pubkey()),
            claims.pig_of(&wallet.pubkey()),
        ];
        let claim = claim_entries(wallet.pubkey(), claims.raffle, &nfts);
        let result = claims.test.try_send(&[claim], &[&wallet]);
        let left = claims.test.lamports(&wallet.pubkey());
        let nothing = claims.nothing_at(&wallet.pubkey(), &nfts);
        (result, left, nothing)
    };
    let all = position_rent + 2 * receipt_rent;

    // Nothing at all, one lamport short of the position, the position and
    // one lamport short of the first receipt, and one short of the second.
    for balance in [
        0,
        position_rent - 1,
        position_rent + receipt_rent - 1,
        all - 1,
    ] {
        let (result, left, nothing) = claim_with(&mut claims, balance);
        let failed = result.unwrap_err();
        assert_eq!(failed_program(&failed), system_program::ID, "{balance}");
        assert_eq!(custom_error(&failed), 1, "{balance}");
        // What had been paid by then is the wallet's again.
        assert_eq!(left, balance);
        assert!(nothing, "{balance}");
    }
    assert_eq!(claims.counts(), (0, 0));

    // All of it, and a remainder that no account may hold.
    for left in [1, least - 1] {
        let (result, _, nothing) = claim_with(&mut claims, all + left);
        let failed = result.unwrap_err();
        assert!(
            matches!(
                failed.err,
                TransactionError::InsufficientFundsForRent { .. }
            ),
            "{left}: {:?}",
            failed.err
        );
        assert!(nothing, "{left}");
    }

    // All of it to the lamport, which empties the wallet, and with the
    // least an account holds on top.
    for left in [0, least] {
        let (result, after, nothing) = claim_with(&mut claims, all + left);
        result.unwrap();
        assert_eq!(after, left);
        assert!(!nothing);
    }
    assert_eq!(claims.counts(), (4, 6));
}

/// A position that exists is held to the rent of each claim's moment. Anchor
/// checks the balance of an account that it creates when needed against the
/// Rent sysvar, whether it has just created the account or found it, and the
/// rent's rate has changed before (docs/account-model.md, section 3).
///
/// A position holds the rent of the claim that opened it. Where the rate has
/// dropped since, that is more than it needs. Where it has risen, the
/// wallet's next claim in the raffle fails in Anchor until the position
/// holds the difference, which anyone can send it. A receipt is created at
/// the rent of its own claim, and nothing looks at its balance again.
#[test]
fn a_position_that_exists_is_held_to_the_rent_of_the_day() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let pigs = claims.pigs(3);
    let set_rate = |claims: &mut Claims, lamports_per_byte| {
        let rent = solana_rent::Rent::with_lamports_per_byte(lamports_per_byte);
        claims.test.svm.set_sysvar(&rent);
    };
    let (position, _) = pda::entry_position(&claims.raffle, &wallet.pubkey());
    let raffle = claims.raffle;
    let receipt_of = |nft: &Nft| pda::entry_receipt(&raffle, &nft.mint).0;

    // The position is opened at today's rate.
    set_rate(&mut claims, 5_080);
    claims.claim(&pigs[..1]);
    assert_eq!(claims.test.lamports(&position), 1_320_800);

    // The rate rises to the one that clusters had before.
    set_rate(&mut claims, 6_960);
    let dearer = rent(&claims.test, EntryPosition::SPACE);
    assert_eq!(dearer, 1_809_600);
    let claim = claims.instruction(&pigs[1..2]);
    assert_eq!(
        refused_at(&mut claims.test, claim, &wallet, "entry_position"),
        u32::from(ErrorCode::ConstraintRentExempt)
    );
    // Anyone can send the position the difference, here the VM's own
    // faucet, and in one transfer: the runtime takes no credit that leaves
    // an account short of its rent.
    let missing = dearer - 1_320_800;
    let short = claims.test.svm.airdrop(&position, missing - 1).unwrap_err();
    assert!(
        matches!(short.err, TransactionError::InsufficientFundsForRent { .. }),
        "{:?}",
        short.err
    );
    claims.test.svm.airdrop(&position, missing).unwrap();
    claims.claim(&pigs[1..2]);
    assert_eq!(claims.test.lamports(&position), dearer);

    // The rate drops again, and nothing is in the way of the next claim.
    set_rate(&mut claims, 5_080);
    claims.claim(&pigs[2..]);
    assert_eq!(claims.position().unwrap().entries_claimed, 3);
    // Each receipt holds the rent of its own claim.
    let receipts = [&pigs[0], &pigs[1], &pigs[2]].map(|pig| claims.test.lamports(&receipt_of(pig)));
    assert_eq!(receipts, [1_183_640, 1_621_680, 1_183_640]);
}

// The Full Gang bonus.

/// Spec D2: a wallet that enters an NFT of each of the three collections has
/// the Full Gang set, and the raffle's bonus on top of its NFTs' entries.
/// The claim that brings the last collection adds the bonus to its own
/// range, behind the entries of its NFTs. The position, the raffle's count
/// and the event say the same, byte for byte. The bonus is entries and no
/// account: the wallet pays for its position and its receipts, and nothing
/// for the set.
#[test]
fn the_claim_that_completes_the_full_gang_set_adds_the_bonus() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let created = claims.stored_raffle();
    assert_eq!(created.full_gang_bonus, BONUS);
    let gang = [
        claims.piggy(SOL_GANG),
        claims.piggy(GIRL_GANG),
        claims.pig(),
    ];
    let (position_rent, receipt_rent) = (
        rent(&claims.test, EntryPosition::SPACE),
        rent(&claims.test, EntryReceipt::SPACE),
    );
    let lamports_before = claims.test.lamports(&wallet);

    let sent = claims.claim(&gang);

    // Three entries for the NFTs and three for the set, in one range.
    assert_eq!(sent.events().len(), 1);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        EntriesClaimed {
            raffle: claims.raffle,
            wallet,
            range: EntryRange { start: 0, count: 6 },
            bonus_entries: 3,
            entries_claimed: 3,
            collections_seen: FULL_GANG,
            bonus_awarded: true,
            total_entries: 6,
            nfts: gang.iter().map(|nft| nft.mint).collect(),
        }
    );
    // The position: the cap counts the three NFTs, and the flag says that
    // the bonus is in.
    let (position_address, bump) = pda::entry_position(&claims.raffle, &wallet);
    let position = EntryPosition {
        bump,
        raffle: claims.raffle,
        wallet,
        entries_claimed: 3,
        collections_seen: FULL_GANG,
        bonus_awarded: true,
        range_count: 1,
        ranges: padded(&[EntryRange { start: 0, count: 6 }]),
    };
    assert_eq!(
        stored_at(&claims.test, &position_address),
        Some((raffles::ID, bytes_of(&position), position_rent))
    );
    assert_eq!(position.allowance(created.entry_cap), MAX_ENTRY_CAP - 3);
    assert!(position.holds_entry(5) && !position.holds_entry(6));
    // The raffle counts six entries and four accounts, and nothing else
    // about it moved, byte for byte.
    let counted = Raffle {
        total_entries: 6,
        open_entry_accounts: 4,
        ..created
    };
    assert_eq!(claims.stored_raffle(), counted);
    assert_eq!(
        claims.test.svm.get_account(&claims.raffle).unwrap().data,
        stored(&counted)
    );
    for nft in &gang {
        assert_eq!(claims.receipt(nft).unwrap().wallet, wallet);
    }
    assert_eq!(
        lamports_before - claims.test.lamports(&wallet),
        position_rent + 3 * receipt_rent
    );

    // The next wallet's entries start behind the bonus.
    let other = claims.holder();
    let theirs = [claims.pig_of(&other.pubkey())];
    let sent = claims.claim_by(&other, &theirs);
    assert_eq!(
        sent.event::<EntriesClaimed>().range,
        EntryRange { start: 6, count: 1 }
    );
    assert_eq!(claims.counts(), (7, 6));
}

/// Spec E-E7: the set comes together across claims, however many
/// transactions it takes, whatever lies between them and in whichever order
/// the collections come. The bonus is evaluated with every claim, against
/// the position's collections and its flag: the claim with the last
/// collection adds it, and no claim before it or after it does. A wallet
/// has the bonus once, also when it enters the whole set a second time.
#[test]
fn the_set_completes_across_claims_and_the_bonus_is_added_once() {
    let mut claims = Claims::new();

    // A claim for each collection, days apart, with another wallet's claim
    // in between.
    let first = [claims.pig()];
    let sent = claims.claim(&first);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(0, &first, 1, 0b100)
    );
    let other = claims.holder();
    let theirs = [claims.pig_of(&other.pubkey())];
    claims.claim_by(&other, &theirs);
    claims.test.set_time(NOW + DAY);

    let second = [claims.piggy(GIRL_GANG), claims.piggy(GIRL_GANG)];
    let sent = claims.claim(&second);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(2, &second, 3, 0b110)
    );
    assert!(!claims.position().unwrap().bonus_awarded);
    claims.test.set_time(NOW + 3 * DAY);

    let third = [claims.piggy(SOL_GANG)];
    let sent = claims.claim(&third);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        with_the_bonus(claims.entered(4, &third, 4, FULL_GANG), BONUS)
    );

    // After it: more of one collection, and then the whole set again.
    // Neither adds a second bonus, and each NFT is an entry as before.
    let more = [claims.pig()];
    let sent = claims.claim(&more);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        after_the_bonus(claims.entered(8, &more, 5, FULL_GANG))
    );
    let again = [
        claims.piggy(SOL_GANG),
        claims.piggy(GIRL_GANG),
        claims.pig(),
    ];
    let sent = claims.claim(&again);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        after_the_bonus(claims.entered(9, &again, 8, FULL_GANG))
    );

    let range = |start, count| EntryRange { start, count };
    let position = claims.position().unwrap();
    assert_eq!(
        position.ranges(),
        [
            range(0, 1),
            range(2, 2),
            range(4, 1 + BONUS),
            range(8, 1),
            range(9, 3)
        ]
    );
    assert_eq!(
        (position.entries_claimed, position.bonus_awarded),
        (8, true)
    );
    // Eight entries of the wallet's NFTs, its bonus, and the other's one.
    // Two positions, and a receipt for each of the nine NFTs.
    assert_eq!(claims.counts(), (8 + u32::from(BONUS) + 1, 2 + 9));

    // Two claims in one transaction are two claims: the second completes
    // the set, and the bonus is in its range and in its event.
    let both = claims.holder();
    let nfts = [
        claims.piggy_of(SOL_GANG, &both.pubkey()),
        claims.pig_of(&both.pubkey()),
        claims.piggy_of(GIRL_GANG, &both.pubkey()),
    ];
    let two = [
        claim_entries(both.pubkey(), claims.raffle, &nfts[..2]),
        claim_entries(both.pubkey(), claims.raffle, &nfts[2..]),
    ];
    let sent = claims.test.send(&two, &[&both]);
    let events = sent.events();
    assert_eq!(events.len(), 2);
    let [first, second] = [0, 1].map(|claim| decode_event::<EntriesClaimed>(&events[claim].data));
    assert_eq!(
        (first.range, first.bonus_entries, first.bonus_awarded),
        (range(12, 2), 0, false)
    );
    assert_eq!(
        (second.range, second.bonus_entries, second.bonus_awarded),
        (range(14, 1 + BONUS), BONUS, true)
    );
    assert_eq!(second.total_entries, 18);
}

/// Spec E-E15: the set is what a wallet entered in the raffle, and not what
/// it holds. A wallet that holds a pig of each collection and enters two of
/// them has no bonus: a claim proves the NFTs it brings, and the position
/// knows of no other. It has the bonus once it enters the third.
///
/// The same holds the other way round. A collection that a wallet entered
/// stays entered, with the NFT's receipt, when the NFT has left the wallet.
/// And an NFT that an earlier holder entered completes nothing for the
/// wallet that holds it now: it is out of this raffle (spec E-E2).
#[test]
fn the_set_is_what_a_wallet_entered_and_not_what_it_holds() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let (sol, girl, pig) = (
        claims.piggy(SOL_GANG),
        claims.piggy(GIRL_GANG),
        claims.pig(),
    );
    // It holds one of each.
    for piggy in [&sol, &girl] {
        assert_eq!(claims.test.tokens(&piggy.accounts[0]), 1);
    }
    assert_eq!(core_owner(&claims.test, &pig.mint), wallet);

    // It enters two of the three: two entries, and no bonus.
    let two = [sol.clone(), girl.clone()];
    let sent = claims.claim(&two);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(0, &two, 2, 0b011)
    );
    let position = claims.position().unwrap();
    assert_eq!(
        (position.collections_seen, position.bonus_awarded),
        (0b011, false)
    );
    assert_eq!(claims.receipt(&pig), None);
    assert_eq!(claims.counts(), (2, 3));

    // It sells the Piggy of SOL Gang's that it entered, to a buyer with a
    // Piggy of Girl Gang's and a pig of its own. The wallet holds no
    // Piggy of SOL Gang's any more.
    let buyer = claims.holder();
    let create = create_associated_token_account(&claims.test, &sol.mint, &buyer.pubkey());
    claims.test.send(&[create], &[]);
    let bought = Nft::token(SOL_GANG, &buyer.pubkey(), &sol.mint);
    claims.move_nft(sol.mint, bought.accounts[0]);
    assert_eq!(
        (
            claims.test.tokens(&sol.accounts[0]),
            claims.test.tokens(&bought.accounts[0])
        ),
        (0, 1)
    );

    // The pig that the wallet held all along, entered at last: the set is
    // the three it entered, and the bonus comes with this claim.
    let last = [pig];
    let sent = claims.claim(&last);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        with_the_bonus(claims.entered(2, &last, 3, FULL_GANG), BONUS)
    );

    // The buyer holds one of each too. The Piggy of SOL Gang's that it
    // bought is entered, in the seller's name: it fails the buyer's claim,
    // and counts for nothing in the buyer's set.
    let theirs = [
        claims.piggy_of(GIRL_GANG, &buyer.pubkey()),
        claims.pig_of(&buyer.pubkey()),
    ];
    let all_three = [theirs[0].clone(), theirs[1].clone(), bought.clone()];
    assert_eq!(
        claims.refused_by(&buyer, &all_three),
        u32::from(RaffleError::NftAlreadyEntered)
    );
    assert!(claims.nothing_at(&buyer.pubkey(), &theirs));
    let sent = claims.claim_by(&buyer, &theirs);
    let event = sent.event::<EntriesClaimed>();
    assert_eq!(
        (
            event.collections_seen,
            event.bonus_entries,
            event.bonus_awarded
        ),
        (0b110, 0, false)
    );
    assert_eq!(
        claims.refused_by(&buyer, std::slice::from_ref(&bought)),
        u32::from(RaffleError::NftAlreadyEntered)
    );
    // A Piggy of SOL Gang's that nobody entered completes the buyer's set.
    let fresh = [claims.piggy_of(SOL_GANG, &buyer.pubkey())];
    let sent = claims.claim_by(&buyer, &fresh);
    let event = sent.event::<EntriesClaimed>();
    assert_eq!(
        (event.range.count, event.bonus_entries, event.bonus_awarded),
        (1 + BONUS, BONUS, true)
    );
    assert_eq!(claims.receipt(&sol).unwrap().wallet, wallet);
}

/// Spec E-E16: a wallet at its cap still completes the Full Gang set, or a
/// wallet that filled its cap with one collection could never have the
/// bonus. The NFTs that complete the set are entered past the cap: each
/// gets its receipt and is no entry of its own, the cap's count stays where
/// it was, and the claim's range is the bonus alone. After it the wallet
/// enters nothing more.
#[test]
fn a_wallet_at_the_cap_completes_the_set_for_the_bonus_alone() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let exceeded = u32::from(RaffleError::EntryCapExceeded);
    let pigs = claims.pigs(11);
    claims.claim(&pigs[..10]);
    let at_the_cap = claims.position().unwrap();
    assert_eq!(
        (at_the_cap.entries_claimed, at_the_cap.collections_seen),
        (MAX_ENTRY_CAP, 0b100)
    );
    assert_eq!(at_the_cap.allowance(MAX_ENTRY_CAP), 0);
    assert_eq!(claims.counts(), (10, 11));
    // One more of the collection it has entered is past the cap, as before.
    assert_eq!(claims.refused(&pigs[10..]), exceeded);

    let completing = [claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG)];
    let receipt_rent = rent(&claims.test, EntryReceipt::SPACE);
    let lamports_before = claims.test.lamports(&wallet);

    let sent = claims.claim(&completing);

    // No entry for either NFT, and the bonus: three entries behind the ten.
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        EntriesClaimed {
            raffle: claims.raffle,
            wallet,
            range: EntryRange {
                start: 10,
                count: BONUS
            },
            bonus_entries: BONUS,
            entries_claimed: MAX_ENTRY_CAP,
            collections_seen: FULL_GANG,
            bonus_awarded: true,
            total_entries: 13,
            nfts: vec![completing[0].mint, completing[1].mint],
        }
    );
    let position = claims.position().unwrap();
    assert_eq!(
        position,
        EntryPosition {
            collections_seen: FULL_GANG,
            bonus_awarded: true,
            range_count: 2,
            ranges: padded(&[
                EntryRange {
                    start: 0,
                    count: 10
                },
                EntryRange {
                    start: 10,
                    count: BONUS
                }
            ]),
            ..at_the_cap
        }
    );
    assert!(position.holds_entry(12) && !position.holds_entry(13));
    // Each has its receipt, like an NFT that is an entry, and the wallet
    // paid the rent of the two.
    for nft in &completing {
        let (_, bump) = pda::entry_receipt(&claims.raffle, &nft.mint);
        assert_eq!(
            claims.receipt(nft),
            Some(EntryReceipt {
                bump,
                raffle: claims.raffle,
                wallet,
                nft: nft.mint,
            })
        );
    }
    assert_eq!(
        lamports_before - claims.test.lamports(&wallet),
        2 * receipt_rent
    );
    // Thirteen entries, the most a wallet has, and thirteen accounts: its
    // position and twelve receipts.
    assert_eq!(claims.counts(), (13, 13));

    // The cap is full and the set complete: nothing more enters, of any
    // collection, alone or as another set.
    let more = [
        claims.piggy(SOL_GANG),
        claims.piggy(GIRL_GANG),
        pigs[10].clone(),
    ];
    for claim in [&more[..1], &more[1..2], &more[2..], &more[..2], &more[..]] {
        assert_eq!(claims.refused(claim), exceeded);
    }
    assert_eq!(claims.position(), Some(position));
    assert_eq!(claims.counts(), (13, 13));

    // A cap that two collections filled: one NFT of the third completes
    // the set, in a claim of its own.
    let other = claims.holder();
    let mut filled: Vec<Nft> = (0..9).map(|_| claims.pig_of(&other.pubkey())).collect();
    filled.push(claims.piggy_of(GIRL_GANG, &other.pubkey()));
    claims.claim_by(&other, &filled);
    let last = [claims.piggy_of(SOL_GANG, &other.pubkey())];
    let sent = claims.claim_by(&other, &last);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        EntriesClaimed {
            raffle: claims.raffle,
            wallet: other.pubkey(),
            range: EntryRange {
                start: 23,
                count: BONUS
            },
            bonus_entries: BONUS,
            entries_claimed: MAX_ENTRY_CAP,
            collections_seen: FULL_GANG,
            bonus_awarded: true,
            total_entries: 26,
            nfts: vec![last[0].mint],
        }
    );
}

/// Past its allowance a claim is taken for the bonus and for nothing else
/// (spec E-E1, E-E16): it has to complete the set, and each NFT past the
/// allowance has to be needed for that, as the claim's only one of a
/// collection that the wallet hasn't entered. A claim that leaves the set
/// short is past the cap like any other, and so is one with an NFT to
/// spare. Each fails whole, before an NFT is read, and leaves nothing
/// behind. An NFT that completes a set is proved like any other.
#[test]
fn past_the_cap_a_claim_has_to_complete_the_set_and_no_more() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let exceeded = u32::from(RaffleError::EntryCapExceeded);
    let pigs = claims.pigs(11);
    claims.claim(&pigs[..10]);
    let at_the_cap = (claims.counts(), claims.position());
    let (sol, girl) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));
    let (another_sol, another_girl) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));

    for refused in [
        // One of the two collections that are missing: the set stays short.
        vec![sol.clone()],
        vec![girl.clone()],
        // Both, and one to spare: of a collection that the claim already
        // brings, or of the one that the wallet has entered.
        vec![sol.clone(), another_sol.clone(), girl.clone()],
        vec![sol.clone(), girl.clone(), another_girl.clone()],
        vec![sol.clone(), girl.clone(), pigs[10].clone()],
        vec![pigs[10].clone(), girl.clone(), sol.clone()],
        // Two of one collection, which complete nothing.
        vec![sol.clone(), another_sol.clone()],
    ] {
        assert_eq!(claims.refused(&refused), exceeded, "{refused:?}");
        assert_eq!((claims.counts(), claims.position()), at_the_cap);
        for nft in &refused {
            assert_eq!(claims.receipt(nft), None);
        }
    }

    // The cap is checked on the claim's rule indexes, before any of its
    // NFTs is read. One that isn't an NFT is past the cap alone, and with
    // the other collection next to it the claim gets as far as its
    // accounts, of which it has none.
    let nowhere = |rule_index| Nft {
        rule_index,
        mint: Pubkey::default(),
        accounts: Vec::new(),
    };
    assert_eq!(claims.refused(&[nowhere(SOL_GANG)]), exceeded);
    assert_eq!(
        claims.refused(&[nowhere(SOL_GANG), nowhere(GIRL_GANG)]),
        u32::from(ErrorCode::AccountNotEnoughKeys)
    );
    // An index that names no rule completes no set: with it, the two that
    // do are one NFT too many.
    assert_eq!(
        claims.refused(&[sol.clone(), girl.clone(), nowhere(3)]),
        exceeded
    );
    // Nor is it an entry. A wallet with an allowance of one and two
    // collections to go completes its set with an NFT of each next to an
    // entry, and not next to an index that names no rule, wherever that
    // one stands: the claim is past the cap, before any of its NFTs is
    // read. Within the allowance, the index itself is what is refused.
    let other = claims.holder();
    let nine: Vec<Nft> = (0..9).map(|_| claims.pig_of(&other.pubkey())).collect();
    claims.claim_by(&other, &nine);
    let theirs = [
        claims.piggy_of(SOL_GANG, &other.pubkey()),
        claims.piggy_of(GIRL_GANG, &other.pubkey()),
    ];
    for unnamed in [
        vec![theirs[0].clone(), theirs[1].clone(), nowhere(3)],
        vec![nowhere(3), theirs[0].clone(), theirs[1].clone()],
        vec![nowhere(SOL_GANG), nowhere(GIRL_GANG), nowhere(3)],
    ] {
        assert_eq!(claims.refused_by(&other, &unnamed), exceeded);
    }
    for nft in &theirs {
        assert_eq!(claims.receipt(nft), None);
    }
    assert_eq!(
        claims.refused_by(&other, &[nowhere(3)]),
        u32::from(RaffleError::InvalidRuleIndex)
    );
    let entry = claims.pig_of(&other.pubkey());
    let sent = claims.claim_by(&other, &[theirs[0].clone(), entry, theirs[1].clone()]);
    let event = sent.event::<EntriesClaimed>();
    assert_eq!(
        (
            event.range.count,
            event.bonus_entries,
            event.entries_claimed
        ),
        (1 + BONUS, BONUS, MAX_ENTRY_CAP)
    );

    // An NFT that completes a set is proved like one that is an entry: a
    // look-alike fails its rule, and a Piggy that its seller entered is out
    // of the raffle.
    let look_alike = claims.look_alike(LookAlike {
        symbol: Some("PSGX"),
        ..LookAlike::default()
    });
    assert_eq!(
        claims.refused(&[look_alike, girl.clone()]),
        u32::from(RaffleError::MembershipRuleNotMet)
    );
    let seller = claims.holder();
    let sellers = claims.piggy_of(SOL_GANG, &seller.pubkey());
    claims.claim_by(&seller, std::slice::from_ref(&sellers));
    let used = claims.buy(&seller, &sellers);
    assert_eq!(
        claims.refused(&[used, girl.clone()]),
        u32::from(RaffleError::NftAlreadyEntered)
    );
    assert_eq!(claims.position(), at_the_cap.1);
    assert_eq!(claims.receipt(&girl), None);

    // The two that complete it, in either order: here the Piggy of Girl
    // Gang's first.
    let sent = claims.claim(&[girl.clone(), sol.clone()]);
    let event = sent.event::<EntriesClaimed>();
    assert_eq!(
        (
            event.range.count,
            event.bonus_entries,
            event.entries_claimed
        ),
        (BONUS, BONUS, MAX_ENTRY_CAP)
    );
    assert_eq!(event.nfts, [girl.mint, sol.mint]);
    assert_eq!(claims.receipt(&sol).unwrap().wallet, wallet);
}

/// A claim can use up the wallet's allowance and complete the set in one:
/// as many of its NFTs as the allowance has left are entries, and the ones
/// that complete the set come on top of them. Which NFT stands where in
/// the claim makes no difference: each wallet here sends the same four in
/// another order.
#[test]
fn a_claim_fills_the_cap_and_completes_the_set_past_it() {
    let mut claims = Claims::new();
    let receipt_rent = rent(&claims.test, EntryReceipt::SPACE);
    // Where each of the four stands: two pigs, a Piggy of SOL Gang's and
    // one of Girl Gang's.
    let orders = [[0, 1, 2, 3], [2, 3, 0, 1], [2, 0, 3, 1], [3, 1, 0, 2]];
    let mut start = 0;

    for order in orders {
        let holder = claims.holder();
        let wallet = holder.pubkey();
        // Eight pigs entered: an allowance of two.
        let entered: Vec<Nft> = (0..8).map(|_| claims.pig_of(&wallet)).collect();
        claims.claim_by(&holder, &entered);
        start += 8;
        let four = [
            claims.pig_of(&wallet),
            claims.pig_of(&wallet),
            claims.piggy_of(SOL_GANG, &wallet),
            claims.piggy_of(GIRL_GANG, &wallet),
        ];
        let claim = order.map(|place: usize| four[place].clone());
        // A fifth is one to spare, wherever it stands.
        let spare = claims.pig_of(&wallet);
        for with_a_spare in [
            [&claim[..], std::slice::from_ref(&spare)].concat(),
            [std::slice::from_ref(&spare), &claim[..]].concat(),
        ] {
            assert_eq!(
                claims.refused_by(&holder, &with_a_spare),
                u32::from(RaffleError::EntryCapExceeded)
            );
        }
        let lamports_before = claims.test.lamports(&wallet);

        let sent = claims.claim_by(&holder, &claim);

        // Two entries, which take the wallet to its cap, and the bonus.
        assert_eq!(
            sent.event::<EntriesClaimed>(),
            EntriesClaimed {
                raffle: claims.raffle,
                wallet,
                range: EntryRange {
                    start,
                    count: 2 + BONUS
                },
                bonus_entries: BONUS,
                entries_claimed: MAX_ENTRY_CAP,
                collections_seen: FULL_GANG,
                bonus_awarded: true,
                total_entries: start + 2 + u32::from(BONUS),
                nfts: claim.iter().map(|nft| nft.mint).collect(),
            },
            "{order:?}"
        );
        start += 2 + u32::from(BONUS);
        // A receipt for each of the four, entry or not.
        for nft in &claim {
            assert_eq!(claims.receipt(nft).unwrap().wallet, wallet);
        }
        assert_eq!(
            lamports_before - claims.test.lamports(&wallet),
            4 * receipt_rent
        );
        assert_eq!(claims.receipt(&spare), None);
        let position = claims.position_of(&wallet).unwrap();
        assert_eq!(position.ranges().len(), 2);
        assert_eq!(position.allowance(MAX_ENTRY_CAP), 0);
    }
    // Four wallets with thirteen entries each, a position each and twelve
    // receipts each.
    assert_eq!(claims.counts(), (4 * 13, 4 * 13));
}

/// A row of the spec's worked examples (§5), as docs/instructions.md lists
/// it: the wallet, and the spec's "Per-NFT", "Bonus", "Total" and "Txs".
struct WorkedExample {
    wallet: &'static str,
    per_nft: u8,
    bonus: u8,
    total: u32,
    transactions: usize,
}

const WORKED_EXAMPLES: [WorkedExample; 6] = [
    WorkedExample {
        wallet: "holds 3 SOL Gang",
        per_nft: 3,
        bonus: 0,
        total: 3,
        transactions: 1,
    },
    WorkedExample {
        wallet: "holds 200 Piggy Gang",
        per_nft: 10,
        bonus: 0,
        total: 10,
        transactions: 2,
    },
    WorkedExample {
        wallet: "holds 4 SOL Gang, 3 Girl Gang and 2 Piggy Gang",
        per_nft: 9,
        bonus: 3,
        total: 12,
        transactions: 2,
    },
    WorkedExample {
        wallet: "holds 120 SOL Gang, 40 Girl Gang and 40 Piggy Gang",
        per_nft: 10,
        bonus: 3,
        total: 13,
        transactions: 2,
    },
    WorkedExample {
        wallet: "entered 10 SOL Gang, then buys 1 Girl Gang and 1 Piggy Gang",
        per_nft: 10,
        bonus: 3,
        total: 13,
        transactions: 3,
    },
    WorkedExample {
        wallet: "holds 10 pigs, 3 of which their seller entered",
        per_nft: 7,
        bonus: 0,
        total: 7,
        transactions: 2,
    },
];

/// The spec's worked examples (§5), under its cap of 10 and its bonus of 3:
/// each row's wallet enters what the row says, in the row's number of
/// transactions, and has the row's per-NFT entries, bonus and total. A
/// transaction takes up to six NFTs here, as the spec counted, though the
/// program takes more (docs/instructions.md, section 8).
///
/// The wallets share one raffle: their entries are the raffle's, one index
/// each, and every account is counted.
#[test]
fn the_specs_worked_examples_reproduce() {
    let mut claims = Claims::new();
    let raffle = claims.stored_raffle();
    assert_eq!((raffle.entry_cap, raffle.full_gang_bonus), (10, 3));
    let exceeded = u32::from(RaffleError::EntryCapExceeded);
    let already = u32::from(RaffleError::NftAlreadyEntered);
    // The wallet claims with each of `transactions` in turn, and every NFT
    // of them has its receipt. The bonus entries that the claims' events
    // add up to.
    let claim_each = |claims: &mut Claims, transactions: &[&[Nft]]| -> u8 {
        let wallet = claims.wallet.pubkey();
        let mut bonus = 0;
        for nfts in transactions {
            let sent = claims.claim(nfts);
            bonus += sent.event::<EntriesClaimed>().bonus_entries;
            for nft in *nfts {
                assert_eq!(claims.receipt(nft).unwrap().wallet, wallet);
            }
        }
        bonus
    };
    let piggies = |claims: &mut Claims, rule_index: u8, count: usize| -> Vec<Nft> {
        (0..count).map(|_| claims.piggy(rule_index)).collect()
    };
    // Holds the wallet to its row, by what its position holds and by the
    // `bonus` that its claims' events added up to, and the row to the
    // document's. The next row has a wallet of its own.
    let mut wallets = Vec::new();
    let mut row_is = |claims: &mut Claims, row: usize, bonus: u8| {
        let example = &WORKED_EXAMPLES[row];
        let wallet = example.wallet;
        let position = claims.position().unwrap();
        // A range for each transaction, and the total is what they hold.
        let total: u32 = position
            .ranges()
            .iter()
            .map(|range| u32::from(range.count))
            .sum();
        assert_eq!(position.entries_claimed, example.per_nft, "{wallet}");
        assert_eq!(bonus, example.bonus, "{wallet}");
        assert_eq!(position.bonus_awarded, example.bonus > 0, "{wallet}");
        assert_eq!(total, example.total, "{wallet}");
        assert_eq!(
            total,
            u32::from(example.per_nft) + u32::from(example.bonus),
            "{wallet}"
        );
        assert_eq!(position.ranges().len(), example.transactions, "{wallet}");
        let documented = format!(
            "| {wallet} | {} | {} | {} |",
            example.per_nft, example.bonus, example.total
        );
        assert!(INSTRUCTIONS.contains(&documented), "{documented}");

        wallets.push(claims.wallet.pubkey());
        claims.wallet = claims.test.stranger();
    };

    // 3 SOL Gang: the simple case, in one transaction.
    let sol = piggies(&mut claims, SOL_GANG, 3);
    let bonus = claim_each(&mut claims, &[&sol]);
    row_is(&mut claims, 0, bonus);

    // 200 Piggy Gang: a whale, capped. The service picks the first ten in
    // mint order: twelve stand for the 200 here, and the eleventh is past
    // the cap, with or without the twelfth.
    let pigs = claims.pigs(12);
    let bonus = claim_each(&mut claims, &[&pigs[..6], &pigs[6..10]]);
    for more in [&pigs[10..11], &pigs[10..]] {
        assert_eq!(claims.refused(more), exceeded);
    }
    row_is(&mut claims, 1, bonus);

    // 4 SOL + 3 Girl + 2 Gang: the Full Gang set under the cap. The bonus
    // comes with the second transaction, which brings the third collection.
    let (sol, girl, pigs) = (
        piggies(&mut claims, SOL_GANG, 4),
        piggies(&mut claims, GIRL_GANG, 3),
        claims.pigs(2),
    );
    let (first, second) = (
        [&sol[..], &girl[..2]].concat(),
        [&girl[2..], &pigs[..]].concat(),
    );
    let bonus = claim_each(&mut claims, &[&first, &second]);
    row_is(&mut claims, 2, bonus);

    // 120 SOL + 40 Girl + 40 Gang: the most a wallet can have. The first
    // ten in mint order are SOL Gang's here, which leaves the service two
    // collections to complete: a pig of each, past the cap, behind the last
    // four of the ten. An eleventh Piggy of SOL Gang's is one too many next
    // to them, and after them.
    let sol = piggies(&mut claims, SOL_GANG, 11);
    let completing = [claims.piggy(GIRL_GANG), claims.pig()];
    let last = [&sol[6..10], &completing[..]].concat();
    let one_too_many = [&sol[6..], &completing[..]].concat();
    let first = claim_each(&mut claims, &[&sol[..6]]);
    assert_eq!(claims.refused(&one_too_many), exceeded);
    let second = claim_each(&mut claims, &[&last]);
    assert_eq!((first, second), (0, 3));
    assert_eq!(claims.refused(&sol[10..]), exceeded);
    row_is(&mut claims, 3, first + second);

    // 10 SOL entered, then buys 1 Girl + 1 Gang: at the cap, the two that
    // it buys complete the set in a third transaction, for the bonus and
    // no entry of their own (spec E-E16).
    let sol = piggies(&mut claims, SOL_GANG, 10);
    let seller = claims.holder();
    let for_sale = [
        claims.piggy_of(GIRL_GANG, &seller.pubkey()),
        claims.pig_of(&seller.pubkey()),
    ];
    let entered = claim_each(&mut claims, &[&sol[..6], &sol[6..]]);
    let at_the_cap = claims.position().unwrap();
    assert_eq!(
        (
            entered,
            at_the_cap.entries_claimed,
            at_the_cap.allowance(10)
        ),
        (0, 10, 0)
    );
    let bought = for_sale.map(|nft| claims.buy(&seller, &nft));
    let bonus = claim_each(&mut claims, &[&bought]);
    assert_eq!(
        claims.position().unwrap().ranges().last(),
        Some(&EntryRange {
            start: claims.counts().0 - 3,
            count: 3
        })
    );
    row_is(&mut claims, 4, bonus);

    // 10 pigs, 3 already used by their seller: the three are out of the
    // raffle, and take nothing off the wallet's own allowance (spec E-E2).
    let seller = claims.holder();
    let used: Vec<Nft> = (0..3).map(|_| claims.pig_of(&seller.pubkey())).collect();
    claims.claim_by(&seller, &used);
    let used: Vec<Nft> = used.iter().map(|pig| claims.buy(&seller, pig)).collect();
    let fresh = claims.pigs(7);
    assert_eq!(claims.refused(&[&used[..], &fresh[..]].concat()), already);
    let bonus = claim_each(&mut claims, &[&fresh[..4], &fresh[4..]]);
    assert_eq!(claims.position().unwrap().allowance(10), 3);
    row_is(&mut claims, 5, bonus);
    assert_eq!(wallets.len(), WORKED_EXAMPLES.len());
    wallets.push(seller.pubkey());

    // The six wallets and the seller of the last row hold every entry of
    // the raffle between them, each index once.
    let positions: Vec<EntryPosition> = wallets
        .iter()
        .map(|wallet| claims.position_of(wallet).unwrap())
        .collect();
    let (total_entries, open_entry_accounts) = claims.counts();
    assert_eq!(total_entries, 3 + 10 + 12 + 13 + 13 + 7 + 3);
    for index in 0..total_entries {
        let holders = positions
            .iter()
            .filter(|position| position.holds_entry(index))
            .count();
        assert_eq!(holders, 1, "{index}");
    }
    assert!(!positions
        .iter()
        .any(|position| position.holds_entry(total_entries)));
    // Seven positions, and a receipt for each NFT that was entered: the
    // bonus is no account.
    let receipts = 3 + 10 + 9 + 12 + 12 + 7 + 3;
    assert_eq!(open_entry_accounts, 7 + receipts);
}

/// Spec D14 and E-A2: the bonus is the raffle's own, the config's when the
/// raffle was created, and a claim reads no other. A config whose bonus
/// changes afterwards changes no raffle that exists, and the raffles
/// created after the change add the new one. The bonus comes on top of any
/// cap: a GM raffle's one entry too.
///
/// A raffle whose bonus is zero still has a set to complete, which then
/// adds nothing: at the cap, the claim that completes it adds no entry at
/// all, and no range.
#[test]
fn the_bonus_is_the_raffles_own() {
    let mut claims = Claims::new();
    let deployer = claims.deployer.insecure_clone();
    let wallet = claims.wallet.insecure_clone();
    let first = claims.raffle;
    let with_bonus = |claims: &mut Claims, full_gang_bonus: u8| {
        let update = ConfigUpdate {
            full_gang_bonus: Some(full_gang_bonus),
            ..ConfigUpdate::default()
        };
        claims
            .test
            .send(&[update_config(deployer.pubkey(), update)], &[&deployer]);
    };
    let raffle_with = |claims: &mut Claims, nonce, entry_cap, full_gang_bonus| {
        let terms = RaffleTerms {
            entry_cap,
            full_gang_bonus,
            ..terms(NOW)
        };
        raffle_on(&mut claims.test, &deployer, nonce, &terms)
    };

    // The config's bonus goes from three to five, and then to none, with a
    // raffle created under each: the last two are GM raffles, with a cap of
    // one.
    with_bonus(&mut claims, 5);
    let five = raffle_with(&mut claims, NONCE + 1, 10, 5);
    let gm = raffle_with(&mut claims, NONCE + 2, 1, 5);
    with_bonus(&mut claims, 0);
    let none = raffle_with(&mut claims, NONCE + 3, 1, 0);
    assert_eq!(claims.test.config().full_gang_bonus, 0);
    let bonuses =
        [first, five, gm, none].map(|raffle| claims.test.raffle(&raffle).unwrap().full_gang_bonus);
    assert_eq!(bonuses, [BONUS, 5, 5, 0]);

    let gang = [
        claims.piggy(SOL_GANG),
        claims.piggy(GIRL_GANG),
        claims.pig(),
    ];
    let claim = |claims: &mut Claims, raffle, nfts: &[Nft]| {
        let sent = claims
            .test
            .send(&[claim_entries(wallet.pubkey(), raffle, nfts)], &[&wallet]);
        sent.event::<EntriesClaimed>()
    };

    // The same set in each raffle with a cap of ten: three entries, and
    // the raffle's own bonus.
    for (raffle, bonus) in [(first, BONUS), (five, 5)] {
        let event = claim(&mut claims, raffle, &gang);
        assert_eq!(
            (event.range, event.bonus_entries, event.bonus_awarded),
            (
                EntryRange {
                    start: 0,
                    count: 3 + bonus
                },
                bonus,
                true
            )
        );
        assert_eq!(event.total_entries, 3 + u32::from(bonus));
    }

    // A GM raffle: one entry, and the bonus on top of it, in one claim.
    // The two NFTs past the cap have their receipts.
    let event = claim(&mut claims, gm, &gang);
    assert_eq!(
        (
            event.range.count,
            event.bonus_entries,
            event.entries_claimed
        ),
        (1 + 5, 5, 1)
    );
    for nft in &gang {
        assert!(claims.test.entry_receipt(&gm, &nft.mint).is_some());
    }
    let stored = claims.test.raffle(&gm).unwrap();
    assert_eq!((stored.total_entries, stored.open_entry_accounts), (6, 4));
    // Or in two: the entry, and then the set for the bonus alone.
    let other = claims.holder();
    let theirs = [
        claims.pig_of(&other.pubkey()),
        claims.piggy_of(SOL_GANG, &other.pubkey()),
        claims.piggy_of(GIRL_GANG, &other.pubkey()),
    ];
    let their_claim = |claims: &mut Claims, raffle, nfts: &[Nft]| {
        try_claim(&mut claims.test, &other, raffle, nfts)
    };
    assert_eq!(their_claim(&mut claims, gm, &theirs[..1]), Ok(()));
    assert_eq!(
        their_claim(&mut claims, gm, &theirs[1..2]),
        Err(u32::from(RaffleError::EntryCapExceeded))
    );
    assert_eq!(their_claim(&mut claims, gm, &theirs[1..]), Ok(()));
    let position = claims.test.entry_position(&gm, &other.pubkey()).unwrap();
    assert_eq!(
        position.ranges(),
        [
            EntryRange { start: 6, count: 1 },
            EntryRange { start: 7, count: 5 }
        ]
    );

    // No bonus: the wallet's one entry, and then the set, which is marked
    // and adds nothing. The claim's range is empty, the position gains
    // none, and the raffle counts the two receipts and no entry.
    let event = claim(&mut claims, none, &gang[..1]);
    assert_eq!((event.range.count, event.bonus_awarded), (1, false));
    let event = claim(&mut claims, none, &gang[1..]);
    assert_eq!(
        event,
        EntriesClaimed {
            raffle: none,
            wallet: wallet.pubkey(),
            range: EntryRange { start: 1, count: 0 },
            bonus_entries: 0,
            entries_claimed: 1,
            collections_seen: FULL_GANG,
            bonus_awarded: true,
            total_entries: 1,
            nfts: vec![gang[1].mint, gang[2].mint],
        }
    );
    let position = claims.test.entry_position(&none, &wallet.pubkey()).unwrap();
    assert_eq!(position.ranges(), [EntryRange { start: 0, count: 1 }]);
    assert!(position.bonus_awarded);
    let stored = claims.test.raffle(&none).unwrap();
    assert_eq!((stored.total_entries, stored.open_entry_accounts), (1, 4));
}

// The raffle's counts.

/// Spec E-D9: the raffle's counts are checked. `total_entries` can't come
/// near a `u32` with 25,000 Piggies, and no instruction writes it but a
/// claim, so the counts are written into the account here. A raffle that
/// has room for a claim's entries takes it, to the last index there is, and
/// one that hasn't refuses it and stays as it was: a count that wrapped
/// would hand out indexes that a wallet already holds.
#[test]
fn a_raffle_whose_counts_are_full_takes_no_further_claim() {
    let mut claims = Claims::new();
    let full = u32::from(RaffleError::RaffleFull);
    let with_counts = |claims: &mut Claims, total_entries, open_entry_accounts| {
        let raffle = Raffle {
            total_entries,
            open_entry_accounts,
            ..claims.stored_raffle()
        };
        let data = stored(&raffle);
        edit(&mut claims.test, &claims.raffle, |account| {
            account.data = data
        });
    };
    let pigs = claims.pigs(5);

    // Room for one entry, and a claim of two.
    with_counts(&mut claims, u32::MAX - 1, 0);
    assert_eq!(claims.refused(&pigs[..2]), full);
    assert_eq!(claims.counts(), (u32::MAX - 1, 0));
    assert!(claims.nothing_at(&claims.wallet.pubkey(), &pigs));
    // A claim of one: the last index.
    let sent = claims.claim(&pigs[..1]);
    assert_eq!(
        sent.event::<EntriesClaimed>().range,
        EntryRange {
            start: u32::MAX - 1,
            count: 1
        }
    );
    assert_eq!(claims.counts(), (u32::MAX, 2));
    assert!(claims.position().unwrap().holds_entry(u32::MAX - 1));
    assert_eq!(claims.refused(&pigs[1..2]), full);

    // Room for the entries, and for one account less than the claim opens:
    // a receipt for a wallet that has its position, and both for one that
    // hasn't.
    with_counts(&mut claims, 1, u32::MAX);
    assert_eq!(claims.refused(&pigs[1..2]), full);
    let other = claims.holder();
    let theirs = claims.pig_of(&other.pubkey());
    with_counts(&mut claims, 1, u32::MAX - 1);
    assert_eq!(
        claims.refused_by(&other, std::slice::from_ref(&theirs)),
        full
    );
    assert!(claims.nothing_at(&other.pubkey(), &[theirs]));
    claims.claim(&pigs[1..2]);
    assert_eq!(claims.counts(), (2, u32::MAX));

    // The bonus is entries like the rest, and counted like them. A set
    // whose three NFTs fit and whose bonus doesn't is refused whole, and one
    // that fits with its bonus takes the last index there is.
    let gang = [
        claims.piggy_of(SOL_GANG, &other.pubkey()),
        claims.piggy_of(GIRL_GANG, &other.pubkey()),
        claims.pig_of(&other.pubkey()),
    ];
    let with_the_bonus = 3 + u32::from(BONUS);
    with_counts(&mut claims, u32::MAX - with_the_bonus + 1, 0);
    assert_eq!(claims.refused_by(&other, &gang), full);
    assert!(claims.nothing_at(&other.pubkey(), &gang));
    with_counts(&mut claims, u32::MAX - with_the_bonus, 0);
    let sent = claims.claim_by(&other, &gang);
    let event = sent.event::<EntriesClaimed>();
    assert_eq!(
        (event.range.count, event.bonus_entries, event.total_entries),
        (6, BONUS, u32::MAX)
    );
    assert!(claims
        .position_of(&other.pubkey())
        .unwrap()
        .holds_entry(u32::MAX - 1));
}

// What makes an NFT a Piggy.

/// Spec E-E5, holder-proof §7: a look-alike fails its rule, whichever part
/// of the rule it misses. Each of these is an NFT of the wallet's that the
/// Token Metadata program made, with one thing about it that no Piggy has.
#[test]
fn a_look_alike_fails_its_rule() {
    let mut claims = Claims::new();
    let stranger = claims.test.stranger();
    let not_met = u32::from(RaffleError::MembershipRuleNotMet);

    // Another symbol, under the rule's creator and update authority.
    let other_symbol = claims.look_alike(LookAlike {
        symbol: Some("PSGX"),
        ..LookAlike::default()
    });
    assert_eq!(claims.refused(&[other_symbol]), not_met);

    // Another update authority, with the creator verified and the symbol.
    let other_authority = claims.look_alike(LookAlike {
        update_authority: Some(&stranger),
        ..LookAlike::default()
    });
    assert_eq!(claims.refused(&[other_authority]), not_met);

    // Honorary Piggy 1 (holder-proof §3): the creator verified, as its own
    // update authority, and a symbol of its own.
    let creator = claims.creator.insecure_clone();
    claims
        .test
        .svm
        .airdrop(&creator.pubkey(), 1_000_000_000)
        .unwrap();
    let honorary = claims.look_alike(LookAlike {
        symbol: Some("HPSG"),
        update_authority: Some(&creator),
        ..LookAlike::default()
    });
    assert_eq!(claims.refused(&[honorary]), not_met);

    // Pig Mud: the same update authority, and another creator verified.
    let mud = claims.look_alike(LookAlike {
        creator: Some(&stranger),
        ..LookAlike::default()
    });
    assert_eq!(claims.refused(&[mud]), not_met);
}

/// The verified flag is the one thing a look-alike can't give itself: Token
/// Metadata sets it with the creator's signature, and with nothing else
/// (holder-proof §4). An NFT that names the creator, with the rule's update
/// authority and symbol, is no Piggy until the creator signs for it: what
/// mainnet's #293 and #835 are.
#[test]
fn the_creators_signature_is_what_makes_a_piggy() {
    let mut claims = Claims::new();
    let unverified = claims.look_alike(LookAlike {
        unverified: true,
        ..LookAlike::default()
    });
    let named = metadata(&claims.test, &unverified.mint).creators.unwrap();
    assert_eq!(
        (named[0].address, named[0].verified),
        (claims.creator.pubkey(), false)
    );

    assert_eq!(
        claims.refused(std::slice::from_ref(&unverified)),
        u32::from(RaffleError::MembershipRuleNotMet)
    );

    let creator = claims.creator.insecure_clone();
    let verify = VerifyCreatorV1Builder::new()
        .authority(creator.pubkey())
        .metadata(unverified.accounts[1])
        .instruction();
    claims.test.send(&[verify], &[&creator]);

    claims.claim(&[unverified]);
}

/// SOL Gang and Girl Gang have one creator and one update authority, and
/// their symbols tell them apart (holder-proof §5). A Piggy is claimed under
/// its own collection's rule: the other's would set the wrong bit of the
/// Full Gang set.
#[test]
fn a_piggy_is_claimed_under_its_own_collections_rule() {
    let mut claims = Claims::new();
    let (sol, girl) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));
    let under = |rule_index, nft: &Nft| Nft {
        rule_index,
        ..nft.clone()
    };

    for misfiled in [under(GIRL_GANG, &sol), under(SOL_GANG, &girl)] {
        assert_eq!(
            claims.refused(&[misfiled]),
            u32::from(RaffleError::MembershipRuleNotMet)
        );
    }

    claims.claim(&[sol, girl]);
}

/// Holder-proof §4: the metadata is Token Metadata's account for the mint
/// that the token account names. The claim doesn't derive its address: the
/// program that owns the account, its key and the mint it names make it that
/// mint's metadata, and each of the three is checked.
#[test]
fn the_metadata_is_the_nfts_own() {
    let mut claims = Claims::new();
    let (nft, other) = (claims.piggy(SOL_GANG), claims.piggy(SOL_GANG));
    let (token, metadata_address) = (nft.accounts[0], nft.accounts[1]);
    let with_metadata = |address| Nft {
        accounts: vec![token, address],
        ..nft.clone()
    };
    let invalid = u32::from(RaffleError::InvalidNftMetadata);

    // Another Piggy's metadata, next to this one's token account.
    assert_eq!(claims.refused(&[with_metadata(other.accounts[1])]), invalid);

    // A copy of the metadata, byte for byte, that Token Metadata doesn't own:
    // anyone can make one.
    let copy = Keypair::new().pubkey();
    let account = Account {
        owner: system_program::ID,
        ..claims.test.svm.get_account(&metadata_address).unwrap()
    };
    claims.test.svm.set_account(copy, account).unwrap();
    assert_eq!(claims.refused(&[with_metadata(copy)]), invalid);

    // An account of Token Metadata's for the same mint that is no metadata:
    // the NFT's master edition.
    let edition = MasterEdition::find_pda(&nft.mint).0;
    assert_eq!(
        claims.test.svm.get_account(&edition).unwrap().owner,
        mpl_token_metadata::ID
    );
    assert_eq!(claims.refused(&[with_metadata(edition)]), invalid);

    // The mint itself, and an address with nothing at it.
    assert_eq!(claims.refused(&[with_metadata(nft.mint)]), invalid);
    assert_eq!(
        claims.refused(&[with_metadata(Keypair::new().pubkey())]),
        invalid
    );

    claims.claim(&[nft]);
}

/// Spec E-E5: a print of a Piggy is no Piggy. Whoever holds an NFT that can
/// be printed prints editions of it, alone. Token Metadata copies the NFT's
/// creators onto each, their verified flags included, and takes any address
/// as the print's update authority, without that address signing. So a print
/// has the creator verified, the rule's update authority and its symbol, and
/// it is a mint of its own: without this it would be one more Piggy for each
/// edition its holder prints. What tells it from a Piggy is the token
/// standard that Token Metadata gives every print, which its own update
/// authority can't take off again.
///
/// A Piggy whose master edition prints nothing has no print. The fixture
/// set's stand-ins are such, and the program doesn't rely on it.
#[test]
fn a_print_of_a_piggy_is_no_piggy() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let rules_authority = claims.test.payer.insecure_clone();
    let original = piggy_with(
        &mut claims.test,
        Piggy {
            symbol: "PSG",
            creator: &claims.creator,
            verified: true,
            update_authority: &rules_authority,
            owner: wallet.pubkey(),
            print_supply: 5,
        },
    );
    let not_met = u32::from(RaffleError::MembershipRuleNotMet);
    // The three things a rule asks, and an edition's token standard.
    let has_what_the_rule_asks = |claims: &Claims, print: &Pubkey| {
        let printed = metadata(&claims.test, print);
        let first = &printed.creators.as_ref().unwrap()[0];
        assert_eq!(
            (first.address, first.verified),
            (claims.creator.pubkey(), true)
        );
        assert_eq!(printed.update_authority, rules_authority.pubkey());
        assert_eq!(printed.symbol.trim_end_matches('\0'), "PSG");
        assert_eq!(
            printed.token_standard,
            Some(TokenStandard::NonFungibleEdition)
        );
    };

    // Printed under the rule's update authority, which signs nothing: only
    // the holder does.
    let print = print_edition_under(
        &mut claims.test,
        &wallet,
        original,
        1,
        rules_authority.pubkey(),
    );
    has_what_the_rule_asks(&claims, &print);
    assert_eq!(
        claims.refused(&[Nft::token(SOL_GANG, &wallet.pubkey(), &print)]),
        not_met
    );

    // Printed under the holder's own key, the holder is the print's update
    // authority, and still can't make it anything but an edition.
    let own = print_edition_under(&mut claims.test, &wallet, original, 2, wallet.pubkey());
    let unmark = update_token_standard(own, wallet.pubkey(), TokenStandard::NonFungible);
    let failed = fail(&mut claims.test, &[unmark], &[&wallet]);
    assert_eq!(failed_program(&failed), mpl_token_metadata::ID);
    // Token Metadata's `InvalidTokenStandard`.
    assert_eq!(custom_error(&failed), 135);
    let set = set_token_standard(own, wallet.pubkey());
    claims.test.send(&[set], &[&wallet]);
    assert_eq!(
        metadata(&claims.test, &own).token_standard,
        Some(TokenStandard::NonFungibleEdition)
    );
    // It hands the print on to the rule's update authority, which doesn't
    // sign for that either.
    let hand_over = hand_update_authority(own, wallet.pubkey(), rules_authority.pubkey());
    claims.test.send(&[hand_over], &[&wallet]);
    has_what_the_rule_asks(&claims, &own);
    assert_eq!(
        claims.refused(&[Nft::token(SOL_GANG, &wallet.pubkey(), &own)]),
        not_met
    );

    // The Piggy itself is one, whatever was printed from it.
    claims.claim(&[Nft::token(SOL_GANG, &wallet.pubkey(), &original)]);
}

// Who holds an NFT.

/// Spec §6 and E-E4: a wallet claims with the NFTs it holds, and with no
/// other. A token account of somebody else's is theirs to claim with, and an
/// NFT that was sold leaves its seller an empty account.
#[test]
fn a_wallet_claims_with_the_nfts_it_holds_and_no_other() {
    let mut claims = Claims::new();
    let other = claims.test.stranger();
    let mint = piggy(&mut claims.test, &claims.creator, "PSG", other.pubkey());
    let theirs = Nft::token(SOL_GANG, &other.pubkey(), &mint);

    // Another wallet's Piggy, in that wallet's own token account.
    assert_eq!(
        claims.refused(std::slice::from_ref(&theirs)),
        u32::from(RaffleError::NftNotHeld)
    );
    let by_its_holder = claim_entries(other.pubkey(), claims.raffle, &[theirs]);
    claims.test.send(&[by_its_holder], &[&other]);

    // The wallet's own Piggy, sold: the token is the buyer's, and the
    // wallet's account holds none.
    let sold = claims.piggy(SOL_GANG);
    let create = create_associated_token_account(&claims.test, &sold.mint, &other.pubkey());
    claims.test.send(&[create], &[]);
    claims.move_nft(
        sold.mint,
        get_associated_token_address(&other.pubkey(), &sold.mint),
    );
    assert_eq!(claims.test.tokens(&sold.accounts[0]), 0);

    assert_eq!(
        claims.refused(std::slice::from_ref(&sold)),
        u32::from(RaffleError::NftNotHeld)
    );
    let bought = Nft::token(SOL_GANG, &other.pubkey(), &sold.mint);
    let by_the_buyer = claim_entries(other.pubkey(), claims.raffle, &[bought]);
    claims.test.send(&[by_the_buyer], &[&other]);
}

/// Spec §6 and E-E4: an NFT that a delegate can move doesn't count, although
/// it is still in its owner's account. A listing that takes no escrow leaves
/// it there, with the marketplace as its delegate. The owner takes the
/// delegate away and claims, which one transaction can do.
#[test]
fn a_delegated_nft_does_not_count_until_its_owner_revokes() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let nft = claims.piggy(SOL_GANG);
    let token_account = nft.accounts[0];
    let marketplace = Keypair::new().pubkey();
    let list = approve(token_account, wallet.pubkey(), marketplace, 1);
    claims.test.send(&[list], &[&wallet]);
    // The wallet still holds the token.
    let listed = claims.test.token_account(&token_account).unwrap();
    assert_eq!((listed.owner, listed.amount), (wallet.pubkey(), 1));

    assert_eq!(
        claims.refused(std::slice::from_ref(&nft)),
        u32::from(RaffleError::NftDelegatedOrFrozen)
    );

    let delist = revoke(token_account, wallet.pubkey());
    let claim = claims.instruction(std::slice::from_ref(&nft));
    claims.test.send(&[delist, claim], &[&wallet]);
    assert!(claims.receipt(&nft).is_some());

    // A delegate without an allowance moves nothing, and is no obstacle.
    // Token Metadata doesn't freeze the account for one either.
    let other = claims.piggy(SOL_GANG);
    let token_account = other.accounts[0];
    let idle = claims.test.stranger();
    let approve_nothing = approve(token_account, wallet.pubkey(), idle.pubkey(), 0);
    claims.test.send(&[approve_nothing], &[&wallet]);
    let approved = claims.test.token_account(&token_account).unwrap();
    assert_eq!(
        (approved.delegate, approved.delegated_amount),
        (Some(idle.pubkey()).into(), 0)
    );
    let freeze = freeze_delegated(other.mint, token_account, idle.pubkey());
    assert!(claims.test.try_send(&[freeze], &[&idle]).is_err());
    claims.claim(&[other]);
}

/// Spec E-E4: an NFT that is frozen in its owner's account doesn't count.
/// Token Metadata freezes an NFT's account for its delegate, which is how one
/// is staked or locked without leaving the wallet. Thawed and without its
/// delegate, it counts again.
#[test]
fn a_frozen_nft_does_not_count() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let nft = claims.piggy(SOL_GANG);
    let token_account = nft.accounts[0];
    let staking = claims.test.stranger();
    let frozen = u32::from(RaffleError::NftDelegatedOrFrozen);
    let stake = [
        approve(token_account, wallet.pubkey(), staking.pubkey(), 1),
        freeze_delegated(nft.mint, token_account, staking.pubkey()),
    ];
    claims.test.send(&stake, &[&wallet, &staking]);
    assert!(claims
        .test
        .token_account(&token_account)
        .unwrap()
        .is_frozen());

    assert_eq!(claims.refused(std::slice::from_ref(&nft)), frozen);

    // Thawed, the staking program is still its delegate.
    let thaw = thaw_delegated(nft.mint, token_account, staking.pubkey());
    claims.test.send(&[thaw], &[&staking]);
    assert_eq!(claims.refused(std::slice::from_ref(&nft)), frozen);

    let unstake = revoke(token_account, wallet.pubkey());
    claims.test.send(&[unstake], &[&wallet]);
    claims.claim(&[nft]);

    // A programmable NFT's token account is frozen for as long as it exists
    // (registries §11, Q1). No Piggy is one.
    let programmable = programmable_nft(&mut claims.test, wallet.pubkey());
    assert_eq!(
        claims.refused(&[Nft::token(SOL_GANG, &wallet.pubkey(), &programmable)]),
        frozen
    );
}

/// Holder-proof §4: an NFT is held in a token account of the classic Token
/// program. Nothing else in that account's place holds one.
#[test]
fn an_nft_is_held_in_a_token_account_of_the_classic_token_program() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);
    let with_token = |address| Nft {
        accounts: vec![address, nft.accounts[1]],
        ..nft.clone()
    };
    let invalid = u32::from(RaffleError::InvalidTokenAccount);

    // The same bytes under Token-2022, which keeps a plain token account in
    // them.
    let token_2022 = Keypair::new().pubkey();
    let account = Account {
        owner: anchor_spl::token_2022::ID,
        ..claims.test.svm.get_account(&nft.accounts[0]).unwrap()
    };
    claims.test.svm.set_account(token_2022, account).unwrap();
    assert_eq!(claims.refused(&[with_token(token_2022)]), invalid);

    // The NFT's mint, which the Token program owns too: a claim that passed
    // each NFT's mint first, as the design once had it, fails here.
    assert_eq!(claims.refused(&[with_token(nft.mint)]), invalid);
    // The wallet itself, and an address with nothing at it.
    assert_eq!(
        claims.refused(&[with_token(claims.wallet.pubkey())]),
        invalid
    );
    assert_eq!(
        claims.refused(&[with_token(Keypair::new().pubkey())]),
        invalid
    );
    // The two accounts the wrong way round.
    let reversed = Nft {
        accounts: vec![nft.accounts[1], nft.accounts[0]],
        ..nft.clone()
    };
    assert_eq!(claims.refused(&[reversed]), invalid);

    claims.claim(&[nft]);
}

// A Core asset.

/// Holder-proof §4: a Core asset is a Piggy when its update authority is the
/// rule's collection, and its owner claims with it. The claim brings the
/// asset and its receipt, and nothing else: no token account, and not the
/// collection. The asset's own address is the NFT: what its receipt derives
/// from, and what the event names.
#[test]
fn a_wallet_claims_with_a_core_asset_of_the_rules_collection() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let pig = claims.pig();
    // As mpl-core made it: the wallet's, of the collection, and without a
    // plugin of its own, as every pig of Piggy Gang's is (prize escrow §3).
    let made = core_asset_at(&claims.test, &pig.mint);
    assert_eq!(made.base.owner, wallet);
    assert_eq!(
        made.base.update_authority,
        UpdateAuthority::Collection(claims.collection)
    );
    assert!(made.plugin_header.is_none());
    assert_eq!(pig.accounts, [pig.mint]);
    let read = [pig.mint, claims.collection];
    let before = read.map(|address| claims.test.svm.get_account(&address));

    let sent = claims.claim(std::slice::from_ref(&pig));

    assert_eq!(sent.events().len(), 1);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(0, std::slice::from_ref(&pig), 1, 0b100)
    );
    // The receipt is the asset's, at the address of the raffle and the
    // asset.
    let (_, bump) = pda::entry_receipt(&claims.raffle, &pig.mint);
    assert_eq!(
        claims.receipt(&pig),
        Some(EntryReceipt {
            bump,
            raffle: claims.raffle,
            wallet,
            nft: pig.mint,
        })
    );
    assert_eq!(claims.counts(), (1, 2));
    // The asset and its collection are as they were: a claim reads the
    // first, and not even that of the second.
    assert_eq!(
        read.map(|address| claims.test.svm.get_account(&address)),
        before
    );

    // Next to Token Metadata NFTs, wherever it stands: a wallet with a pig
    // of each collection claims with all three at once.
    let gang = |claims: &mut Claims| {
        [
            claims.piggy(SOL_GANG),
            claims.pig(),
            claims.piggy(GIRL_GANG),
        ]
    };
    // The first of them completes the wallet's Full Gang set, for the bonus.
    let in_the_middle = gang(&mut claims);
    let sent = claims.claim(&in_the_middle);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        with_the_bonus(claims.entered(1, &in_the_middle, 4, FULL_GANG), BONUS)
    );
    let [sol, pig, girl] = gang(&mut claims);
    let first = [pig, girl, sol];
    let sent = claims.claim(&first);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        after_the_bonus(claims.entered(4 + u32::from(BONUS), &first, 7, FULL_GANG))
    );
}

/// Spec E-E5, holder-proof §7: a Core asset outside the rule's collection is
/// no Piggy, whatever else it says. Each of these is the wallet's own, made
/// by mpl-core: an asset of another collection, one under an address, and a
/// pig that left the collection.
#[test]
fn a_core_look_alike_fails_its_rule() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let payer = claims.test.payer.pubkey();
    let not_met = u32::from(RaffleError::MembershipRuleNotMet);

    // Another collection under the same update authority: what Test Core
    // Prizes is to Test Piggy Gang in the fixture set.
    let other = core_collection(&mut claims.test);
    let of_another = Nft::asset(
        PIGGY_GANG,
        &core_collection_asset(&mut claims.test, other, wallet),
    );
    assert_eq!(claims.refused(std::slice::from_ref(&of_another)), not_met);

    // In no collection, under an address: the wallet's own, and the
    // collection's. The second is what anyone can make, since the address
    // signs nothing for it.
    for update_authority in [wallet, claims.collection] {
        let look_alike = Keypair::new();
        let made = CreateV2Builder::new()
            .asset(look_alike.pubkey())
            .payer(payer)
            .owner(Some(wallet))
            .update_authority(Some(update_authority))
            .name("Test Piggy Gang #1".into())
            .uri("https://example.com/nft.json".into())
            .instruction();
        claims.test.send(&[made], &[&look_alike]);
        assert_eq!(
            core_asset_at(&claims.test, &look_alike.pubkey())
                .base
                .update_authority,
            UpdateAuthority::Address(update_authority)
        );
        assert_eq!(
            claims.refused(&[Nft::asset(PIGGY_GANG, &look_alike.pubkey())]),
            not_met
        );
    }

    // Next to NFTs that pass, the claim fails whole.
    let (pig, sol) = (claims.pig(), claims.piggy(SOL_GANG));
    assert_eq!(
        claims.refused(&[sol.clone(), of_another, pig.clone()]),
        not_met
    );

    // A pig is one for as long as it is of the collection. The collection's
    // update authority, the payer, moves it into another collection of its
    // own, and then out of any.
    claims.claim(&[pig.clone(), sol]);
    let update = |collection: Pubkey| {
        let mut update = UpdateV2Builder::new();
        update
            .asset(pig.mint)
            .collection(Some(collection))
            .payer(payer)
            .authority(Some(payer));
        update
    };
    let moved = update(claims.collection)
        .new_collection(Some(other))
        .new_update_authority(UpdateAuthority::Collection(other))
        .instruction();
    claims.test.send(&[moved], &[]);
    assert_eq!(claims.refused(std::slice::from_ref(&pig)), not_met);
    let taken_out = update(other)
        .new_update_authority(UpdateAuthority::Address(payer))
        .instruction();
    claims.test.send(&[taken_out], &[]);
    assert_eq!(core_owner(&claims.test, &pig.mint), wallet);
    assert_eq!(claims.refused(&[pig]), not_met);
}

/// Holder-proof §4: an asset joins a collection with the signature of the
/// collection's update authority. mpl-core takes one more signature for
/// that: an update delegate's, which the update authority names in a plugin
/// of the collection, as the plugin's holder or among its further
/// delegates. Either signs an asset into the collection, and the asset is a
/// Piggy like any other. A stranger signs none in.
///
/// So whoever a collection names as an update delegate makes Piggies too,
/// and the authority vouches for that when it names the collection in a
/// rule (docs/instructions.md, section 9). Piggy Gang's collection has no
/// such plugin.
#[test]
fn a_collections_update_delegate_makes_piggies_too() {
    // The collection's update authority signs nothing here: not the payer,
    // as elsewhere, but a key that only the collection names.
    let update_authority = Keypair::new().pubkey();
    let (holds_the_plugin, further_delegate) = (Keypair::new(), Keypair::new());
    let mut claims = Claims::of(|test| {
        let collection = Keypair::new();
        let create = CreateCollectionV2Builder::new()
            .collection(collection.pubkey())
            .update_authority(Some(update_authority))
            .payer(test.payer.pubkey())
            .name("Test Piggy Gang".into())
            .uri("https://example.com/collection.json".into())
            .plugins(vec![delegated(
                Plugin::UpdateDelegate(UpdateDelegate {
                    additional_delegates: vec![further_delegate.pubkey()],
                }),
                holds_the_plugin.pubkey(),
            )])
            .instruction();
        test.send(&[create], &[&collection]);
        collection.pubkey()
    });
    let wallet = claims.wallet.pubkey();
    let payer = claims.test.payer.pubkey();
    // `signer` signs a new asset into the collection, for the wallet.
    let sign_in = |claims: &Claims, asset: &Keypair, signer: Pubkey| {
        CreateV2Builder::new()
            .asset(asset.pubkey())
            .collection(Some(claims.collection))
            .authority(Some(signer))
            .payer(payer)
            .owner(Some(wallet))
            .name("Test Piggy Gang #1".into())
            .uri("https://example.com/nft.json".into())
            .instruction()
    };

    for delegate in [&holds_the_plugin, &further_delegate] {
        let asset = Keypair::new();
        let create = sign_in(&claims, &asset, delegate.pubkey());
        claims.test.send(&[create], &[&asset, delegate]);
        assert_eq!(
            core_asset_at(&claims.test, &asset.pubkey())
                .base
                .update_authority,
            UpdateAuthority::Collection(claims.collection)
        );

        claims.claim(&[Nft::asset(PIGGY_GANG, &asset.pubkey())]);
    }

    // Anyone else: the payer, which is nothing to this collection, and a
    // stranger.
    let stranger = claims.test.stranger();
    let payer = claims.test.payer.insecure_clone();
    for signer in [&payer, &stranger] {
        let asset = Keypair::new();
        let create = sign_in(&claims, &asset, signer.pubkey());
        assert_eq!(
            refused_by_mpl_core(&mut claims.test, create, &[&asset, signer]),
            NO_APPROVALS
        );
    }
}

/// Holder-proof §4: the asset is an account of mpl-core's that it keys as an
/// asset. Nothing else in its place is one: not a copy under another
/// program, not the collection, and not what mpl-core leaves of a burned
/// asset.
#[test]
fn a_core_nft_is_an_asset_of_mpl_core() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let pig = claims.pig();
    let in_its_place = |address| Nft {
        accounts: vec![address],
        ..pig.clone()
    };
    let invalid = u32::from(RaffleError::InvalidCoreAsset);

    // The pig's own bytes under another program: anyone can write them.
    let copy = Keypair::new().pubkey();
    let account = Account {
        owner: system_program::ID,
        ..claims.test.svm.get_account(&pig.mint).unwrap()
    };
    claims.test.svm.set_account(copy, account).unwrap();
    assert_eq!(claims.refused(&[in_its_place(copy)]), invalid);
    // The collection: mpl-core's too, under a collection's key.
    assert_eq!(claims.refused(&[in_its_place(claims.collection)]), invalid);
    // The wallet itself, and an address with nothing at it.
    assert_eq!(claims.refused(&[in_its_place(wallet.pubkey())]), invalid);
    assert_eq!(
        claims.refused(&[in_its_place(Keypair::new().pubkey())]),
        invalid
    );

    // A burned pig: mpl-core keeps its account, as one byte, the key of
    // nothing.
    let burned = claims.pig();
    let burn = core_burn(
        &claims.test,
        burned.mint,
        claims.collection,
        wallet.pubkey(),
    );
    claims.test.send(&[burn], &[&wallet]);
    let left = claims.test.svm.get_account(&burned.mint).unwrap();
    assert_eq!((left.owner, left.data), (mpl_core::ID, vec![0]));
    assert_eq!(claims.refused(&[burned]), invalid);

    claims.claim(&[pig]);
}

/// Spec §6 and E-E4: a wallet claims with the assets it owns, and with no
/// other. mpl-core keeps an asset's owner in the asset's own account. A pig
/// that was sold names its buyer there, and one in a marketplace's escrow the
/// marketplace.
#[test]
fn a_wallet_claims_with_the_assets_it_owns_and_no_other() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let other = claims.test.stranger();
    let asset = core_collection_asset(&mut claims.test, claims.collection, other.pubkey());
    let theirs = Nft::asset(PIGGY_GANG, &asset);

    // Another wallet's pig.
    assert_eq!(
        claims.refused(std::slice::from_ref(&theirs)),
        u32::from(RaffleError::NftNotHeld)
    );
    let by_its_owner = claim_entries(other.pubkey(), claims.raffle, &[theirs]);
    claims.test.send(&[by_its_owner], &[&other]);

    // The wallet's own pig, sold.
    let sold = claims.pig();
    let sell = core_transfer(
        &claims.test,
        sold.mint,
        claims.collection,
        wallet.pubkey(),
        other.pubkey(),
    );
    claims.test.send(&[sell], &[&wallet]);
    assert_eq!(core_owner(&claims.test, &sold.mint), other.pubkey());

    assert_eq!(
        claims.refused(std::slice::from_ref(&sold)),
        u32::from(RaffleError::NftNotHeld)
    );
    let by_the_buyer = claim_entries(other.pubkey(), claims.raffle, &[sold]);
    claims.test.send(&[by_the_buyer], &[&other]);
}

/// Spec §6 and E-E4: an asset that a delegate can move doesn't count,
/// although its owner still owns it. A listing that takes no escrow leaves
/// the asset where it is, with the marketplace as its transfer delegate, and
/// mpl-core then moves the asset for the marketplace without its owner's
/// signature. The owner takes the delegate away and claims, which one
/// transaction can do.
#[test]
fn a_delegated_asset_does_not_count_until_its_owner_takes_the_delegate_away() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let marketplace = claims.test.stranger();
    let (pig, sold) = (claims.pig(), claims.pig());
    let transfer_delegate = || Plugin::TransferDelegate(TransferDelegate {});
    for asset in [pig.mint, sold.mint] {
        let list = core_add_plugin(
            &claims.test,
            asset,
            claims.collection,
            wallet.pubkey(),
            delegated(transfer_delegate(), marketplace.pubkey()),
        );
        claims.test.send(&[list], &[&wallet]);
    }
    // The wallet still owns both.
    assert_eq!(core_owner(&claims.test, &pig.mint), wallet.pubkey());
    assert_eq!(core_owner(&claims.test, &sold.mint), wallet.pubkey());
    let holder_of = |claims: &Claims| {
        let plugins = core_asset_at(&claims.test, &pig.mint).plugin_list;
        plugins.transfer_delegate.unwrap().base.authority
    };
    assert_eq!(
        (
            holder_of(&claims).authority_type,
            holder_of(&claims).address
        ),
        (AuthorityType::Address, Some(marketplace.pubkey()))
    );

    assert_eq!(
        claims.refused(std::slice::from_ref(&pig)),
        u32::from(RaffleError::NftDelegatedOrFrozen)
    );

    // What the delegate is for: the marketplace sells one of the two, and
    // the wallet signs nothing.
    let buyer = claims.test.stranger();
    let sale = core_transfer(
        &claims.test,
        sold.mint,
        claims.collection,
        marketplace.pubkey(),
        buyer.pubkey(),
    );
    claims.test.send(&[sale], &[&marketplace]);
    assert_eq!(core_owner(&claims.test, &sold.mint), buyer.pubkey());
    assert_eq!(
        claims.refused(std::slice::from_ref(&sold)),
        u32::from(RaffleError::NftNotHeld)
    );
    // The buyer claims with it. mpl-core handed the plugin on with the
    // asset, and left the marketplace's address behind a registry that got
    // shorter, where a claim doesn't read.
    let by_the_buyer = claim_entries(buyer.pubkey(), claims.raffle, &[sold]);
    claims.test.send(&[by_the_buyer], &[&buyer]);
    let buyer = buyer.pubkey();

    // The owner delists the other and claims with it, in one transaction.
    let delist = core_revoke_plugin_authority(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        PluginType::TransferDelegate,
    );
    let claim = claims.instruction(std::slice::from_ref(&pig));
    claims.test.send(&[delist, claim], &[&wallet]);
    // The plugin stays, in its owner's hands, where it moves the asset for
    // nobody else.
    assert_eq!(holder_of(&claims).authority_type, AuthorityType::Owner);
    let stale = core_transfer(
        &claims.test,
        pig.mint,
        claims.collection,
        marketplace.pubkey(),
        buyer,
    );
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, stale, &[&marketplace]),
        NO_APPROVALS
    );

    // In nobody's hands it moves nothing at all, and is no obstacle either:
    // another pig's, which its owner gave out of its own.
    let nobodys = claims.pig_with(vec![plugin(transfer_delegate())]);
    let give_up = core_approve_plugin_authority(
        &claims.test,
        nobodys.mint,
        claims.collection,
        wallet.pubkey(),
        PluginType::TransferDelegate,
        PluginAuthority::None,
    );
    claims.test.send(&[give_up], &[&wallet]);
    let plugins = core_asset_at(&claims.test, &nobodys.mint).plugin_list;
    assert_eq!(
        plugins
            .transfer_delegate
            .unwrap()
            .base
            .authority
            .authority_type,
        AuthorityType::None
    );
    claims.claim(&[nobodys]);

    // mpl-core also takes the update authority as an asset's transfer
    // delegate, where the plugin says so. The collection's update authority,
    // the payer, then moves the asset like any delegate.
    let lent = claims.pig_with(vec![PluginAuthorityPair {
        plugin: transfer_delegate(),
        authority: Some(PluginAuthority::UpdateAuthority),
    }]);
    assert_eq!(
        claims.refused(std::slice::from_ref(&lent)),
        u32::from(RaffleError::NftDelegatedOrFrozen)
    );
    let payer = claims.test.payer.pubkey();
    let taken = core_transfer(&claims.test, lent.mint, claims.collection, payer, buyer);
    claims.test.send(&[taken], &[]);
    assert_eq!(core_owner(&claims.test, &lent.mint), buyer);
}

/// Spec E-E4: a frozen asset doesn't count. Staking an asset without moving
/// it is this: its owner hands the freeze delegate to a program, which
/// freezes the asset where it is. From then on only that program thaws it,
/// and its owner can't take the plugin back.
#[test]
fn a_frozen_asset_does_not_count() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let staking = claims.test.stranger();
    let pig = claims.pig();
    let frozen = u32::from(RaffleError::NftDelegatedOrFrozen);
    let freeze = |frozen| Plugin::FreezeDelegate(FreezeDelegate { frozen });
    let stake = core_add_plugin(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        delegated(freeze(true), staking.pubkey()),
    );
    claims.test.send(&[stake], &[&wallet]);
    assert_eq!(core_owner(&claims.test, &pig.mint), wallet.pubkey());

    assert_eq!(claims.refused(std::slice::from_ref(&pig)), frozen);

    // Its owner neither moves it, nor thaws it, nor takes the plugin back
    // while it is frozen: each is mpl-core's refusal.
    let buyer = Keypair::new().pubkey();
    let sell = core_transfer(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        buyer,
    );
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, sell, &[&wallet]),
        INVALID_AUTHORITY
    );
    let thaw = core_update_plugin(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        freeze(false),
    );
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, thaw, &[&wallet]),
        NO_APPROVALS
    );
    let take_back = core_revoke_plugin_authority(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        PluginType::FreezeDelegate,
    );
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, take_back, &[&wallet]),
        INVALID_AUTHORITY
    );
    assert_eq!(claims.refused(std::slice::from_ref(&pig)), frozen);

    // Thawed by the staking program, the asset counts again. That program
    // still holds the freeze delegate: until it freezes the asset the plugin
    // locks nothing, and it never moves one.
    let unstake = core_update_plugin(
        &claims.test,
        pig.mint,
        claims.collection,
        staking.pubkey(),
        freeze(false),
    );
    claims.test.send(&[unstake], &[&staking]);
    let plugins = core_asset_at(&claims.test, &pig.mint).plugin_list;
    let held = plugins.freeze_delegate.unwrap();
    assert_eq!(
        (held.base.authority.address, held.freeze_delegate.frozen),
        (Some(staking.pubkey()), false)
    );
    claims.claim(&[pig]);

    // An owner that froze its own asset thaws it and claims with it, in one
    // transaction.
    let own = claims.pig_with(vec![plugin(freeze(true))]);
    assert_eq!(claims.refused(std::slice::from_ref(&own)), frozen);
    let unlock = core_update_plugin(
        &claims.test,
        own.mint,
        claims.collection,
        wallet.pubkey(),
        freeze(false),
    );
    let claim = claims.instruction(&[own]);
    claims.test.send(&[unlock, claim], &[&wallet]);
}

/// A listed asset as a marketplace without an escrow leaves it: the
/// marketplace is its transfer delegate, and has frozen it. Its owner can
/// take the transfer delegate back, and the asset stays frozen, and out of a
/// claim, until the marketplace lets go of it.
#[test]
fn a_listed_asset_counts_once_the_marketplace_lets_go_of_it() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let marketplace = claims.test.stranger();
    let listed = u32::from(RaffleError::NftDelegatedOrFrozen);
    let freeze = |frozen| Plugin::FreezeDelegate(FreezeDelegate { frozen });
    let pig = claims.pig_with(vec![
        delegated(
            Plugin::TransferDelegate(TransferDelegate {}),
            marketplace.pubkey(),
        ),
        delegated(freeze(true), marketplace.pubkey()),
    ]);

    assert_eq!(claims.refused(std::slice::from_ref(&pig)), listed);

    let take_back = core_revoke_plugin_authority(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        PluginType::TransferDelegate,
    );
    claims.test.send(&[take_back], &[&wallet]);
    assert_eq!(claims.refused(std::slice::from_ref(&pig)), listed);

    let delist = core_update_plugin(
        &claims.test,
        pig.mint,
        claims.collection,
        marketplace.pubkey(),
        freeze(false),
    );
    claims.test.send(&[delist], &[&marketplace]);
    claims.claim(&[pig]);
}

/// What an asset was created with counts too: a permanent freeze delegate
/// that has frozen the asset, and a permanent transfer delegate in anybody's
/// hands. mpl-core takes either only where it creates an asset, so a pig
/// without one never gets one, and no pig of Piggy Gang's has one (prize
/// escrow §3).
#[test]
fn an_assets_permanent_delegates_count_too() {
    let mut claims = Claims::new();
    let delegate = Keypair::new().pubkey();
    let permanent_freeze =
        |frozen| Plugin::PermanentFreezeDelegate(PermanentFreezeDelegate { frozen });
    let permanent_transfer = || Plugin::PermanentTransferDelegate(PermanentTransferDelegate {});

    for refused in [
        // Under the update authority, which is the default, and in the
        // hands of an address.
        plugin(permanent_freeze(true)),
        delegated(permanent_freeze(true), delegate),
        plugin(permanent_transfer()),
        delegated(permanent_transfer(), delegate),
    ] {
        let pig = claims.pig_with(vec![refused.clone()]);
        assert_eq!(
            claims.refused(&[pig]),
            u32::from(RaffleError::NftDelegatedOrFrozen),
            "{refused:?}"
        );
    }
    // One that hasn't frozen the asset locks nothing, and a permanent burn
    // delegate destroys an asset and moves none.
    for passes in [
        plugin(permanent_freeze(false)),
        plugin(Plugin::PermanentBurnDelegate(PermanentBurnDelegate {})),
    ] {
        let pig = claims.pig_with(vec![passes]);
        claims.claim(&[pig]);
    }

    // Neither comes onto a pig that exists: not from its owner, and not from
    // the update authority of its collection, the payer. mpl-core refuses
    // the plugin itself, whoever asks.
    let wallet = claims.wallet.insecure_clone();
    let payer = claims.test.payer.insecure_clone();
    let pig = claims.pig();
    for permanent in [permanent_freeze(true), permanent_transfer()] {
        for who in [&wallet, &payer] {
            let add = core_add_plugin(
                &claims.test,
                pig.mint,
                claims.collection,
                who.pubkey(),
                plugin(permanent.clone()),
            );
            assert_eq!(
                refused_by_mpl_core(&mut claims.test, add, &[who]),
                INVALID_AUTHORITY,
                "{permanent:?}"
            );
        }
    }
    claims.claim(&[pig]);
}

/// A permanent transfer delegate in its owner's own hands is no safer than
/// in the update authority's. The plugin is the update authority's to hand
/// out, so mpl-core lets it take the plugin back from whoever holds it, and
/// then moves the asset for it without the owner: one transaction does
/// both. Only in nobody's hands is the plugin out of everyone's: nobody
/// takes it back from there.
#[test]
fn a_permanent_transfer_delegate_counts_in_its_owners_hands_too() {
    let mut claims = Claims::new();
    // The update authority of the collection.
    let payer = claims.test.payer.pubkey();
    let buyer = Keypair::new().pubkey();
    let held_by = |authority| PluginAuthorityPair {
        plugin: Plugin::PermanentTransferDelegate(PermanentTransferDelegate {}),
        authority: Some(authority),
    };
    let holder_of = |claims: &Claims, asset: &Pubkey| {
        let plugins = core_asset_at(&claims.test, asset).plugin_list;
        let plugin = plugins.permanent_transfer_delegate.unwrap();
        plugin.base.authority.authority_type
    };
    let take_back = |claims: &Claims, asset: Pubkey| {
        core_revoke_plugin_authority(
            &claims.test,
            asset,
            claims.collection,
            payer,
            PluginType::PermanentTransferDelegate,
        )
    };
    let take = |claims: &Claims, asset: Pubkey| {
        core_transfer(&claims.test, asset, claims.collection, payer, buyer)
    };

    let owners = claims.pig_with(vec![held_by(PluginAuthority::Owner)]);
    assert_eq!(holder_of(&claims, &owners.mint), AuthorityType::Owner);
    assert_eq!(
        claims.refused(std::slice::from_ref(&owners)),
        u32::from(RaffleError::NftDelegatedOrFrozen)
    );
    // As the asset stands, the update authority doesn't move it. With the
    // plugin taken back first, it does.
    let alone = take(&claims, owners.mint);
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, alone, &[]),
        NO_APPROVALS
    );
    let both = [take_back(&claims, owners.mint), take(&claims, owners.mint)];
    claims.test.send(&both, &[]);
    assert_eq!(core_owner(&claims.test, &owners.mint), buyer);

    let nobodys = claims.pig_with(vec![held_by(PluginAuthority::None)]);
    assert_eq!(holder_of(&claims, &nobodys.mint), AuthorityType::None);
    let (back, alone) = (
        take_back(&claims, nobodys.mint),
        take(&claims, nobodys.mint),
    );
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, back, &[]),
        INVALID_AUTHORITY
    );
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, alone, &[]),
        NO_APPROVALS
    );
    claims.claim(&[nobodys]);
}

/// Every other plugin leaves a pig a pig. A burn delegate destroys an asset
/// and moves none. A freeze delegate that hasn't frozen the asset locks
/// nothing yet, and a transfer delegate in its owner's own hands moves it for
/// nobody else. What the update authority holds changes what the asset says,
/// and an external plugin's say is in an account of its own, which no claim
/// brings.
#[test]
fn plugins_that_neither_freeze_nor_move_an_asset_are_no_obstacle() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let delegate = Keypair::new().pubkey();
    let asset = core_collection_asset_with(
        &mut claims.test,
        claims.collection,
        wallet,
        vec![
            delegated(Plugin::BurnDelegate(BurnDelegate {}), delegate),
            delegated(
                Plugin::FreezeDelegate(FreezeDelegate { frozen: false }),
                delegate,
            ),
            plugin(Plugin::TransferDelegate(TransferDelegate {})),
            plugin(Plugin::Attributes(Attributes {
                attribute_list: vec![Attribute {
                    key: "Background".into(),
                    value: "Mud".into(),
                }],
            })),
            plugin(Plugin::PermanentBurnDelegate(PermanentBurnDelegate {})),
            plugin(Plugin::PermanentFreezeExecute(PermanentFreezeExecute {
                frozen: true,
            })),
        ],
        // An oracle that may refuse a transfer.
        vec![oracle()],
    );
    let read = core_asset_at(&claims.test, &asset);
    assert_eq!(read.external_plugin_adapter_list.oracles.len(), 1);
    assert!(read.plugin_list.burn_delegate.is_some());

    claims.claim(&[Nft::asset(PIGGY_GANG, &asset)]);
}

/// A pig stays one, and stays readable, when its name and its URI change:
/// the update authority of its collection, the payer, rewrites both, shorter
/// and longer than they were. The proof finds an asset's plugins behind its
/// base record, and mpl-core keeps them there: it resizes the account, and
/// moves each plugin with its place in the registry. So a pig without
/// plugins still ends with its record, and a frozen one is still read as
/// frozen.
///
/// A pig enters a raffle once, so each rename has a raffle of its own to
/// enter.
#[test]
fn a_pig_is_read_whatever_its_name_and_its_uri_come_to_be() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let payer = claims.test.payer.pubkey();
    let plain = claims.pig();
    let frozen = claims.pig_with(vec![plugin(Plugin::FreezeDelegate(FreezeDelegate {
        frozen: true,
    }))]);
    // What follows the base record in the asset's account.
    let after_the_record = |claims: &Claims, asset: &Pubkey| {
        let data = claims.test.svm.get_account(asset).unwrap().data;
        let record = mpl_core::accounts::BaseAssetV1::from_bytes(&data).unwrap();
        data[mpl_core::DataBlob::len(&record)..].to_vec()
    };
    let plugins = after_the_record(&claims, &frozen.mint);
    assert_eq!(plugins[0], mpl_core::types::Key::PluginHeaderV1 as u8);

    for (nonce, (name, uri)) in [
        ("P", "u"),
        (
            "A name that is much longer than the one the pig was made with",
            "https://example.com/a/much/longer/uri/than/the/one/before.json",
        ),
        ("", ""),
    ]
    .into_iter()
    .enumerate()
    {
        let raffle = claims.another_raffle(NONCE + 1 + u64::try_from(nonce).unwrap());
        for pig in [&plain, &frozen] {
            let rename = UpdateV2Builder::new()
                .asset(pig.mint)
                .collection(Some(claims.collection))
                .payer(payer)
                .authority(Some(payer))
                .new_name(name.into())
                .new_uri(uri.into())
                .instruction();
            claims.test.send(&[rename], &[]);
            assert_eq!(core_asset_at(&claims.test, &pig.mint).base.name, name);
        }
        // The plain pig's account ends with its record, and the frozen one's
        // plugins are as long as they were, each somewhere else.
        assert!(after_the_record(&claims, &plain.mint).is_empty());
        let moved = after_the_record(&claims, &frozen.mint);
        assert_eq!(moved.len(), plugins.len());
        assert_ne!(moved, plugins, "{name:?}");

        let mut claim =
            |pig: &Nft| try_claim(&mut claims.test, &wallet, raffle, std::slice::from_ref(pig));
        assert_eq!(claim(&plain), Ok(()), "{name:?}");
        assert_eq!(
            claim(&frozen),
            Err(u32::from(RaffleError::NftDelegatedOrFrozen)),
            "{name:?}"
        );
    }
}

/// mpl-core is upgradeable. A plugin of a type this build doesn't know could
/// freeze an asset or hand it to a delegate, so the asset is refused, with
/// an error of its own. The mpl-core among the fixtures writes no such type:
/// the byte is put into an account it wrote.
#[test]
fn a_plugin_the_program_does_not_know_refuses_the_asset() {
    let mut claims = Claims::new();
    let pig = claims.pig_with(vec![plugin(Plugin::Attributes(Attributes {
        attribute_list: Vec::new(),
    }))]);
    // The type after the last that mpl-core 0.12 has.
    let unknown = PluginType::Groups as u8 + 1;
    let at = first_plugin_type_of_asset(&claims.test, &pig.mint);

    let genuine = retype_plugin(
        &mut claims.test,
        pig.mint,
        at,
        PluginType::Attributes,
        unknown,
    );
    assert_eq!(
        claims.refused(std::slice::from_ref(&pig)),
        u32::from(RaffleError::NftUnknownPlugin)
    );

    claims.test.svm.set_account(pig.mint, genuine).unwrap();
    claims.claim(&[pig]);
}

/// A claim reads the asset's account, and not its collection's: no claim
/// brings that. So it doesn't see a permanent freeze or transfer delegate
/// that a collection holds over every asset of it. Whoever names a
/// collection in a rule vouches for that, as for the collection itself
/// (docs/instructions.md, section 3): here a collection with both is named,
/// and its assets count, frozen and within the delegate's reach as mpl-core
/// has them.
#[test]
fn a_collections_own_delegates_are_not_read() {
    let mut claims = Claims::of(|test| {
        let piggy = royalties(test, RuleSet::None);
        let both = vec![
            piggy,
            plugin(Plugin::PermanentFreezeDelegate(PermanentFreezeDelegate {
                frozen: true,
            })),
            plugin(Plugin::PermanentTransferDelegate(
                PermanentTransferDelegate {},
            )),
        ];
        core_collection_with(test, both, Vec::new())
    });
    let wallet = claims.wallet.insecure_clone();
    let pig = claims.pig();
    assert!(core_asset_at(&claims.test, &pig.mint)
        .plugin_header
        .is_none());
    let buyer = Keypair::new().pubkey();

    // Frozen: its owner doesn't move it.
    let sell = core_transfer(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        buyer,
    );
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, sell, &[&wallet]),
        INVALID_AUTHORITY
    );

    claims.claim(std::slice::from_ref(&pig));

    // And within reach: the collection's update authority, the payer, moves
    // it without its owner, frozen as it is.
    let payer = claims.test.payer.pubkey();
    let taken = core_transfer(&claims.test, pig.mint, claims.collection, payer, buyer);
    claims.test.send(&[taken], &[]);
    assert_eq!(core_owner(&claims.test, &pig.mint), buyer);
    assert_eq!(claims.refused(&[pig]), u32::from(RaffleError::NftNotHeld));
}

/// What the proof takes mpl-core's word for: an asset's own account is the
/// one place where its owner's freeze and transfer delegates are, and they
/// are the owner's to hand out.
///
/// - A collection takes neither of the two, when it is created or
///   afterwards, so none reaches an asset from its collection.
/// - A collection that exists takes no permanent freeze or transfer delegate
///   either: the ones a claim doesn't read can't come to a collection that a
///   rule already names.
/// - The update authority of a collection gives somebody's asset neither a
///   freeze nor a transfer delegate, and takes neither over where the owner
///   holds one.
///
/// A fixture of a later deploy that does one of these fails here, and
/// docs/instructions.md, section 9, has to be read again before a claim's
/// proof of a Core asset is trusted with that mpl-core.
#[test]
fn mpl_core_leaves_an_owners_delegates_to_the_owner_and_on_the_asset() {
    let mut claims = Claims::new();
    let payer = claims.test.payer.pubkey();
    let pig = claims.pig();
    let owners = [
        Plugin::FreezeDelegate(FreezeDelegate { frozen: true }),
        Plugin::TransferDelegate(TransferDelegate {}),
    ];
    let permanent = [
        Plugin::PermanentFreezeDelegate(PermanentFreezeDelegate { frozen: true }),
        Plugin::PermanentTransferDelegate(PermanentTransferDelegate {}),
    ];
    let listed = claims.test.svm.get_account(&claims.collection);
    let owned = claims.test.svm.get_account(&pig.mint);

    for owners in owners {
        // Under the authority mpl-core gives it by default, and in the
        // hands of an address.
        for pair in [plugin(owners.clone()), delegated(owners.clone(), payer)] {
            // On a new collection.
            let collection = Keypair::new();
            let create = CreateCollectionV2Builder::new()
                .collection(collection.pubkey())
                .payer(payer)
                .name("Test Piggy Gang".into())
                .uri("https://example.com/collection.json".into())
                .plugins(vec![pair.clone()])
                .instruction();
            assert_eq!(
                refused_by_mpl_core(&mut claims.test, create, &[&collection]),
                INVALID_AUTHORITY,
                "{pair:?}"
            );
            // On the one a rule names, by its update authority, the payer.
            let add = core_add_collection_plugin(&claims.test, claims.collection, pair.clone());
            assert_eq!(
                refused_by_mpl_core(&mut claims.test, add, &[]),
                INVALID_AUTHORITY,
                "{pair:?}"
            );
            // On somebody's pig, by that update authority.
            let add = core_add_plugin(&claims.test, pig.mint, claims.collection, payer, pair);
            assert_eq!(
                refused_by_mpl_core(&mut claims.test, add, &[]),
                NO_APPROVALS
            );
        }
    }
    for permanent in permanent {
        let add = core_add_collection_plugin(&claims.test, claims.collection, plugin(permanent));
        assert_eq!(
            refused_by_mpl_core(&mut claims.test, add, &[]),
            INVALID_AUTHORITY
        );
    }
    assert_eq!(claims.test.svm.get_account(&claims.collection), listed);
    assert_eq!(claims.test.svm.get_account(&pig.mint), owned);
    claims.claim(&[pig]);

    // A transfer delegate that its owner holds, and a freeze delegate that
    // hasn't frozen the asset: the update authority takes neither back, as
    // it does an asset's permanent delegate, hands neither to itself, and
    // doesn't move the asset.
    let held = claims.pig_with(vec![
        plugin(Plugin::TransferDelegate(TransferDelegate {})),
        plugin(Plugin::FreezeDelegate(FreezeDelegate { frozen: false })),
    ]);
    let owned = claims.test.svm.get_account(&held.mint);
    for plugin_type in [PluginType::TransferDelegate, PluginType::FreezeDelegate] {
        let take_back = core_revoke_plugin_authority(
            &claims.test,
            held.mint,
            claims.collection,
            payer,
            plugin_type.clone(),
        );
        let take_over = core_approve_plugin_authority(
            &claims.test,
            held.mint,
            claims.collection,
            payer,
            plugin_type,
            PluginAuthority::Address { address: payer },
        );
        for instruction in [take_back, take_over] {
            assert_eq!(
                refused_by_mpl_core(&mut claims.test, instruction, &[]),
                NO_APPROVALS
            );
        }
    }
    let take = core_transfer(&claims.test, held.mint, claims.collection, payer, payer);
    assert_eq!(
        refused_by_mpl_core(&mut claims.test, take, &[]),
        NO_APPROVALS
    );
    assert_eq!(claims.test.svm.get_account(&held.mint), owned);
    claims.claim(&[held]);
}

// The batch.

/// A claim names at least one NFT.
#[test]
fn an_empty_claim_is_refused() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);

    assert_eq!(claims.refused(&[]), u32::from(RaffleError::EmptyClaim));

    // Accounts without a rule index are no NFT either.
    let mut without_indexes = claims.instruction(&[]);
    without_indexes.accounts.extend(
        nft.accounts
            .iter()
            .map(|&address| AccountMeta::new_readonly(address, false)),
    );
    let wallet = claims.wallet.insecure_clone();
    assert_eq!(
        refused(&mut claims.test, without_indexes, &wallet),
        u32::from(RaffleError::EmptyClaim)
    );
}

/// A rule index is the place of one of the raffle's three membership rules
/// (holder-proof §5).
#[test]
fn a_rule_index_names_one_of_the_raffles_rules() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);

    for rule_index in [3, 4, u8::MAX] {
        let nowhere = Nft {
            rule_index,
            ..nft.clone()
        };
        assert_eq!(
            claims.refused(&[nowhere]),
            u32::from(RaffleError::InvalidRuleIndex)
        );
    }
}

/// The kind of an NFT's rule says what the NFT is, and so which accounts it
/// brings before its receipt: a token account and a metadata account under a
/// Token Metadata rule, an asset under a Core one. An NFT claimed under a
/// rule of the other kind is read as that kind's, and isn't one.
#[test]
fn an_nft_is_proved_as_the_kind_of_its_rule_says() {
    let mut claims = Claims::new();
    let (pig, sol) = (claims.pig(), claims.piggy(SOL_GANG));

    // The pig under SOL Gang's rule, which takes two accounts before the
    // receipt: an asset is no token account. With the one account it has,
    // the claim is short.
    let as_a_token = Nft {
        rule_index: SOL_GANG,
        accounts: vec![pig.mint, pig.mint],
        ..pig.clone()
    };
    assert_eq!(
        claims.refused(&[as_a_token]),
        u32::from(RaffleError::InvalidTokenAccount)
    );
    let under_sol_gang = Nft {
        rule_index: SOL_GANG,
        ..pig.clone()
    };
    assert_eq!(
        claims.refused(&[under_sol_gang]),
        u32::from(ErrorCode::AccountNotEnoughKeys)
    );

    // SOL Gang's Piggy under the Core rule, which takes one: neither its
    // token account, nor its metadata, nor its mint is an asset.
    for account in [sol.accounts[0], sol.accounts[1], sol.mint] {
        let as_an_asset = Nft {
            rule_index: PIGGY_GANG,
            accounts: vec![account],
            ..sol.clone()
        };
        assert_eq!(
            claims.refused(&[as_an_asset]),
            u32::from(RaffleError::InvalidCoreAsset)
        );
    }
    // With both of its accounts the first is still no asset, and the
    // second no receipt: the NFT is proved before its receipt is looked at.
    let under_piggy_gang = Nft {
        rule_index: PIGGY_GANG,
        ..sol.clone()
    };
    assert_eq!(
        claims.refused(&[under_piggy_gang]),
        u32::from(RaffleError::InvalidCoreAsset)
    );

    claims.claim(&[pig, sol]);
}

/// Each NFT brings its accounts, its receipt last, and a claim that runs out
/// of them is short of an account: Anchor's error for an instruction without
/// one of its own.
#[test]
fn a_claim_brings_the_accounts_of_each_of_its_nfts() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let (first, second) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));
    let pig = claims.pig();
    let short = u32::from(ErrorCode::AccountNotEnoughKeys);
    // A claim with `nfts`, without the last `missing` of its accounts.
    let cut_short = |claims: &mut Claims, nfts: &[Nft], missing: usize| {
        let mut claim = claims.instruction(nfts);
        claim.accounts.truncate(claim.accounts.len() - missing);
        refused(&mut claims.test, claim, &wallet)
    };

    // A Token Metadata NFT brings three: without its receipt, without its
    // metadata too, and without any.
    for missing in 1..=3 {
        let one = std::slice::from_ref(&first);
        assert_eq!(cut_short(&mut claims, one, missing), short, "{missing}");
        // Also when the NFT before it brought its own.
        let two = [second.clone(), first.clone()];
        assert_eq!(cut_short(&mut claims, &two, missing), short, "{missing}");
    }
    // A Core asset brings two: without its receipt, and without any.
    for missing in 1..=2 {
        let one = std::slice::from_ref(&pig);
        assert_eq!(cut_short(&mut claims, one, missing), short, "{missing}");
        let two = [first.clone(), pig.clone()];
        assert_eq!(cut_short(&mut claims, &two, missing), short, "{missing}");
    }
    // Nothing of a claim that is short stands, and the NFTs before the one
    // it ran out at have no receipt.
    assert!(claims.nothing_at(&wallet.pubkey(), &[first.clone(), second.clone()]));

    claims.claim(&[first, pig, second]);
}

/// A claim's accounts come out even with its NFTs. One with accounts left
/// over is refused, and not cut short: an NFT that the claim brought and
/// didn't name would otherwise go unclaimed without a word.
#[test]
fn accounts_left_over_after_the_last_nft_are_refused() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let (first, second) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));
    let pig = claims.pig();
    let left_over = u32::from(RaffleError::ClaimAccountsLeftOver);
    // A claim with `nfts`, and `more` accounts after the last one's.
    let with_more = |claims: &mut Claims, nfts: &[Nft], more: &[AccountMeta]| {
        let mut claim = claims.instruction(nfts);
        claim.accounts.extend_from_slice(more);
        refused(&mut claims.test, claim, &wallet)
    };
    let read = |address: Pubkey| AccountMeta::new_readonly(address, false);

    // The accounts of two NFTs, and one rule index: the second's follow the
    // first's receipt.
    let seconds: Vec<AccountMeta> =
        claims.instruction(std::slice::from_ref(&second)).accounts[CLAIM_ACCOUNTS..].to_vec();
    assert_eq!(seconds.len(), 3);
    let one = std::slice::from_ref(&first);
    assert_eq!(with_more(&mut claims, one, &seconds), left_over);
    // One account more: the NFT's mint, as the design once had it.
    assert_eq!(with_more(&mut claims, one, &[read(first.mint)]), left_over);
    // A Core asset with its collection after its receipt: the claim takes
    // the asset alone.
    let collection = read(claims.collection);
    assert_eq!(
        with_more(&mut claims, std::slice::from_ref(&pig), &[collection]),
        left_over
    );
    assert!(claims.nothing_at(&wallet.pubkey(), &[first.clone(), pig.clone()]));

    claims.claim(&[first, second, pig]);
}

/// An NFT's receipt is the account at the address of the raffle and the
/// NFT, with the bump that the program finds for it: the one account whose
/// existing marks the NFT as entered. The claim brings it writable, since
/// the claim creates it. Any other account in its place is a malformed
/// instruction, as an account of the instruction's own at the wrong address
/// is, and gets Anchor's error for that, which names the receipt.
#[test]
fn an_nft_brings_its_own_receipt() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let (piggy, pig) = (claims.piggy(SOL_GANG), claims.pig());
    let next = claims.another_raffle(NONCE + 1);
    let seeds = u32::from(ErrorCode::ConstraintSeeds);
    // The wallet's claim with `nfts`, with `receipt` in the place of the
    // last one's receipt.
    let with_receipt = |claims: &mut Claims, nfts: &[Nft], receipt: AccountMeta| {
        let mut claim = claims.instruction(nfts);
        *claim.accounts.last_mut().unwrap() = receipt;
        refused_at(&mut claims.test, claim, &wallet, "entry_receipt")
    };
    let receipt_of = |raffle: &Pubkey, nft: &Nft| pda::entry_receipt(raffle, &nft.mint).0;

    for nft in [&piggy, &pig] {
        let own = receipt_of(&claims.raffle, nft);
        let one = std::slice::from_ref(nft);
        // The address with the bump after the one the program finds: a
        // second address for the NFT, which would be a second entry.
        let (_, bump) = pda::entry_receipt(&claims.raffle, &nft.mint);
        let second_bump = (0..bump).rev().find_map(|bump| {
            Pubkey::create_program_address(
                &[
                    b"receipt",
                    claims.raffle.as_ref(),
                    nft.mint.as_ref(),
                    &[bump],
                ],
                &raffles::ID,
            )
            .ok()
        });
        for elsewhere in [
            // Another NFT's receipt, this NFT's receipt in another raffle,
            // the wallet's position, and the address at the next bump.
            receipt_of(&claims.raffle, if nft == &piggy { &pig } else { &piggy }),
            receipt_of(&next, nft),
            pda::entry_position(&claims.raffle, &wallet.pubkey()).0,
            second_bump.unwrap(),
            // The NFT itself, and an address of nobody's.
            nft.mint,
            Keypair::new().pubkey(),
        ] {
            assert_ne!(elsewhere, own);
            assert_eq!(
                with_receipt(&mut claims, one, AccountMeta::new(elsewhere, false)),
                seeds
            );
        }
        // Its own, which the claim wasn't given to write.
        assert_eq!(
            with_receipt(&mut claims, one, AccountMeta::new_readonly(own, false)),
            u32::from(ErrorCode::ConstraintMut)
        );
    }
    // Two NFTs with each other's receipts.
    let mut swapped = claims.instruction(&[piggy.clone(), pig.clone()]);
    let (first, last) = (CLAIM_ACCOUNTS + 2, swapped.accounts.len() - 1);
    swapped.accounts.swap(first, last);
    assert_eq!(
        refused_at(&mut claims.test, swapped, &wallet, "entry_receipt"),
        seeds
    );
    assert!(claims.nothing_at(&wallet.pubkey(), &[piggy.clone(), pig.clone()]));

    // A receipt that exists says that its NFT is entered, before the claim
    // asks whether it may write it.
    claims.claim(&[piggy.clone(), pig]);
    let mut again = claims.instruction(std::slice::from_ref(&piggy));
    again.accounts.last_mut().unwrap().is_writable = false;
    assert_eq!(
        refused(&mut claims.test, again, &wallet),
        u32::from(RaffleError::NftAlreadyEntered)
    );
}

/// Spec §6: an NFT that fails fails the whole claim. Nothing of it stands,
/// not even for the NFTs before the one that failed: the receipt that the
/// first of them had been given is gone with the claim, and so is the
/// wallet's position. The first failure is the one the claim reports.
#[test]
fn one_nft_that_fails_fails_the_whole_claim() {
    let mut claims = Claims::new();
    let other = claims.test.stranger();
    let (first, last) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));
    let look_alike = claims.look_alike(LookAlike {
        symbol: Some("PSGX"),
        ..LookAlike::default()
    });
    let mint = piggy(&mut claims.test, &claims.creator, "PSG", other.pubkey());
    let not_held = Nft::token(SOL_GANG, &other.pubkey(), &mint);
    let wallet = claims.wallet.insecure_clone();

    let claim = claims.instruction(&[first.clone(), look_alike.clone(), last.clone()]);
    let failed = fail(&mut claims.test, &[claim], &[&wallet]);
    assert_eq!(
        custom_error(&failed),
        u32::from(RaffleError::MembershipRuleNotMet)
    );
    // A failed transaction's inner instructions are no events
    // (docs/events.md, section 1). This one's are the two creates that it
    // got to, of the wallet's position and of the first NFT's receipt, and
    // no event is among them: a claim emits after its last change.
    let inner: Vec<_> = failed.meta.inner_instructions.iter().flatten().collect();
    assert_eq!(inner.len(), 2);
    assert!(inner
        .iter()
        .all(|inner| !inner.instruction.data.starts_with(EVENT_TAG)));
    // Neither account is there.
    assert!(claims.nothing_at(&wallet.pubkey(), &[first.clone(), last.clone()]));
    assert_eq!(claims.counts(), (0, 0));

    assert_eq!(
        claims.refused(&[first.clone(), look_alike.clone(), not_held.clone()]),
        u32::from(RaffleError::MembershipRuleNotMet)
    );
    assert_eq!(
        claims.refused(&[first.clone(), not_held, look_alike]),
        u32::from(RaffleError::NftNotHeld)
    );
    assert!(claims.nothing_at(&wallet.pubkey(), std::slice::from_ref(&first)));

    let sent = claims.claim(&[first.clone(), last.clone()]);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.entered(0, &[first, last], 2, 0b011)
    );
}

// When a raffle takes a claim.

/// Spec E-E13: a pause blocks claiming, and lifting it opens it again. What
/// a wallet entered before the pause stands through it, and the raffle's
/// end doesn't move for it.
#[test]
fn claim_entries_is_blocked_while_the_program_is_paused() {
    let mut claims = Claims::new();
    let entered = claims.piggy(SOL_GANG);
    claims.claim(std::slice::from_ref(&entered));
    let nft = claims.piggy(GIRL_GANG);
    let before = (
        claims.stored_raffle(),
        claims.position(),
        claims.receipt(&entered),
    );

    claims.pause(true);

    assert_eq!(
        claims.refused(std::slice::from_ref(&nft)),
        u32::from(RaffleError::Paused)
    );
    assert_eq!(
        (
            claims.stored_raffle(),
            claims.position(),
            claims.receipt(&entered)
        ),
        before
    );

    claims.pause(false);

    claims.claim(&[nft]);
    assert_eq!(claims.position().unwrap().entries_claimed, 2);
    assert_eq!(claims.stored_raffle().end_ts, before.0.end_ts);
}

/// Spec E-E6 and E-I4: a claim lands before the raffle's end, by the
/// cluster's clock. At `end_ts` the entries are closed, and the draw is what
/// comes next.
#[test]
fn a_claim_lands_before_the_raffles_end() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);
    let end_ts = claims.test.raffle(&claims.raffle).unwrap().end_ts;
    assert_eq!(end_ts, NOW + 7 * DAY);

    claims.test.set_time(end_ts - 1);
    claims.claim(std::slice::from_ref(&nft));

    for late in [end_ts, end_ts + 1, end_ts + 30 * DAY] {
        claims.test.set_time(late);
        assert_eq!(
            claims.refused(std::slice::from_ref(&nft)),
            u32::from(RaffleError::RaffleNotLive)
        );
    }
}

/// Only an Active raffle takes entries (docs/account-model.md, section 7).
/// No instruction moves a raffle out of Active yet, so each other state is
/// written into the account here: Drawing, Drawn, Settled and Cancelled.
#[test]
fn only_an_active_raffle_takes_a_claim() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);
    let created = claims.test.raffle(&claims.raffle).unwrap();
    assert_eq!(created.state, u8::from(RaffleState::Active));

    for &state in RaffleState::ALL {
        let mut raffle = claims.test.raffle(&claims.raffle).unwrap();
        raffle.state = state.into();
        let data = stored(&raffle);
        edit(&mut claims.test, &claims.raffle, |account| {
            account.data = data
        });

        if state == RaffleState::Active {
            claims.claim(std::slice::from_ref(&nft));
        } else {
            assert_eq!(
                claims.refused(std::slice::from_ref(&nft)),
                u32::from(RaffleError::RaffleNotLive),
                "{state:?}"
            );
        }
    }
}

/// A claim with several things wrong fails at the first that is checked
/// (docs/instructions.md, section 3): the pause, then the raffle, then who
/// claims, then the claim's size against the cap, and then its NFTs, each
/// in its turn and each before its receipt.
#[test]
fn a_claim_fails_at_the_first_thing_that_is_checked() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let creator = claims.deployer.insecure_clone();
    let end_ts = claims.stored_raffle().end_ts;
    let nowhere = Nft {
        rule_index: 9,
        mint: Pubkey::default(),
        accounts: Vec::new(),
    };

    // Paused, ended, by the raffle's creator, and with nothing to claim
    // with.
    claims.pause(true);
    claims.test.set_time(end_ts);
    assert_eq!(
        claims.refused_by(&creator, &[]),
        u32::from(RaffleError::Paused)
    );

    claims.pause(false);
    assert_eq!(
        claims.refused_by(&creator, &[]),
        u32::from(RaffleError::RaffleNotLive)
    );

    claims.test.set_time(end_ts - 1);
    assert_eq!(
        claims.refused_by(&creator, &[]),
        u32::from(RaffleError::CreatorCannotEnter)
    );
    assert_eq!(claims.refused(&[]), u32::from(RaffleError::EmptyClaim));

    // The claim's size comes before any of its NFTs: eleven of them, none
    // under a rule the raffle has.
    assert_eq!(
        claims.refused(&vec![nowhere.clone(); 11]),
        u32::from(RaffleError::EntryCapExceeded)
    );
    // An NFT's rule comes before its accounts.
    assert_eq!(
        claims.refused(std::slice::from_ref(&nowhere)),
        u32::from(RaffleError::InvalidRuleIndex)
    );

    // An NFT is proved before its receipt is looked at: a look-alike with
    // another NFT's receipt fails its rule.
    let (pig, entered) = (claims.pig(), claims.pig());
    claims.claim(std::slice::from_ref(&entered));
    // The size is held to what the wallet has left, which is nine by now:
    // ten that aren't NFTs are too many, and of nine the first is none.
    assert_eq!(
        claims.refused(&vec![nowhere.clone(); 10]),
        u32::from(RaffleError::EntryCapExceeded)
    );
    assert_eq!(
        claims.refused(&vec![nowhere.clone(); 9]),
        u32::from(RaffleError::InvalidRuleIndex)
    );
    let look_alike = claims.look_alike(LookAlike {
        symbol: Some("PSGX"),
        ..LookAlike::default()
    });
    let with_the_receipt_of = |claims: &Claims, nft: &Nft, other: &Nft| {
        let mut claim = claims.instruction(std::slice::from_ref(nft));
        claim.accounts.last_mut().unwrap().pubkey =
            pda::entry_receipt(&claims.raffle, &other.mint).0;
        claim
    };
    let claim = with_the_receipt_of(&claims, &look_alike, &pig);
    assert_eq!(
        refused(&mut claims.test, claim, &wallet),
        u32::from(RaffleError::MembershipRuleNotMet)
    );
    // The receipt's address comes before what is at it: a pig with the
    // receipt of one that is entered isn't told that it is entered itself.
    let claim = with_the_receipt_of(&claims, &pig, &entered);
    assert_eq!(
        refused_at(&mut claims.test, claim, &wallet, "entry_receipt"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    // Each NFT in its turn, its receipt included: an entered pig before a
    // look-alike, and after it.
    assert_eq!(
        claims.refused(&[entered.clone(), look_alike.clone()]),
        u32::from(RaffleError::NftAlreadyEntered)
    );
    assert_eq!(
        claims.refused(&[look_alike, entered]),
        u32::from(RaffleError::MembershipRuleNotMet)
    );

    // The raffle's counts come last, after the claim's accounts have come
    // out even: in a raffle that is full, a claim with an account left over
    // is told of the account.
    let full = Raffle {
        total_entries: u32::MAX,
        ..claims.stored_raffle()
    };
    let data = stored(&full);
    edit(&mut claims.test, &claims.raffle, |account| {
        account.data = data
    });
    let mut left_over = claims.instruction(std::slice::from_ref(&pig));
    left_over
        .accounts
        .push(AccountMeta::new_readonly(pig.mint, false));
    assert_eq!(
        refused(&mut claims.test, left_over, &wallet),
        u32::from(RaffleError::ClaimAccountsLeftOver)
    );
    assert_eq!(claims.refused(&[pig]), u32::from(RaffleError::RaffleFull));
}

/// Anchor comes before all of it (docs/instructions.md, section 3). It
/// reads the data, then each account, then finds the wallet's position, and
/// then checks each account's address: a claim whose data stops short, that
/// nobody signed, for nothing in the raffle's place, with another program
/// for the system program, a position elsewhere and a config at another
/// address fails in that order, under a pause.
#[test]
fn anchor_checks_a_claims_accounts_before_the_program_checks_the_claim() {
    let mut claims = Claims::new();
    claims.pause(true);
    let wallet = claims.wallet.insecure_clone();
    let forged = claims.test.forged_config(wallet.pubkey());
    let mut claim = claims.instruction(&[]);
    assert_eq!(claim.accounts[1].pubkey, pda::config().0);
    claim.accounts[1].pubkey = forged;
    let (raffle, position) = (claim.accounts[2].pubkey, claim.accounts[3].pubkey);
    assert_eq!(
        position,
        pda::entry_position(&claims.raffle, &wallet.pubkey()).0
    );
    assert_eq!(claim.accounts[4].pubkey, system_program::ID);

    let mut everything_wrong = claim.clone();
    everything_wrong.data.truncate(8);
    everything_wrong.accounts[0].is_signer = false;
    everything_wrong.accounts[2].pubkey = Keypair::new().pubkey();
    everything_wrong.accounts[3].pubkey = Keypair::new().pubkey();
    everything_wrong.accounts[4].pubkey = spl_token::ID;
    let failed = fail(&mut claims.test, &[everything_wrong.clone()], &[]);
    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::InstructionDidNotDeserialize)
    );

    everything_wrong.data = claim.data.clone();
    let failed = fail(&mut claims.test, &[everything_wrong.clone()], &[]);
    assert_eq!(failed_account(&failed).as_deref(), Some("wallet"));
    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::AccountNotSigner)
    );

    everything_wrong.accounts[0].is_signer = true;
    assert_eq!(
        refused_at(
            &mut claims.test,
            everything_wrong.clone(),
            &wallet,
            "raffle"
        ),
        u32::from(ErrorCode::AccountNotInitialized)
    );

    everything_wrong.accounts[2].pubkey = raffle;
    assert_eq!(
        refused_at(
            &mut claims.test,
            everything_wrong.clone(),
            &wallet,
            "system_program"
        ),
        u32::from(ErrorCode::InvalidProgramId)
    );

    everything_wrong.accounts[4].pubkey = system_program::ID;
    assert_eq!(
        refused_at(
            &mut claims.test,
            everything_wrong,
            &wallet,
            "entry_position"
        ),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    // With its position where it belongs, the claim gets as far as the
    // config's address. Anchor has created the position by then, and
    // nothing is left of it.
    assert_eq!(
        refused_at(&mut claims.test, claim.clone(), &wallet, "config"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    assert!(claims.nothing_at(&wallet.pubkey(), &[]));

    // Where the wallet has its position, Anchor takes what a claim writes
    // and where its accounts are in this order: the position and the wallet
    // as writable, the config's address, and then the raffle. The pause
    // comes after all of them.
    claims.pause(false);
    let pig = claims.pig();
    claims.claim(&[pig]);
    claims.pause(true);
    let (wallets, configs, raffles, positions) = (0, 1, 2, 3);
    let mut read_only = claim;
    for account in [wallets, raffles, positions] {
        read_only.accounts[account].is_writable = false;
    }
    let mut next = |read_only: &Instruction, account: &str| {
        refused_at(&mut claims.test, read_only.clone(), &wallet, account)
    };
    let not_writable = u32::from(ErrorCode::ConstraintMut);
    assert_eq!(next(&read_only, "entry_position"), not_writable);
    read_only.accounts[positions].is_writable = true;
    assert_eq!(next(&read_only, "wallet"), not_writable);
    read_only.accounts[wallets].is_writable = true;
    assert_eq!(
        next(&read_only, "config"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
    read_only.accounts[configs].pubkey = pda::config().0;
    assert_eq!(next(&read_only, "raffle"), not_writable);
    read_only.accounts[raffles].is_writable = true;
    assert_eq!(
        refused(&mut claims.test, read_only, &wallet),
        u32::from(RaffleError::Paused)
    );
}

// The instruction's own accounts.

/// Naming a wallet isn't enough: it has to sign. The NFTs are checked
/// against the signer, so nobody claims with another wallet's Piggies in
/// that wallet's name.
#[test]
fn claim_entries_needs_the_wallets_signature() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);
    let mut unsigned = claims.instruction(&[nft]);
    assert_eq!(unsigned.accounts[0].pubkey, claims.wallet.pubkey());
    unsigned.accounts[0].is_signer = false;

    let failed = fail(&mut claims.test, &[unsigned], &[]);

    assert_eq!(failed_account(&failed).as_deref(), Some("wallet"));
    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::AccountNotSigner)
    );
}

/// The pause flag is the one of the config at its seed. An account of the
/// program's at another address isn't read, even if it reads as a config
/// that isn't paused.
#[test]
fn claim_entries_reads_the_pause_from_the_config_at_its_seed() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);
    let forged = claims.test.forged_config(claims.wallet.pubkey());
    claims.pause(true);
    let wallet = claims.wallet.insecure_clone();
    let mut claim = claims.instruction(&[nft]);
    assert_eq!(claim.accounts[1].pubkey, pda::config().0);
    claim.accounts[1].pubkey = forged;

    assert_eq!(
        refused_at(&mut claims.test, claim, &wallet, "config"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
}

/// The raffle is an account that a create made, at the address the create
/// gave it. Nothing else in its place is entered: not an address with
/// nothing at it, not another program's account, not another account of the
/// program's, and not a copy of a raffle at another address, which no
/// instruction leaves.
#[test]
fn the_raffle_is_one_that_a_create_made() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let nft = claims.piggy(SOL_GANG);
    let in_place_of_the_raffle = |claims: &mut Claims, address: Pubkey| {
        let claim = claim_entries(wallet.pubkey(), address, std::slice::from_ref(&nft));
        refused_at(&mut claims.test, claim, &wallet, "raffle")
    };

    assert_eq!(
        in_place_of_the_raffle(&mut claims, Keypair::new().pubkey()),
        u32::from(ErrorCode::AccountNotInitialized)
    );
    // The NFT's token account: the Token program's.
    assert_eq!(
        in_place_of_the_raffle(&mut claims, nft.accounts[0]),
        u32::from(ErrorCode::AccountOwnedByWrongProgram)
    );
    // The config: the program's, and no raffle.
    assert_eq!(
        in_place_of_the_raffle(&mut claims, pda::config().0),
        u32::from(ErrorCode::AccountDiscriminatorMismatch)
    );
    // The raffle's own bytes, under the program, at an address of no
    // creator's and no nonce's.
    let copy = Keypair::new().pubkey();
    let account = claims.test.svm.get_account(&claims.raffle).unwrap();
    claims.test.svm.set_account(copy, account).unwrap();
    assert_eq!(
        in_place_of_the_raffle(&mut claims, copy),
        u32::from(ErrorCode::ConstraintSeeds)
    );

    claims.claim(&[nft]);
}

/// The wallet's position is the account at the address of the raffle and
/// the wallet, and nothing else in its place holds the wallet's entries: not
/// another wallet's position in the raffle, and not the wallet's own in
/// another raffle, which are both positions of the program's. Anchor
/// compares the address before it creates anything.
#[test]
fn the_position_is_the_wallets_own_in_the_raffle() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let other = claims.holder();
    let next = claims.another_raffle(NONCE + 1);
    let (pig, elsewhere, theirs) = (claims.pig(), claims.pig(), claims.pig_of(&other.pubkey()));
    // Another wallet's position here, and this wallet's in the next raffle.
    claims.claim_by(&other, &[theirs]);
    assert_eq!(
        try_claim(&mut claims.test, &wallet, next, &[elsewhere]),
        Ok(())
    );
    let (own, _) = pda::entry_position(&claims.raffle, &wallet.pubkey());
    let (others, _) = pda::entry_position(&claims.raffle, &other.pubkey());
    let (in_the_next, _) = pda::entry_position(&next, &wallet.pubkey());
    for position in [others, in_the_next] {
        assert_eq!(
            claims.test.svm.get_account(&position).unwrap().owner,
            raffles::ID
        );
    }
    let before = claims.counts();

    for in_its_place in [
        others,
        in_the_next,
        // The NFT's receipt, the raffle, and an address of nobody's.
        pda::entry_receipt(&claims.raffle, &pig.mint).0,
        claims.raffle,
        Keypair::new().pubkey(),
    ] {
        let mut claim = claims.instruction(std::slice::from_ref(&pig));
        assert_eq!(claim.accounts[3].pubkey, own);
        claim.accounts[3].pubkey = in_its_place;
        assert_eq!(
            refused_at(&mut claims.test, claim, &wallet, "entry_position"),
            u32::from(ErrorCode::ConstraintSeeds)
        );
    }
    assert!(claims.nothing_at(&wallet.pubkey(), std::slice::from_ref(&pig)));
    assert_eq!(claims.counts(), before);
    // The other wallet's position is as it was: one entry.
    let others = claims.position_of(&other.pubkey()).unwrap();
    assert_eq!((others.wallet, others.entries_claimed), (other.pubkey(), 1));

    claims.claim(&[pig]);
    let position = claims.position().unwrap();
    assert_eq!(
        (position.raffle, position.wallet),
        (claims.raffle, wallet.pubkey())
    );
}

/// A claim writes three of its own accounts: the wallet, which pays, the
/// raffle, which counts, and the position. One that a claim doesn't pass as
/// writable fails. Where the position is still to be created, the system
/// program refuses to create it for a wallet or at an address that the claim
/// can't write: that is the runtime's error, and no program's. Where it
/// exists, Anchor names the account.
#[test]
fn a_claim_writes_its_wallet_its_raffle_and_its_position() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let pigs = claims.pigs(2);
    let read_only = |claims: &Claims, nft: &Nft, account: usize| {
        let mut claim = claims.instruction(std::slice::from_ref(nft));
        assert!(claim.accounts[account].is_writable);
        claim.accounts[account].is_writable = false;
        claim
    };
    let (wallets, raffles, positions) = (0, 2, 3);

    // The wallet's first claim, which opens its position.
    for account in [wallets, positions] {
        let claim = read_only(&claims, &pigs[0], account);
        let failed = fail(&mut claims.test, &[claim], &[&wallet]);
        assert_eq!(
            failed.err,
            TransactionError::InstructionError(0, InstructionError::PrivilegeEscalation),
            "{}",
            failed.meta.pretty_logs()
        );
    }
    let claim = read_only(&claims, &pigs[0], raffles);
    assert_eq!(
        refused_at(&mut claims.test, claim, &wallet, "raffle"),
        u32::from(ErrorCode::ConstraintMut)
    );
    assert!(claims.nothing_at(&wallet.pubkey(), &pigs));

    // A later one, which finds it.
    claims.claim(&pigs[..1]);
    for (account, name) in [
        (wallets, "wallet"),
        (raffles, "raffle"),
        (positions, "entry_position"),
    ] {
        let claim = read_only(&claims, &pigs[1], account);
        assert_eq!(
            refused_at(&mut claims.test, claim, &wallet, name),
            u32::from(ErrorCode::ConstraintMut),
            "{name}"
        );
    }
    assert_eq!(claims.counts(), (1, 2));
    claims.claim(&pigs[1..]);
}

/// The system program is the one that creates the position and the
/// receipts. Another program in its place fails in Anchor, before anything
/// is asked of it.
#[test]
fn claim_entries_creates_its_accounts_through_the_system_program() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let pig = claims.pig();
    let mut claim = claims.instruction(std::slice::from_ref(&pig));
    assert_eq!(claim.accounts[4].pubkey, system_program::ID);

    for program in [spl_token::ID, mpl_core::ID, raffles::ID] {
        claim.accounts[4].pubkey = program;
        assert_eq!(
            refused_at(&mut claims.test, claim.clone(), &wallet, "system_program"),
            u32::from(ErrorCode::InvalidProgramId)
        );
    }
    assert!(claims.nothing_at(&wallet.pubkey(), &[pig]));
}

/// The event authority is the program's own, and the program is among the
/// accounts: the runtime needs it there for the event (docs/instructions.md,
/// section 1).
#[test]
fn a_claims_event_accounts_are_the_programs_own() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let nft = claims.piggy(SOL_GANG);
    let claim = claims.instruction(std::slice::from_ref(&nft));
    // The last two of the instruction's own, before the NFT's.
    let (event_authority, program) = (CLAIM_ACCOUNTS - 2, CLAIM_ACCOUNTS - 1);
    assert_eq!(
        claim.accounts[event_authority].pubkey,
        pda::event_authority().0
    );
    assert_eq!(claim.accounts[program].pubkey, raffles::ID);

    let mut wrong = claim.clone();
    wrong.accounts[event_authority].pubkey = wallet.pubkey();
    assert_eq!(
        refused_at(&mut claims.test, wrong, &wallet, "event_authority"),
        u32::from(ErrorCode::ConstraintAddress)
    );

    let mut wrong = claim;
    wrong.accounts[program].pubkey = mpl_token_metadata::ID;
    let failed = fail(&mut claims.test, &[wrong], &[&wallet]);
    assert_eq!(
        failed.err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount),
        "{}",
        failed.meta.pretty_logs()
    );

    claims.claim(&[nft]);
}

/// The data is the rule indexes: their count, then a byte each. Data that
/// stops short of that doesn't read as the argument, and fails in Anchor.
#[test]
fn a_claim_whose_data_is_not_its_rule_indexes_is_refused() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let nfts = [claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG)];
    let claim = claims.instruction(&nfts);
    // The discriminator, the count and the two indexes.
    assert_eq!(
        claim.data,
        raffles::instruction::ClaimEntries {
            rule_indexes: vec![SOL_GANG, GIRL_GANG]
        }
        .data()
    );
    assert_eq!(claim.data[8..], [2, 0, 0, 0, SOL_GANG, GIRL_GANG]);

    // One index short of its count, and no argument at all.
    for len in [claim.data.len() - 1, 8] {
        let mut cut = claim.clone();
        cut.data.truncate(len);
        let failed = fail(&mut claims.test, &[cut], &[&wallet]);
        assert_eq!(
            custom_error(&failed),
            u32::from(ErrorCode::InstructionDidNotDeserialize)
        );
    }
    // A count of more indexes than the program has memory for, which is 32
    // KiB: Borsh sets the memory aside before it reads an index, and the
    // program stops there. That is the runtime's error, without a number,
    // and nothing of the claim is read.
    for count in [100_000_u32, u32::MAX] {
        let mut announced = claim.clone();
        announced.data.truncate(8);
        announced.data.extend_from_slice(&count.to_le_bytes());
        let failed = fail(&mut claims.test, &[announced], &[&wallet]);
        assert_eq!(
            failed.err,
            TransactionError::InstructionError(0, InstructionError::ProgramFailedToComplete),
            "{count}"
        );
    }
    assert!(claims.nothing_at(&wallet.pubkey(), &nfts));

    claims.test.send(&[claim], &[&wallet]);
}

// The raffle's own rules.

/// Spec D14, E-A2 and E-A6: a claim is checked against the rules the raffle
/// copied when it was created, and never against the config's. A change of
/// the config's rules reaches the raffles created after it: an NFT that was
/// a Piggy stays one in a raffle that exists, and one that became a Piggy
/// isn't one there. That holds for a rule of either kind.
#[test]
fn a_claim_is_checked_against_the_raffles_own_rules() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let (old, old_pig) = (claims.piggy(SOL_GANG), claims.pig());
    let earlier = claims.raffle;

    // The creator's key is replaced, and Piggy Gang's collection with it:
    // the config's rules name another of each.
    let successor = Keypair::new();
    let next_collection = core_collection(&mut claims.test);
    let deployer = claims.deployer.insecure_clone();
    let update = ConfigUpdate {
        membership_rules: Some(piggy_rules(
            successor.pubkey(),
            claims.test.payer.pubkey(),
            next_collection,
        )),
        ..ConfigUpdate::default()
    };
    claims
        .test
        .send(&[update_config(deployer.pubkey(), update)], &[&deployer]);
    let later = raffle(&mut claims.test, &deployer, NONCE + 1);
    let mint = piggy(&mut claims.test, &successor, "PSG", wallet.pubkey());
    let new = Nft::token(SOL_GANG, &wallet.pubkey(), &mint);
    let asset = core_collection_asset(&mut claims.test, next_collection, wallet.pubkey());
    let new_pig = Nft::asset(PIGGY_GANG, &asset);
    let not_met = u32::from(RaffleError::MembershipRuleNotMet);
    let claim_in = |claims: &mut Claims, raffle, nft: &Nft| {
        try_claim(&mut claims.test, &wallet, raffle, std::slice::from_ref(nft))
    };

    for (old, new) in [(&old, &new), (&old_pig, &new_pig)] {
        assert_eq!(claim_in(&mut claims, earlier, old), Ok(()));
        assert_eq!(claim_in(&mut claims, earlier, new), Err(not_met));
        assert_eq!(claim_in(&mut claims, later, new), Ok(()));
        assert_eq!(claim_in(&mut claims, later, old), Err(not_met));
    }
}

// Mainnet's Piggies.

// Where a rule's fields are in a metadata account whose strings are padded
// to their longest: every Piggy's today (holder-proof §3).
const UPDATE_AUTHORITY: std::ops::Range<usize> = 1..33;
const SYMBOL: std::ops::Range<usize> = 105..115;
const FIRST_CREATOR_VERIFIED: usize = 358;

/// Holder-proof §3 and §5: mainnet's rules admit mainnet's own Piggies. The
/// two are metadata accounts as mainnet has them, among the fixtures: SOL
/// Gang #6545, and Girl Gang #1310, which has no token standard, like every
/// Girl Gang pig. Neither has a collection. The rules are the values
/// `init_config` takes on mainnet (PIG-175).
#[test]
fn mainnets_rules_admit_mainnets_piggies() {
    let mut test = Test::new();
    test.init_config(ConfigSettings {
        membership_rules: mainnet_rules(),
        ..settings(0)
    });
    test.set_time(NOW);
    let deployer = test.deployer.insecure_clone();
    // A Piggy enters a raffle once: each claim that goes through has a
    // raffle of its own.
    let [raffle, second, third] =
        [NONCE, NONCE + 1, NONCE + 2].map(|nonce| raffle(&mut test, &deployer, nonce));
    let wallet = test.stranger();
    let sol = mainnet_piggy(&mut test, "sol_gang_metadata", wallet.pubkey());
    let girl = mainnet_piggy(&mut test, "girl_gang_metadata", wallet.pubkey());
    let (sol_gang, girl_gang) = (metadata(&test, &sol), metadata(&test, &girl));
    assert_eq!(
        (sol_gang.token_standard, girl_gang.token_standard),
        (Some(TokenStandard::NonFungible), None)
    );
    assert_eq!((sol_gang.collection, girl_gang.collection), (None, None));
    // The third rule is Piggy Gang's collection, which is among the fixtures
    // too.
    assert_eq!(
        mainnet_rules()[2].address,
        fixture_account("piggy_gang_collection").0
    );
    let nfts = [
        Nft::token(SOL_GANG, &wallet.pubkey(), &sol),
        Nft::token(GIRL_GANG, &wallet.pubkey(), &girl),
    ];
    let claim_in = |test: &mut Test, raffle, nfts: &[Nft]| try_claim(test, &wallet, raffle, nfts);
    let claim = |test: &mut Test, nfts: &[Nft]| claim_in(test, second, nfts);
    let not_met = Err(u32::from(RaffleError::MembershipRuleNotMet));

    assert_eq!(claim_in(&mut test, raffle, &nfts), Ok(()));
    for nft in &nfts {
        assert_eq!(
            test.entry_receipt(&raffle, &nft.mint).unwrap().nft,
            nft.mint
        );
    }

    // Each under the other collection's rule.
    let misfiled = [
        Nft::token(GIRL_GANG, &wallet.pubkey(), &sol),
        Nft::token(SOL_GANG, &wallet.pubkey(), &girl),
    ];
    for nft in &misfiled {
        assert_eq!(claim(&mut test, std::slice::from_ref(nft)), not_met);
    }

    // 32 Piggies have a longer account: 679 bytes, where the others have 607
    // (holder-proof §3).
    let girl_gang_metadata = Metadata::find_pda(&girl).0;
    edit(&mut test, &girl_gang_metadata, |account| {
        assert_eq!(account.data.len(), 607);
        account.data.resize(679, 0);
    });
    assert_eq!(claim(&mut test, &nfts), Ok(()));
    let claim = |test: &mut Test, nfts: &[Nft]| claim_in(test, third, nfts);

    // The three assets on mainnet that name the creator and are no Piggy
    // (holder-proof §3). #293 and #835: the creator isn't verified.
    let sol_gang_metadata = Metadata::find_pda(&sol).0;
    let piggy = test.svm.get_account(&sol_gang_metadata).unwrap();
    assert_eq!(piggy.data[SYMBOL], *b"PSG\0\0\0\0\0\0\0");
    assert_eq!(piggy.data[FIRST_CREATOR_VERIFIED], 1);
    edit(&mut test, &sol_gang_metadata, |account| {
        account.data[FIRST_CREATOR_VERIFIED] = 0
    });
    assert_eq!(claim(&mut test, &nfts[..1]), not_met);

    // Honorary Piggy 1: the creator verified, as its own update authority,
    // with the symbol `HPSG`.
    let creator = mainnet_rules()[0].address;
    edit(&mut test, &sol_gang_metadata, |account| {
        account.data = piggy.data.clone();
        account.data[UPDATE_AUTHORITY].copy_from_slice(creator.as_ref());
        account.data[SYMBOL].copy_from_slice(b"HPSG\0\0\0\0\0\0");
    });
    assert_eq!(claim(&mut test, &nfts[..1]), not_met);
    // Either of the two is enough to keep it out.
    edit(&mut test, &sol_gang_metadata, |account| {
        account.data = piggy.data.clone();
        account.data[SYMBOL].copy_from_slice(b"HPSG\0\0\0\0\0\0");
    });
    assert_eq!(claim(&mut test, &nfts[..1]), not_met);
    edit(&mut test, &sol_gang_metadata, |account| {
        account.data = piggy.data.clone();
        account.data[UPDATE_AUTHORITY].copy_from_slice(creator.as_ref());
    });
    assert_eq!(claim(&mut test, &nfts[..1]), not_met);

    edit(&mut test, &sol_gang_metadata, |account| {
        account.data = piggy.data.clone()
    });
    assert_eq!(claim(&mut test, &nfts), Ok(()));
}

/// Holder-proof §3 and §5: mainnet's third rule admits a pig of Piggy Gang's
/// as mainnet has it, among the fixtures: #2369, an asset of the collection
/// without a plugin of its own, like all 745 of them (prize escrow §3). So a
/// wallet with a mainnet pig of each collection claims with the three at
/// once.
///
/// `scripts/dump-fixtures.sh` reads the pig again. One that has gained a
/// plugin by then shows here.
#[test]
fn mainnets_core_rule_admits_a_mainnet_pig() {
    let mut test = Test::new();
    test.init_config(ConfigSettings {
        membership_rules: mainnet_rules(),
        ..settings(0)
    });
    test.set_time(NOW);
    let deployer = test.deployer.insecure_clone();
    let [raffle, next] = [NONCE, NONCE + 1].map(|nonce| raffle(&mut test, &deployer, nonce));
    let wallet = test.stranger();
    let (collection, pig) = mainnet_pig(&mut test, wallet.pubkey());
    assert_eq!(mainnet_rules()[usize::from(PIGGY_GANG)].address, collection);
    let asset = core_asset_at(&test, &pig);
    assert_eq!(asset.base.name, "#2369");
    assert_eq!(
        asset.base.update_authority,
        UpdateAuthority::Collection(collection)
    );
    assert!(asset.plugin_header.is_none());
    let claim_in = |test: &mut Test, raffle, nfts: &[Nft]| try_claim(test, &wallet, raffle, nfts);
    let core = Nft::asset(PIGGY_GANG, &pig);

    assert_eq!(
        claim_in(&mut test, raffle, std::slice::from_ref(&core)),
        Ok(())
    );
    // The pig's receipt is at its mainnet address's, in this raffle.
    assert_eq!(test.entry_receipt(&raffle, &pig).unwrap().nft, pig);

    // With SOL Gang #6545 and Girl Gang #1310: the three collections in one
    // claim, in the next raffle.
    let sol = mainnet_piggy(&mut test, "sol_gang_metadata", wallet.pubkey());
    let girl = mainnet_piggy(&mut test, "girl_gang_metadata", wallet.pubkey());
    let full_gang = [
        Nft::token(SOL_GANG, &wallet.pubkey(), &sol),
        Nft::token(GIRL_GANG, &wallet.pubkey(), &girl),
        core.clone(),
    ];
    assert_eq!(claim_in(&mut test, next, &full_gang), Ok(()));
    let position = test.entry_position(&next, &wallet.pubkey()).unwrap();
    assert_eq!(
        (position.entries_claimed, position.collections_seen),
        (3, FULL_GANG)
    );

    // As the dump has it, the pig is in the wallet that holds it on mainnet,
    // and that wallet's to claim with.
    let (_, as_dumped) = fixture_account("piggy_gang_asset");
    test.svm.set_account(pig, as_dumped).unwrap();
    assert_ne!(core_owner(&test, &pig), wallet.pubkey());
    assert_eq!(
        claim_in(&mut test, next, &[core]),
        Err(u32::from(RaffleError::NftNotHeld))
    );
}

// The fixture set's stand-ins.

/// Where `scripts/fixtures/localnet.sh` writes the stand-ins' dumps: among
/// the fixtures here.
const STAND_INS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/stand-ins");

/// The fixture set's membership rules, in the form its manifest has them.
fn fixture_rules(json: &serde_json::Value) -> [MembershipRule; 3] {
    let rule = |slot: usize| {
        let rule = &json[slot];
        let key = |field: &str| {
            rule[field]
                .as_str()
                .map_or(Pubkey::default(), |key| key.parse().unwrap())
        };
        let mut symbol = [0; MembershipRule::SYMBOL_LEN];
        if let Some(text) = rule["symbol"].as_str() {
            symbol[..text.len()].copy_from_slice(text.as_bytes());
        }
        MembershipRule {
            kind: u8::try_from(rule["kind"].as_u64().unwrap()).unwrap(),
            address: key("address"),
            update_authority: key("update_authority"),
            symbol,
        }
    };
    [rule(0), rule(1), rule(2)]
}

/// The devnet fixture set (PIG-115), as `scripts/fixtures` builds it on a
/// local validator with the Token Metadata and mpl-core programs among the
/// fixtures here: each stand-in passes the rule of its collection, and every
/// look-alike fails the rule it imitates (spec E-E5): the backstop to the
/// service's filter (spec E-I2). Devnet's set has the same structure, from
/// another seed.
///
/// A dump is a stand-in's metadata account, or its asset. Nobody here signs
/// for the fixture wallet that holds one, so the wallet here holds a clone:
/// the metadata for a mint of its own, and the asset with the wallet as its
/// owner. As dumped, an asset is its fixture wallet's, and no other wallet
/// claims with it (spec E-E4).
#[test]
fn the_fixture_sets_stand_ins_pass_and_its_look_alikes_fail() {
    let manifest = std::fs::read_to_string(format!("{STAND_INS}/cases.json")).unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    let mut test = Test::new();
    test.init_config(ConfigSettings {
        membership_rules: fixture_rules(&manifest["membership_rules"]),
        ..settings(0)
    });
    test.set_time(NOW);
    let deployer = test.deployer.insecure_clone();
    let raffle = raffle(&mut test, &deployer, NONCE);
    let wallet = test.stranger();
    let claim = |test: &mut Test, nft: Nft| try_claim(test, &wallet, raffle, &[nft]);
    // What the rule says of each case, by the kind of its rule.
    let (mut passed, mut failed) = ([0; 2], [0; 2]);

    for case in manifest["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let rule_index = u8::try_from(case["rule_slot"].as_u64().unwrap()).unwrap();
        let file = case["file"].as_str().unwrap();
        let (address, account) = dumped_account(&format!("{STAND_INS}/{file}.json"));
        let is_asset = account.owner == mpl_core::ID;
        let nft = if is_asset {
            test.svm.set_account(address, account.clone()).unwrap();
            assert_eq!(
                claim(&mut test, Nft::asset(rule_index, &address)),
                Err(u32::from(RaffleError::NftNotHeld)),
                "{name}, as dumped"
            );
            cloned_asset(&mut test, address, account, wallet.pubkey());
            Nft::asset(rule_index, &address)
        } else {
            let mint = cloned_piggy(&mut test, account, wallet.pubkey());
            Nft::token(rule_index, &wallet.pubkey(), &mint)
        };

        if case["accepted"].as_bool().unwrap() {
            assert_eq!(claim(&mut test, nft), Ok(()), "{name}");
            passed[usize::from(is_asset)] += 1;
        } else {
            assert_eq!(
                claim(&mut test, nft),
                Err(u32::from(RaffleError::MembershipRuleNotMet)),
                "{name}"
            );
            failed[usize::from(is_asset)] += 1;
        }
    }

    // A stand-in of each collection, and holder-proof §7's look-alikes: six
    // of Token Metadata's, with the pig claimed under its sister
    // collection's rule, and the two Core ones, an asset of another
    // collection and one under an address.
    assert_eq!((passed, failed), ([2, 1], [6, 2]));
}

// A claim's size and its compute.

/// The Token Metadata NFTs that PIG-133 sized a claim's transaction for, its
/// Core assets, and its mix: SOL Gang, Girl Gang and Piggy Gang in turn,
/// which is this many Token Metadata NFTs and Core assets.
const BATCH: usize = 8;
const CORE_BATCH: usize = 12;
const MIXED_BATCH: (usize, usize) = (6, 3);

/// The claim that costs the most compute and still fits one transaction,
/// under rules like mainnet's, which have one Core collection: a wallet's
/// eleven NFTs, ten for the cap and one that completes the Full Gang set
/// past it. A set has a Piggy of each Token Metadata collection, so two of
/// the eleven are Token Metadata NFTs, and nine Core assets leave room for
/// no third.
const DEAREST_CLAIM: (usize, usize) = (2, 9);

/// What a compute-unit limit has to cover of a claim, where nothing
/// simulated it (PIG-133 §4.4).
const FALLBACK_COMPUTE_LIMIT: u64 = 150_000;
/// The most that Anchor's check for an account passed twice adds to a claim.
/// Anchor puts the keys of the accounts that it writes back, the raffle and
/// the position, into a hash set before the handler runs. Where the hashes
/// of the two share the set's 7-bit tag, which is one pair in 128, the set
/// compares the keys in full: 21 units in the tests. The margin is wider,
/// since a later Anchor or compiler may spend it differently.
const DUPLICATE_CHECK_UNITS: u64 = 50;

/// A claim by `wallet` in `raffle` with `nfts`, as a wallet sends it: the
/// wallet pays its own fee, behind the two instructions that set a
/// compute-unit limit and a price.
fn as_a_wallet_sends_it(wallet: Pubkey, raffle: Pubkey, nfts: &[Nft]) -> [Instruction; 3] {
    let [limit, price] = priority_fee(200_000, 10_000);
    [limit, price, claim_entries(wallet, raffle, nfts)]
}

/// PIG-133 sized a claim by its transaction, with one rule of bytes. The
/// instruction is the real one, with the wallet's position, the system
/// program, each NFT's receipt and the two accounts of the event, and it is
/// PIG-133's rule with the event's 34 bytes on top (docs/events.md, section
/// 7): an NFT costs its kind's bytes wherever it stands in a claim, on top
/// of what every claim costs. The batches that PIG-133 sized fit, and none
/// of them takes one more NFT.
#[test]
fn a_claims_transaction_is_pig_133s_rule_and_the_events_accounts() {
    let claims = Claims::new();
    // The payer claims here: a wallet that pays its own fee signs once.
    let wallet = claims.test.payer.pubkey();
    // Addresses are all a transaction's size depends on.
    let piggies: Vec<Nft> = (0..14)
        .map(|place| {
            let rule_index = if place % 2 == 0 { SOL_GANG } else { GIRL_GANG };
            Nft::token(rule_index, &wallet, &Keypair::new().pubkey())
        })
        .collect();
    let pigs: Vec<Nft> = (0..14)
        .map(|_| Nft::asset(PIGGY_GANG, &Keypair::new().pubkey()))
        .collect();
    // A claim with `tm` Token Metadata NFTs and `core` assets, the kinds in
    // turn while both last: two Piggies, then a pig.
    let mix = |(tm, core): (usize, usize)| -> Vec<Nft> {
        let (mut piggies, mut pigs) = (piggies[..tm].iter(), pigs[..core].iter());
        let mut nfts = Vec::new();
        while nfts.len() < tm + core {
            nfts.extend(piggies.by_ref().take(2).cloned());
            nfts.extend(pigs.by_ref().take(1).cloned());
        }
        nfts
    };
    assert_eq!(
        mix(MIXED_BATCH)
            .iter()
            .map(|nft| nft.rule_index)
            .collect::<Vec<u8>>(),
        [SOL_GANG, GIRL_GANG, PIGGY_GANG].repeat(3)
    );
    let bytes = |of: (usize, usize)| {
        let message = Message::new_with_blockhash(
            &as_a_wallet_sends_it(wallet, claims.raffle, &mix(of)),
            Some(&wallet),
            &claims.test.svm.latest_blockhash(),
        );
        assert_eq!(message.header.num_required_signatures, 1);
        wire_size(&message)
    };

    // Each NFT costs its kind's bytes, on top of what every claim costs,
    // whatever the claim's other NFTs are.
    let per_tm = bytes((2, 0)) - bytes((1, 0));
    let per_core = bytes((0, 2)) - bytes((0, 1));
    let fixed = bytes((0, 1)) - per_core;
    for tm in 0..=piggies.len() {
        for core in 0..=pigs.len() {
            if tm + core > 0 {
                assert_eq!(
                    bytes((tm, core)),
                    fixed + tm * per_tm + core * per_core,
                    "{tm} and {core}"
                );
            }
        }
    }
    let fits = |of: (usize, usize)| bytes(of) <= MAX_TRANSACTION_BYTES;
    let most = |of: fn(usize) -> (usize, usize)| {
        (1..=piggies.len())
            .take_while(|&count| fits(of(count)))
            .last()
            .unwrap()
    };
    let (most_tm, most_core) = (most(|tm| (tm, 0)), most(|core| (0, core)));

    // The figures docs/instructions.md gives: PIG-133's rule, with the 34
    // bytes of the event.
    assert_eq!((fixed, per_tm, per_core), (400, 100, 67));
    assert_eq!((most_tm, most_core), (BATCH, CORE_BATCH));
    assert_eq!(
        (
            bytes((BATCH, 0)),
            bytes((0, CORE_BATCH)),
            bytes(MIXED_BATCH)
        ),
        (1_200, 1_204, 1_201)
    );
    for figure in [
        format!("{fixed} bytes before its first NFT"),
        format!("{per_tm} for each Token Metadata NFT"),
        format!("A Core asset is {per_core}"),
        format!("`{fixed} + {per_tm} × Token Metadata + {per_core} × Core ≤ 1,232`"),
        format!(
            "{BATCH} Token Metadata NFTs, which is {} bytes of the {}",
            grouped(bytes((BATCH, 0))),
            grouped(MAX_TRANSACTION_BYTES)
        ),
        format!(
            "{CORE_BATCH} Core assets, which is {}",
            grouped(bytes((0, CORE_BATCH)))
        ),
        format!(
            "{} Token Metadata NFTs and {} Core assets: {} bytes",
            MIXED_BATCH.0,
            MIXED_BATCH.1,
            grouped(bytes(MIXED_BATCH))
        ),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
    // None of PIG-133's batches takes one more of its NFTs: not a ninth
    // Token Metadata NFT, not a thirteenth Core asset, and not the mix's
    // tenth, which is SOL Gang's. Five of each kind are three bytes too
    // many.
    for of in [(BATCH, 0), (0, CORE_BATCH), MIXED_BATCH] {
        assert!(fits(of), "{of:?}");
    }
    for of in [
        (BATCH + 1, 0),
        (0, CORE_BATCH + 1),
        (MIXED_BATCH.0 + 1, MIXED_BATCH.1),
    ] {
        assert!(!fits(of), "{of:?}");
    }
    assert_eq!(bytes((5, 5)), MAX_TRANSACTION_BYTES + 3);

    // What a wallet enters in a raffle at the most: the ten NFTs of the
    // cap, and two more that complete the Full Gang set past it, in its
    // last claim. Ten Core assets are one transaction. Ten Token Metadata
    // NFTs are two, of which the first takes eight, and any ten are two at
    // the most.
    let cap = usize::from(MAX_ENTRY_CAP);
    assert!(fits((0, cap)) && !fits((cap, 0)));
    for tm in 0..=cap {
        let core = cap - tm;
        // What doesn't fit one goes in two: up to eight Token Metadata
        // NFTs, and then the rest.
        let first = tm.min(BATCH);
        assert!(fits((first, 0)) && fits((tm - first, core)), "{tm}");
        // The two that complete the set need no third: they go with the
        // rest, or are a claim of their own behind ten that fit one,
        // whichever kinds the two are of.
        for (more_tm, more_core) in [(2, 0), (1, 1), (0, 2)] {
            let with_the_rest = fits((tm - first + more_tm, core + more_core));
            let on_their_own = fits((tm, core)) && fits((more_tm, more_core));
            assert!(with_the_rest || on_their_own, "{tm}, and {more_tm}");
        }
    }
    // The largest claim there is under rules like mainnet's, with one Core
    // collection, that fits one transaction: eleven NFTs, of which one
    // completes the set past the cap. Its set has two Token Metadata NFTs
    // at the least, and nine Core assets leave room for those two. A
    // wallet's twelve are ten of one collection and one of each other,
    // which is too many bytes whichever collection the ten are of.
    assert!(fits(DEAREST_CLAIM) && !fits((DEAREST_CLAIM.0 + 1, DEAREST_CLAIM.1 - 1)));
    assert_eq!(DEAREST_CLAIM.0 + DEAREST_CLAIM.1, cap + 1);
    for twelve in [(cap + 1, 1), (2, cap)] {
        assert!(!fits(twelve), "{twelve:?}");
    }
}

/// What a claim's compute comes to with the receipts (PIG-133 §4). A
/// receipt is most of what an NFT costs: the search for its bump, its
/// create and its write. The search varies with the address:
/// `find_program_address` tries 255 first, and each further try costs 1,500
/// units, for the wallet's position as for a receipt. So a claim's compute
/// is what it costs when every address is found at once, which is the same
/// for the same batch, and 1,500 units for each further try, which differs
/// from one wallet and one NFT to the next.
///
/// One claim in 128 costs some twenty units more than that: Anchor's check
/// for an account that is passed twice, where the raffle's address and the
/// position's hash alike (`DUPLICATE_CHECK_UNITS`). It is the same for a
/// wallet's every claim in a raffle, so two claims of one wallet in one
/// raffle compare exactly, and two in different raffles to within it.
///
/// Compute is no limit: the largest claim that fits a transaction stays
/// under PIG-133's fallback limit with more tries than one claim in ten
/// thousand needs. A claim that was simulated asks for what it used and a
/// tenth on top.
#[test]
fn a_claims_compute_is_its_receipts_and_stays_within_pig_133s_limit() {
    let mut claims = Claims::new();
    // The payer holds the NFTs here, and claims with them: a wallet that
    // pays its own fee signs once.
    let wallet = claims.test.payer.pubkey();
    let piggies: Vec<Nft> = (0..BATCH)
        .map(|place| {
            let (rule_index, symbol) = if place % 2 == 0 {
                (SOL_GANG, "PSG")
            } else {
                (GIRL_GANG, "PGG")
            };
            let mint = piggy(&mut claims.test, &claims.creator, symbol, wallet);
            Nft::token(rule_index, &wallet, &mint)
        })
        .collect();
    let pigs: Vec<Nft> = (0..usize::from(MAX_ENTRY_CAP))
        .map(|_| {
            let asset = core_collection_asset(&mut claims.test, claims.collection, wallet);
            Nft::asset(PIGGY_GANG, &asset)
        })
        .collect();
    let in_turn: Vec<Nft> = (0..MIXED_BATCH.1)
        .flat_map(|turn| {
            [
                piggies[2 * turn].clone(),
                piggies[2 * turn + 1].clone(),
                pigs[turn].clone(),
            ]
        })
        .collect();
    // A Piggy of each Token Metadata collection and nine pigs: ten entries,
    // and the eleventh NFT completes the set past the cap.
    let dearest: Vec<Nft> = [&piggies[..DEAREST_CLAIM.0], &pigs[..DEAREST_CLAIM.1]].concat();
    assert_eq!(
        (dearest[0].rule_index, dearest[1].rule_index),
        (SOL_GANG, GIRL_GANG)
    );
    // An NFT enters a raffle once, and a wallet ten of them: each claim
    // that is measured has a raffle of its own, or says that it hasn't.
    let mut nonce = NONCE;
    let mut next_raffle = |claims: &mut Claims| {
        nonce += 1;
        claims.another_raffle(nonce)
    };
    // The wallet's claim in `raffle` with `nfts`: the units it used, and
    // how many of them went into further tries for a bump.
    let measure = |claims: &mut Claims, raffle: Pubkey, nfts: &[Nft]| -> (u64, u64) {
        let searched: u64 = nfts
            .iter()
            .map(|nft| pda::entry_receipt(&raffle, &nft.mint).1)
            // Anchor searches for the position's bump with every claim.
            .chain([pda::entry_position(&raffle, &wallet).1])
            .map(|bump| u64::from(u8::MAX - bump))
            .sum();
        let before = claims.test.raffle(&raffle).unwrap().total_entries;
        let sent = claims
            .test
            .send(&as_a_wallet_sends_it(wallet, raffle, nfts), &[]);
        let event = sent.event::<EntriesClaimed>();
        assert_eq!(event.nfts.len(), nfts.len());
        assert_eq!(event.range.start, before);
        let units = sent.meta.compute_units_consumed;
        (units, UNITS_PER_TRY * searched)
    };
    // What a claim costs when every address is found at the first try.
    let found_at_once = |(units, searching): (u64, u64)| units - searching;

    // PIG-133's batch of Token Metadata NFTs, the most Core assets that the
    // cap allows, its mix, and the dearest claim that fits a transaction,
    // each a wallet's first claim in a raffle. The last two complete the
    // Full Gang set, and add the bonus.
    let first = [&piggies[..], &pigs[..], &in_turn[..], &dearest[..]].map(|nfts| {
        let raffle = next_raffle(&mut claims);
        measure(&mut claims, raffle, nfts)
    });
    let [tm_batch, core_batch, mixed_batch, dearest_claim] = first.map(found_at_once);

    // One NFT of each kind, as a wallet's first claim, and the next one of
    // its collection as its second: what a claim costs before its first NFT,
    // what an NFT adds, and what opening the position costs.
    let raffle = next_raffle(&mut claims);
    assert_eq!(claims.test.entry_position(&raffle, &wallet), None);
    let one_tm = found_at_once(measure(&mut claims, raffle, &piggies[..1]));
    assert_eq!(piggies[2].rule_index, piggies[0].rule_index);
    let next_tm = found_at_once(measure(&mut claims, raffle, &piggies[2..3]));
    assert_eq!(
        claims
            .test
            .entry_position(&raffle, &wallet)
            .unwrap()
            .ranges()
            .len(),
        2
    );
    let raffle = next_raffle(&mut claims);
    let one_core = found_at_once(measure(&mut claims, raffle, &pigs[..1]));
    let next_core = found_at_once(measure(&mut claims, raffle, &pigs[1..2]));
    let per_tm = (tm_batch - one_tm) / (BATCH as u64 - 1);
    let per_core = (core_batch - one_core) / (u64::from(MAX_ENTRY_CAP) - 1);
    let (opening_tm, opening_core) = (one_tm - next_tm, one_core - next_core);

    // Lamports at every receipt's address change nothing: the claim creates
    // a receipt the same way with or without them (PIG-133 §5).
    let raffle = next_raffle(&mut claims);
    let least = rent(&claims.test, 0);
    for nft in &piggies {
        let (receipt, _) = pda::entry_receipt(&raffle, &nft.mint);
        claims.test.svm.airdrop(&receipt, least).unwrap();
    }
    let prefunded = found_at_once(measure(&mut claims, raffle, &piggies));

    println!(
        "claim_entries, with every address found at the first try:\n\
         {BATCH} Token Metadata NFTs took {tm_batch} compute units, {} Core assets {core_batch}, \
         {} Token Metadata NFTs with {} Core assets {mixed_batch}, and {} with {} \
         {dearest_claim}\n\
         one Token Metadata NFT took {one_tm}, and each further one {per_tm}; one Core asset \
         {one_core}, and each further one {per_core}\n\
         opening the position took {opening_tm} of a first claim\n\
         as measured, with the searches: {first:?}",
        pigs.len(),
        MIXED_BATCH.0,
        MIXED_BATCH.1,
        DEAREST_CLAIM.0,
        DEAREST_CLAIM.1,
    );

    // The same batch costs the same, whatever its addresses are, once the
    // searches are taken out of it: to within what Anchor's duplicate check
    // adds for one raffle and position in 128, since the two claims are in
    // raffles of their own.
    assert!(
        prefunded.abs_diff(tm_batch) <= DUPLICATE_CHECK_UNITS,
        "{prefunded}, {tm_batch}"
    );
    // Opening the position costs the same next to an NFT of either kind,
    // but for the few units by which counting a claim's collections differs
    // from one rule's place to another's. Each is the difference of a
    // wallet's two claims in one raffle, which the duplicate check costs
    // the same.
    assert!(
        opening_tm.abs_diff(opening_core) < 10,
        "{opening_tm}, {opening_core}"
    );
    // A cluster's programs may cost more than the ones LiteSVM runs, so the
    // bars are well above what the tests see.
    for batch in [tm_batch, core_batch, mixed_batch, dearest_claim] {
        assert!(batch < 90_000, "{batch}");
        assert!(batch <= dearest_claim, "{batch}");
    }
    assert!(per_core < per_tm && per_tm < 10_000, "{per_core}, {per_tm}");

    // PIG-133 §4.4: without a simulation, a claim asks for 150,000 units.
    // The dearest claim has twelve addresses to find, eleven receipts' and
    // the position's, and needs a further try for each on average. The
    // limit leaves it room for 40.
    const SPARE_TRIES: u64 = 40;
    assert!(
        dearest_claim + SPARE_TRIES * UNITS_PER_TRY < FALLBACK_COMPUTE_LIMIT,
        "{dearest_claim}"
    );
    // Fewer than one such claim in thirty thousand needs that many. A try
    // finds an address half the time, so the further tries of twelve
    // searches are the tails before the twelfth head: 40 or more of them
    // is at most eleven heads in 51 tosses.
    let searches = u64::try_from(DEAREST_CLAIM.0 + DEAREST_CLAIM.1 + 1).unwrap();
    let tosses = SPARE_TRIES + searches - 1;
    assert_eq!((searches, tosses), (12, 51));
    let at_most_eleven_heads: u128 = (0..searches)
        .map(|heads| {
            // The ways to have `heads` heads among the tosses.
            (0..heads).fold(1_u128, |ways, drawn| {
                ways * u128::from(tosses - drawn) / u128::from(drawn + 1)
            })
        })
        .sum();
    assert!(at_most_eleven_heads * 30_000 < 1_u128 << tosses);
    for figure in [
        format!("room for {SPARE_TRIES} further tries"),
        "fewer than one claim in thirty thousand".to_owned(),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
}
