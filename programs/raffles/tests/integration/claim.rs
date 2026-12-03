//! `claim_entries` (docs/instructions.md), as far as PIG-84 and PIG-143 take
//! it: when a raffle takes a claim, how a claim's batch of NFTs is read, what
//! makes a Token Metadata NFT or a Core asset a Piggy that its wallet holds,
//! each way a claim fails, and the event it emits.
//!
//! A claim proves its NFTs and enters none yet. The receipts, the positions,
//! the cap and the creator's exclusion are PIG-144, and the Full Gang bonus
//! PIG-145.
//!
//! mpl-core is the mainnet program among the fixtures. Where a test says what
//! mpl-core does, it holds for that deploy, and a refreshed fixture runs it
//! again.

use {
    crate::{
        create::{allowlist, priority_fee, stored, DAY, NONCE, NOW},
        create_core::{
            first_plugin_type_of_asset, oracle, refused_by_mpl_core, retype_plugin,
            INVALID_AUTHORITY, NO_APPROVALS,
        },
        harness::{
            claim_entries, create_raffle, create_raffle_accounts, custom_error, dumped_account,
            failed_account, failed_program, fixture_account, grouped, mainnet_rules, piggy_rules,
            settings, terms, update_config, wire_size, Nft, Sent, Test, GIRL_GANG,
            MAX_TRANSACTION_BYTES, PIGGY_GANG, SOL_GANG,
        },
        metaplex::{
            approve, cloned_asset, cloned_piggy, core_add_collection_plugin, core_add_plugin,
            core_approve_plugin_authority, core_asset_at, core_burn, core_collection,
            core_collection_asset, core_collection_asset_with, core_collection_with, core_owner,
            core_revoke_plugin_authority, core_transfer, core_update_plugin,
            create_associated_token_account, delegated, freeze_delegated, give,
            hand_update_authority, mainnet_pig, mainnet_piggy, metadata, other_token_account,
            piggy, piggy_with, plugin, print_edition_under, programmable_nft, revoke, royalties,
            set_token_standard, thaw_delegated, token, update_token_standard, Piggy,
        },
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::{
            instruction::{error::InstructionError, AccountMeta, Instruction},
            system_program,
        },
        InstructionData,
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
        error::RaffleError,
        events::EntriesClaimed,
        state::{ConfigSettings, ConfigUpdate, EntryRange, MembershipRule, PrizeKind, RaffleState},
    },
    raffles_client::pda,
    solana_account::Account,
    solana_keypair::Keypair,
    solana_message::Message,
    solana_signer::Signer,
    solana_transaction::TransactionError,
};

const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");

/// A raffle that `authority`, the config's, creates at the cluster's time: a
/// week long, with a token of its own for a prize. Returns its address.
fn raffle(test: &mut Test, authority: &Keypair, nonce: u64) -> Pubkey {
    let prize = token(test, 6);
    give(test, prize, authority.pubkey(), 1_000);
    allowlist(test, authority, PrizeKind::Mint, prize);
    let accounts = create_raffle_accounts(authority.pubkey(), nonce, prize, PrizeKind::Mint, prize);
    let terms = terms(test.now());
    test.send(
        &[create_raffle(&accounts, nonce, 100, &terms)],
        &[authority],
    );
    accounts.raffle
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

    /// The event of a claim by the wallet, as far as the claim goes yet,
    /// whatever the claim proved: nothing was entered. It names no NFT,
    /// since none has a receipt. The range is empty, where the raffle's next
    /// entry would start, and the position's fields are zero: there is no
    /// position.
    fn nothing_entered(&self) -> EntriesClaimed {
        EntriesClaimed {
            raffle: self.raffle,
            wallet: self.wallet.pubkey(),
            range: EntryRange { start: 0, count: 0 },
            bonus_entries: 0,
            entries_claimed: 0,
            collections_seen: 0,
            bonus_awarded: false,
            total_entries: 0,
            nfts: Vec::new(),
        }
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

/// A claim proves each of its NFTs, and enters none yet: it creates no
/// receipt and no position, and the raffle counts no entry. Its event says
/// what was entered, which is nothing: no NFT, and a range without an entry.
/// So a reader that folds the event records no receipt that doesn't exist.
/// The entries are PIG-144's, and this test changes with them.
#[test]
fn a_claim_proves_its_nfts_and_enters_none_yet() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let nfts = [claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG)];
    let raffle_before = claims.test.svm.get_account(&claims.raffle).unwrap();
    let lamports_before = claims.test.lamports(&wallet);

    let sent = claims.claim(&nfts);

    // One event, right under the instruction a wallet sent.
    let events = sent.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stack_height, 2);
    assert_eq!(sent.event::<EntriesClaimed>(), claims.nothing_entered());

    // The raffle is as it was, byte for byte, and counts nothing.
    assert_eq!(
        claims.test.svm.get_account(&claims.raffle).unwrap(),
        raffle_before
    );
    let raffle = claims.test.raffle(&claims.raffle).unwrap();
    assert_eq!((raffle.total_entries, raffle.open_entry_accounts), (0, 0));
    // Nothing is at the wallet's position address, nor at an NFT's receipt
    // address.
    assert_eq!(claims.test.entry_position(&claims.raffle, &wallet), None);
    let (position, _) = pda::entry_position(&claims.raffle, &wallet);
    assert_eq!(claims.test.svm.get_account(&position), None);
    for nft in &nfts {
        assert_eq!(claims.test.entry_receipt(&claims.raffle, &nft.mint), None);
        let (receipt, _) = pda::entry_receipt(&claims.raffle, &nft.mint);
        assert_eq!(claims.test.svm.get_account(&receipt), None);
    }
    // The wallet paid for nothing: the payer paid the fee, and a claim
    // creates no account yet.
    assert_eq!(claims.test.lamports(&wallet), lamports_before);
}

/// A wallet holds an NFT in any token account of its own, not only in the
/// associated one. The claim takes the account it is given.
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
    // The associated account is still the wallet's, and empty.
    assert_eq!(claims.test.tokens(&nft.accounts[0]), 0);
    assert_eq!(claims.refused(&[nft]), u32::from(RaffleError::NftNotHeld));
}

/// What makes an NFT enter a raffle is still to come, and so is what keeps
/// one out. The receipt makes an NFT enter once, whoever holds it (spec E-E3,
/// E-E9), and a raffle's creator can't enter its own raffle (spec E-E12):
/// both are PIG-144's. Until then nothing is entered, and nothing is refused
/// for having entered. This test turns around with PIG-144.
#[test]
fn nothing_keeps_an_nft_or_the_creator_out_yet() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);

    // The same NFT twice in one claim, and again in the next.
    claims.claim(&[nft.clone(), nft.clone()]);
    claims.claim(std::slice::from_ref(&nft));

    // The raffle's creator, with a Piggy of its own.
    let creator = claims.deployer.insecure_clone();
    assert_eq!(
        claims.test.raffle(&claims.raffle).unwrap().creator,
        creator.pubkey()
    );
    let mint = piggy(&mut claims.test, &claims.creator, "PSG", creator.pubkey());
    let own = Nft::token(SOL_GANG, &creator.pubkey(), &mint);
    let claim = claim_entries(creator.pubkey(), claims.raffle, &[own]);
    claims.test.send(&[claim], &[&creator]);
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

/// A print of a Piggy is no Piggy. Whoever holds an NFT that can be printed
/// prints editions of it, alone. Token Metadata copies the NFT's creators
/// onto each, their verified flags included, and takes any address as the
/// print's update authority, without that address signing. So a print has
/// the creator verified, the rule's update authority and its symbol, and it
/// is a mint of its own: without this it would be one more Piggy for each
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

/// Spec §6: a wallet claims with the NFTs it holds, and with no other. A
/// token account of somebody else's is theirs to claim with, and an NFT that
/// was sold leaves its seller an empty account.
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

    // A delegate without an allowance moves nothing, and is no obstacle.
    // Token Metadata doesn't freeze the account for one either.
    let idle = claims.test.stranger();
    let approve_nothing = approve(token_account, wallet.pubkey(), idle.pubkey(), 0);
    claims.test.send(&[approve_nothing], &[&wallet]);
    let approved = claims.test.token_account(&token_account).unwrap();
    assert_eq!(
        (approved.delegate, approved.delegated_amount),
        (Some(idle.pubkey()).into(), 0)
    );
    let freeze = freeze_delegated(nft.mint, token_account, idle.pubkey());
    assert!(claims.test.try_send(&[freeze], &[&idle]).is_err());
    claims.claim(&[nft]);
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
/// asset and nothing else: no token account, and not the collection. Like
/// every claim yet, it enters nothing.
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
    let read = [claims.raffle, pig.mint, claims.collection];
    let before = read.map(|address| claims.test.svm.get_account(&address));

    let sent = claims.claim(std::slice::from_ref(&pig));

    assert_eq!(sent.events().len(), 1);
    assert_eq!(sent.event::<EntriesClaimed>(), claims.nothing_entered());
    // Nothing is written: the raffle, the asset and its collection are as
    // they were, and the asset has no receipt.
    assert_eq!(
        read.map(|address| claims.test.svm.get_account(&address)),
        before
    );
    assert_eq!(claims.test.entry_receipt(&claims.raffle, &pig.mint), None);
    let (receipt, _) = pda::entry_receipt(&claims.raffle, &pig.mint);
    assert_eq!(claims.test.svm.get_account(&receipt), None);

    // Next to Token Metadata NFTs, wherever it stands: a wallet with a pig
    // of each collection claims with all three at once.
    let (sol, girl) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));
    claims.claim(&[sol.clone(), pig.clone(), girl.clone()]);
    let sent = claims.claim(&[pig, girl, sol]);
    assert_eq!(sent.event::<EntriesClaimed>(), claims.nothing_entered());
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

/// Spec §6: a wallet claims with the assets it owns, and with no other.
/// mpl-core keeps an asset's owner in the asset's own account. A pig that was
/// sold names its buyer there, and one in a marketplace's escrow the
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

    // In nobody's hands it moves nothing at all, and is no obstacle either.
    let give_up = core_approve_plugin_authority(
        &claims.test,
        pig.mint,
        claims.collection,
        wallet.pubkey(),
        PluginType::TransferDelegate,
        PluginAuthority::None,
    );
    claims.test.send(&[give_up], &[&wallet]);
    assert_eq!(holder_of(&claims).authority_type, AuthorityType::None);
    claims.claim(std::slice::from_ref(&pig));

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
#[test]
fn a_pig_is_read_whatever_its_name_and_its_uri_come_to_be() {
    let mut claims = Claims::new();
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

    for (name, uri) in [
        ("P", "u"),
        (
            "A name that is much longer than the one the pig was made with",
            "https://example.com/a/much/longer/uri/than/the/one/before.json",
        ),
        ("", ""),
    ] {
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

        claims.claim(std::slice::from_ref(&plain));
        assert_eq!(
            claims.refused(std::slice::from_ref(&frozen)),
            u32::from(RaffleError::NftDelegatedOrFrozen),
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
/// brings: a token account and a metadata account under a Token Metadata
/// rule, an asset under a Core one. An NFT claimed under a rule of the other
/// kind is read as that kind's, and isn't one.
#[test]
fn an_nft_is_proved_as_the_kind_of_its_rule_says() {
    let mut claims = Claims::new();
    let (pig, sol) = (claims.pig(), claims.piggy(SOL_GANG));

    // The pig under SOL Gang's rule, which takes two accounts: an asset is
    // no token account. With the one account it has, the claim is short.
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
    // With both of its accounts the first is still no asset: an NFT is
    // checked before the claim's accounts are counted.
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

/// Each NFT brings its accounts, and a claim that runs out of them is short
/// of an account: Anchor's error for an instruction without one of its own.
#[test]
fn a_claim_brings_the_accounts_of_each_of_its_nfts() {
    let mut claims = Claims::new();
    let (first, second) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));
    let short = u32::from(ErrorCode::AccountNotEnoughKeys);
    let without_accounts = |nft: &Nft, kept: usize| Nft {
        accounts: nft.accounts[..kept].to_vec(),
        ..nft.clone()
    };

    // Two NFTs, and the accounts of one.
    assert_eq!(
        claims.refused(&[first.clone(), without_accounts(&second, 0)]),
        short
    );
    // The second NFT's token account, and no metadata.
    assert_eq!(
        claims.refused(&[first.clone(), without_accounts(&second, 1)]),
        short
    );
    // One NFT, and no account at all.
    assert_eq!(claims.refused(&[without_accounts(&first, 0)]), short);
    // A Core asset brings one account: without it, the claim is short too,
    // also when the NFT before it brought its own.
    let pig = claims.pig();
    assert_eq!(claims.refused(&[without_accounts(&pig, 0)]), short);
    assert_eq!(
        claims.refused(&[first.clone(), without_accounts(&pig, 0)]),
        short
    );

    claims.claim(&[first, pig, second]);
}

/// A claim's accounts come out even with its NFTs. One with accounts left
/// over is refused, and not cut short: an NFT that the claim brought and
/// didn't name would otherwise go unclaimed without a word.
#[test]
fn accounts_left_over_after_the_last_nft_are_refused() {
    let mut claims = Claims::new();
    let (first, second) = (claims.piggy(SOL_GANG), claims.piggy(GIRL_GANG));
    let left_over = u32::from(RaffleError::ClaimAccountsLeftOver);
    let with_more = |more: &[Pubkey]| Nft {
        accounts: [&first.accounts[..], more].concat(),
        ..first.clone()
    };

    // The accounts of two NFTs, and one rule index.
    assert_eq!(claims.refused(&[with_more(&second.accounts)]), left_over);
    // One account more: the NFT's mint, as the design once had it.
    assert_eq!(claims.refused(&[with_more(&[first.mint])]), left_over);
    // A Core asset with its collection after it: the claim takes the asset
    // alone.
    let pig = claims.pig();
    let with_its_collection = Nft {
        accounts: vec![pig.mint, claims.collection],
        ..pig.clone()
    };
    assert_eq!(claims.refused(&[with_its_collection]), left_over);

    claims.claim(&[first, second, pig]);
}

/// Spec §6: an NFT that fails fails the whole claim. Nothing of it stands,
/// not even for the NFTs before the one that failed, and the first failure
/// is the one the claim reports.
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
    // (docs/events.md, section 1), and this one has none.
    assert!(failed
        .meta
        .inner_instructions
        .iter()
        .flatten()
        .next()
        .is_none());

    assert_eq!(
        claims.refused(&[first.clone(), look_alike.clone(), not_held.clone()]),
        u32::from(RaffleError::MembershipRuleNotMet)
    );
    assert_eq!(
        claims.refused(&[first.clone(), not_held, look_alike]),
        u32::from(RaffleError::NftNotHeld)
    );

    claims.claim(&[first, last]);
}

// When a raffle takes a claim.

/// Spec E-E13: a pause blocks claiming, and lifting it opens it again. The
/// raffle's end doesn't move for it.
#[test]
fn claim_entries_is_blocked_while_the_program_is_paused() {
    let mut claims = Claims::new();
    let nft = claims.piggy(SOL_GANG);
    let end_ts = claims.test.raffle(&claims.raffle).unwrap().end_ts;

    claims.pause(true);

    assert_eq!(
        claims.refused(std::slice::from_ref(&nft)),
        u32::from(RaffleError::Paused)
    );

    claims.pause(false);

    claims.claim(&[nft]);
    assert_eq!(claims.test.raffle(&claims.raffle).unwrap().end_ts, end_ts);
}

/// Spec E-E6: a claim lands before the raffle's end. At `end_ts` the entries
/// are closed, and the draw is what comes next.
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
/// (docs/instructions.md, section 3): the pause, then the raffle, then the
/// claim's own NFTs.
#[test]
fn a_claim_fails_at_the_first_thing_that_is_checked() {
    let mut claims = Claims::new();
    let end_ts = claims.test.raffle(&claims.raffle).unwrap().end_ts;
    let nowhere = Nft {
        rule_index: 9,
        mint: Pubkey::default(),
        accounts: Vec::new(),
    };

    // Paused, ended, and with nothing to claim with.
    claims.pause(true);
    claims.test.set_time(end_ts);
    assert_eq!(claims.refused(&[]), u32::from(RaffleError::Paused));

    claims.pause(false);
    assert_eq!(claims.refused(&[]), u32::from(RaffleError::RaffleNotLive));

    claims.test.set_time(end_ts - 1);
    assert_eq!(claims.refused(&[]), u32::from(RaffleError::EmptyClaim));

    // An NFT's rule comes before its accounts.
    assert_eq!(
        claims.refused(&[nowhere]),
        u32::from(RaffleError::InvalidRuleIndex)
    );

    // Anchor comes before all of it. It reads the data, then each account,
    // and then checks each account's address: a claim whose data stops
    // short, that nobody signed, for nothing in the raffle's place and a
    // config at another address fails in that order.
    claims.pause(true);
    let wallet = claims.wallet.insecure_clone();
    let forged = claims.test.forged_config(wallet.pubkey());
    let mut claim = claims.instruction(&[]);
    claim.accounts[1].pubkey = forged;
    let nothing = Keypair::new().pubkey();

    let mut everything_wrong = claim.clone();
    everything_wrong.data.truncate(8);
    everything_wrong.accounts[0].is_signer = false;
    everything_wrong.accounts[2].pubkey = nothing;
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
        refused_at(&mut claims.test, everything_wrong, &wallet, "raffle"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
    assert_eq!(
        refused_at(&mut claims.test, claim, &wallet, "config"),
        u32::from(ErrorCode::ConstraintSeeds)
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

/// The event authority is the program's own, and the program is among the
/// accounts: the runtime needs it there for the event (docs/instructions.md,
/// section 1).
#[test]
fn a_claims_event_accounts_are_the_programs_own() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let nft = claims.piggy(SOL_GANG);
    let claim = claims.instruction(std::slice::from_ref(&nft));
    assert_eq!(claim.accounts[3].pubkey, pda::event_authority().0);
    assert_eq!(claim.accounts[4].pubkey, raffles::ID);

    let mut wrong = claim.clone();
    wrong.accounts[3].pubkey = wallet.pubkey();
    assert_eq!(
        refused_at(&mut claims.test, wrong, &wallet, "event_authority"),
        u32::from(ErrorCode::ConstraintAddress)
    );

    let mut wrong = claim;
    wrong.accounts[4].pubkey = mpl_token_metadata::ID;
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
        claims
            .test
            .try_send(
                &[claim_entries(
                    wallet.pubkey(),
                    raffle,
                    std::slice::from_ref(nft),
                )],
                &[&wallet],
            )
            .map(|_| ())
            .map_err(|failed| custom_error(&failed))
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
    let raffle = raffle(&mut test, &deployer, NONCE);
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
    let claim = |test: &mut Test, nfts: &[Nft]| {
        test.try_send(&[claim_entries(wallet.pubkey(), raffle, nfts)], &[&wallet])
            .map(|_| ())
            .map_err(|failed| custom_error(&failed))
    };
    let not_met = Err(u32::from(RaffleError::MembershipRuleNotMet));

    assert_eq!(claim(&mut test, &nfts), Ok(()));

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
    let raffle = raffle(&mut test, &deployer, NONCE);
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
    let claim = |test: &mut Test, nfts: &[Nft]| {
        test.try_send(&[claim_entries(wallet.pubkey(), raffle, nfts)], &[&wallet])
            .map(|_| ())
            .map_err(|failed| custom_error(&failed))
    };
    let core = Nft::asset(PIGGY_GANG, &pig);

    assert_eq!(claim(&mut test, std::slice::from_ref(&core)), Ok(()));

    // With SOL Gang #6545 and Girl Gang #1310: the three collections in one
    // claim.
    let sol = mainnet_piggy(&mut test, "sol_gang_metadata", wallet.pubkey());
    let girl = mainnet_piggy(&mut test, "girl_gang_metadata", wallet.pubkey());
    let full_gang = [
        Nft::token(SOL_GANG, &wallet.pubkey(), &sol),
        Nft::token(GIRL_GANG, &wallet.pubkey(), &girl),
        core.clone(),
    ];
    assert_eq!(claim(&mut test, &full_gang), Ok(()));

    // As the dump has it, the pig is in the wallet that holds it on mainnet,
    // and that wallet's to claim with.
    let (_, as_dumped) = fixture_account("piggy_gang_asset");
    test.svm.set_account(pig, as_dumped).unwrap();
    assert_ne!(core_owner(&test, &pig), wallet.pubkey());
    assert_eq!(
        claim(&mut test, &[core]),
        Err(u32::from(RaffleError::NftNotHeld))
    );
}

// The fixture set's stand-ins.

/// Where `scripts/fixtures/localnet.sh` writes the stand-ins' dumps: among
/// the claim spike's fixtures, until the spike goes (docs/instructions.md,
/// section 9).
const STAND_INS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../claim-spike/tests/fixtures/stand-ins"
);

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
/// look-alike fails the rule it imitates (spec E-E5). Devnet's set has the
/// same structure, from another seed.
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
    let claim = |test: &mut Test, nft: Nft| {
        test.try_send(
            &[claim_entries(wallet.pubkey(), raffle, &[nft])],
            &[&wallet],
        )
        .map(|_| ())
        .map_err(|failed| custom_error(&failed))
    };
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

/// What PIG-144 adds to a claim's transaction. An address is 32 bytes among
/// the transaction's accounts, and its place in the instruction is one more:
/// the wallet's position and the system program for every claim, and a
/// receipt for each NFT.
const POSITION_AND_SYSTEM_PROGRAM_BYTES: usize = 2 * 33;
const RECEIPT_BYTES: usize = 33;
/// The Token Metadata NFTs that PIG-133 sized a claim's transaction for.
const BATCH: usize = 8;

/// PIG-133 sized a claim by its transaction: 8 Token Metadata NFTs. The
/// instruction is the real one now, with the event's two accounts, and
/// measured again as a wallet sends it: the wallet pays its own fee, behind
/// the two instructions that set a compute-unit limit and a price. The batch
/// fits, and it still fits with what PIG-144 adds. Compute is no limit
/// either.
#[test]
fn a_claim_of_the_batch_pig_133_sized_fits_a_transaction() {
    let mut claims = Claims::new();
    // The payer holds the Piggies here, and claims with them: a wallet that
    // pays its own fee signs once.
    let wallet = claims.test.payer.pubkey();
    let nfts: Vec<Nft> = (0..14)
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
    let [limit, price] = priority_fee(200_000, 10_000);
    let transaction = |claims: &Claims, count: usize| {
        [
            limit.clone(),
            price.clone(),
            claim_entries(wallet, claims.raffle, &nfts[..count]),
        ]
    };
    let bytes = |claims: &Claims, count: usize| {
        let message = Message::new_with_blockhash(
            &transaction(claims, count),
            Some(&wallet),
            &claims.test.svm.latest_blockhash(),
        );
        assert_eq!(message.header.num_required_signatures, 1);
        wire_size(&message)
    };

    // Each NFT costs the same, on top of what every claim costs.
    let per_nft = bytes(&claims, 2) - bytes(&claims, 1);
    let fixed = bytes(&claims, 1) - per_nft;
    for count in 1..=nfts.len() {
        assert_eq!(bytes(&claims, count), fixed + count * per_nft, "{count}");
    }
    let batch = bytes(&claims, BATCH);
    let most = (1..=nfts.len())
        .take_while(|&count| bytes(&claims, count) <= MAX_TRANSACTION_BYTES)
        .last()
        .unwrap();
    // With PIG-144's accounts: PIG-133's rule, and the 34 bytes of the event
    // (docs/events.md, section 7).
    let (fixed_then, per_nft_then) = (
        fixed + POSITION_AND_SYSTEM_PROGRAM_BYTES,
        per_nft + RECEIPT_BYTES,
    );
    let batch_then = fixed_then + BATCH * per_nft_then;

    // The figures docs/instructions.md gives.
    assert_eq!((fixed, per_nft, batch, most), (334, 67, 870, 13));
    assert_eq!((fixed_then, per_nft_then, batch_then), (400, 100, 1_200));
    assert!(batch_then <= MAX_TRANSACTION_BYTES);
    assert!(fixed_then + (BATCH + 1) * per_nft_then > MAX_TRANSACTION_BYTES);
    for figure in [
        format!("{fixed} bytes before its first NFT"),
        format!("{per_nft} for each Token Metadata NFT"),
        format!("{batch} bytes of the {}", grouped(MAX_TRANSACTION_BYTES)),
        format!("{most} fit"),
        format!("`{fixed_then} + {per_nft_then} × Token Metadata"),
        format!("{} bytes with what PIG-144 adds", grouped(batch_then)),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }

    // The batch runs, and so does the most that fits.
    let emitted = EntriesClaimed {
        wallet,
        ..claims.nothing_entered()
    };
    let sent = claims.test.send(&transaction(&claims, BATCH), &[]);
    assert_eq!(sent.event::<EntriesClaimed>(), emitted);
    let units = sent.meta.compute_units_consumed;
    let sent = claims.test.send(&transaction(&claims, most), &[]);
    assert_eq!(sent.event::<EntriesClaimed>(), emitted);
    let most_units = sent.meta.compute_units_consumed;
    println!(
        "claim_entries: {BATCH} Token Metadata NFTs took {units} compute units, and {most} took \
         {most_units}"
    );
    // A cluster's programs may cost more than the ones LiteSVM runs, so the
    // bar is well above what the tests see. It is far below the 200,000
    // units an instruction has by default.
    assert!(units < 40_000, "{units}");
    assert!(most_units < 50_000, "{most_units}");
}

/// The Core assets that PIG-133 sized a claim's transaction for, and its
/// mix: SOL Gang, Girl Gang and Piggy Gang in turn, which is this many
/// Token Metadata NFTs and Core assets.
const CORE_BATCH: usize = 12;
const MIXED_BATCH: (usize, usize) = (6, 3);

/// A Core asset brings one account where a Token Metadata NFT brings two, so
/// it costs a claim's transaction about half the bytes. PIG-133 sized a claim
/// for 12 Core pigs, and a mix of the two kinds by one rule of bytes. An NFT
/// costs its kind's bytes wherever it stands in a claim, so the rule holds
/// for every mix. What PIG-133 sized fits, today and with what PIG-144 adds,
/// and compute is no limit.
#[test]
fn core_and_mixed_claims_stay_within_pig_133s_limits() {
    let mut claims = Claims::new();
    // The payer holds the pigs here, and claims with them: a wallet that
    // pays its own fee signs once.
    let wallet = claims.test.payer.pubkey();
    let pigs: Vec<Nft> = (0..27)
        .map(|_| {
            let asset = core_collection_asset(&mut claims.test, claims.collection, wallet);
            Nft::asset(PIGGY_GANG, &asset)
        })
        .collect();
    let piggies: Vec<Nft> = (0..9)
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
    let in_turn = mix(MIXED_BATCH);
    assert_eq!(
        in_turn
            .iter()
            .map(|nft| nft.rule_index)
            .collect::<Vec<u8>>(),
        [SOL_GANG, GIRL_GANG, PIGGY_GANG].repeat(3)
    );
    let [limit, price] = priority_fee(200_000, 10_000);
    let transaction = |claims: &Claims, of: (usize, usize)| {
        [
            limit.clone(),
            price.clone(),
            claim_entries(wallet, claims.raffle, &mix(of)),
        ]
    };
    let bytes = |claims: &Claims, of: (usize, usize)| {
        let message = Message::new_with_blockhash(
            &transaction(claims, of),
            Some(&wallet),
            &claims.test.svm.latest_blockhash(),
        );
        assert_eq!(message.header.num_required_signatures, 1);
        wire_size(&message)
    };

    // Each NFT costs its kind's bytes, on top of what every claim costs,
    // whatever the claim's other NFTs are.
    let per_tm = bytes(&claims, (2, 0)) - bytes(&claims, (1, 0));
    let per_core = bytes(&claims, (0, 2)) - bytes(&claims, (0, 1));
    let fixed = bytes(&claims, (0, 1)) - per_core;
    for tm in 0..=piggies.len() {
        for core in 0..=pigs.len() {
            if tm + core > 0 {
                assert_eq!(
                    bytes(&claims, (tm, core)),
                    fixed + tm * per_tm + core * per_core,
                    "{tm} and {core}"
                );
            }
        }
    }
    let most_core = (1..=pigs.len())
        .take_while(|&core| bytes(&claims, (0, core)) <= MAX_TRANSACTION_BYTES)
        .last()
        .unwrap();
    // With PIG-144's accounts: PIG-133's rule, and the 34 bytes of the event
    // (docs/events.md, section 7).
    let then = |(tm, core): (usize, usize)| {
        fixed
            + POSITION_AND_SYSTEM_PROGRAM_BYTES
            + tm * (per_tm + RECEIPT_BYTES)
            + core * (per_core + RECEIPT_BYTES)
    };
    let (core_batch, mixed_batch) = (bytes(&claims, (0, CORE_BATCH)), bytes(&claims, MIXED_BATCH));

    // The figures docs/instructions.md gives.
    assert_eq!((fixed, per_tm, per_core, most_core), (334, 67, 34, 26));
    assert_eq!((then((0, 0)), then((1, 0)), then((0, 1))), (400, 500, 467));
    assert_eq!((core_batch, then((0, CORE_BATCH))), (742, 1_204));
    assert_eq!((mixed_batch, then(MIXED_BATCH)), (838, 1_201));
    for figure in [
        format!("A Core asset is {per_core}"),
        format!("{most_core} of them fit"),
        format!("`{} + 100 × Token Metadata + 67 × Core", then((0, 0))),
        format!(
            "{CORE_BATCH} Core assets: {core_batch} bytes today, and {} then",
            grouped(then((0, CORE_BATCH)))
        ),
        format!(
            "{} Token Metadata NFTs and {} Core assets: {mixed_batch} bytes today, and {} then",
            MIXED_BATCH.0,
            MIXED_BATCH.1,
            grouped(then(MIXED_BATCH))
        ),
    ] {
        assert!(INSTRUCTIONS.contains(&figure), "{figure}");
    }
    // None of PIG-133's batches takes one more of its NFTs then: not a ninth
    // Token Metadata NFT, not a thirteenth Core asset, and not the mix's
    // tenth, which is SOL Gang's. Five of each kind fit today, and no longer
    // then.
    for fits in [(BATCH, 0), (0, CORE_BATCH), MIXED_BATCH] {
        assert!(then(fits) <= MAX_TRANSACTION_BYTES, "{fits:?}");
    }
    for too_large in [
        (BATCH + 1, 0),
        (0, CORE_BATCH + 1),
        (MIXED_BATCH.0 + 1, MIXED_BATCH.1),
        (5, 5),
    ] {
        assert!(bytes(&claims, too_large) <= MAX_TRANSACTION_BYTES);
        assert!(then(too_large) > MAX_TRANSACTION_BYTES, "{too_large:?}");
    }

    // The batches run, and so does the most Core assets that fit today.
    let emitted = EntriesClaimed {
        wallet,
        ..claims.nothing_entered()
    };
    let mut units = |of: (usize, usize)| {
        let sent = claims.test.send(&transaction(&claims, of), &[]);
        assert_eq!(sent.event::<EntriesClaimed>(), emitted);
        sent.meta.compute_units_consumed
    };
    let (core_units, most_units, mixed_units) = (
        units((0, CORE_BATCH)),
        units((0, most_core)),
        units(MIXED_BATCH),
    );
    println!(
        "claim_entries: {CORE_BATCH} Core assets took {core_units} compute units, {most_core} \
         took {most_units}, and {} Token Metadata NFTs with {} Core assets took {mixed_units}",
        MIXED_BATCH.0, MIXED_BATCH.1
    );
    // A cluster's programs may cost more than the ones LiteSVM runs, so the
    // bars are well above what the tests see, and far below the 200,000
    // units an instruction has by default.
    assert!(core_units < 35_000, "{core_units}");
    assert!(most_units < 50_000, "{most_units}");
    assert!(mixed_units < 40_000, "{mixed_units}");
}
