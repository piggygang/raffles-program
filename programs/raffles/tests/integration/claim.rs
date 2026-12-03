//! `claim_entries` (docs/instructions.md), as far as PIG-84 takes it: when a
//! raffle takes a claim, how a claim's batch of NFTs is read, what makes a
//! Token Metadata NFT a Piggy that its wallet holds, each way a claim fails,
//! and the event it emits.
//!
//! A claim proves its NFTs and enters none yet. The receipts, the positions,
//! the cap and the creator's exclusion are PIG-144, the proof of a Core asset
//! PIG-143, and the Full Gang bonus PIG-145.

use {
    crate::{
        create::{allowlist, priority_fee, stored, DAY, NONCE, NOW},
        harness::{
            claim_entries, create_raffle, create_raffle_accounts, custom_error, failed_account,
            failed_program, fixture_account, grouped, mainnet_rules, piggy_rules, settings, terms,
            update_config, wire_size, Nft, Sent, Test, GIRL_GANG, MAX_TRANSACTION_BYTES,
            PIGGY_GANG, SOL_GANG,
        },
        metaplex::{
            approve, core_collection, core_collection_asset, create_associated_token_account,
            freeze_delegated, give, hand_update_authority, mainnet_piggy, metadata,
            other_token_account, piggy, piggy_with, print_edition_under, programmable_nft, revoke,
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
    raffles::{
        error::RaffleError,
        events::EntriesClaimed,
        state::{ConfigSettings, ConfigUpdate, EntryRange, PrizeKind, RaffleState},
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
        let mut test = Test::new();
        let creator = Keypair::new();
        let collection = core_collection(&mut test);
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

    /// The event of the wallet's claim with `nfts`, as far as PIG-84 takes
    /// it: the NFTs it proved, in their order, and no entry. The range is
    /// empty, where the raffle's next entry would start, and the position's
    /// fields are zero: there is no position.
    fn proved(&self, nfts: &[Nft]) -> EntriesClaimed {
        EntriesClaimed {
            raffle: self.raffle,
            wallet: self.wallet.pubkey(),
            range: EntryRange { start: 0, count: 0 },
            bonus_entries: 0,
            entries_claimed: 0,
            collections_seen: 0,
            bonus_awarded: false,
            total_entries: 0,
            nfts: nfts.iter().map(|nft| nft.mint).collect(),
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

/// A claim proves each of its NFTs, and says so in its event. It enters none
/// yet: it creates no receipt and no position, and the raffle counts no
/// entry. Those are PIG-144's, and this test changes with them.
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
    assert_eq!(sent.event::<EntriesClaimed>(), claims.proved(&nfts));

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

/// The event names the NFTs in the order the claim gave them, each by its
/// mint. The claim isn't passed a mint: an NFT's token account names it
/// (PIG-133 §6).
#[test]
fn a_claim_names_its_nfts_in_the_order_it_was_given_them() {
    let mut claims = Claims::new();
    let nfts = [
        claims.piggy(GIRL_GANG),
        claims.piggy(SOL_GANG),
        claims.piggy(GIRL_GANG),
        claims.piggy(SOL_GANG),
    ];
    // Four NFTs of four mints.
    for (place, nft) in nfts.iter().enumerate() {
        assert!(nfts[..place].iter().all(|other| other.mint != nft.mint));
    }

    let event: EntriesClaimed = claims.claim(&nfts).event();

    assert_eq!(event, claims.proved(&nfts));
    let reversed: Vec<Nft> = nfts.iter().rev().cloned().collect();
    assert_eq!(
        claims.claim(&reversed).event::<EntriesClaimed>(),
        claims.proved(&reversed)
    );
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

    assert_eq!(
        claims
            .claim(std::slice::from_ref(&moved))
            .event::<EntriesClaimed>(),
        claims.proved(std::slice::from_ref(&moved))
    );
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
    let twice = [nft.clone(), nft.clone()];
    assert_eq!(
        claims.claim(&twice).event::<EntriesClaimed>(),
        claims.proved(&twice)
    );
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
    let sent = claims.test.send(&[delist, claim], &[&wallet]);
    assert_eq!(
        sent.event::<EntriesClaimed>(),
        claims.proved(std::slice::from_ref(&nft))
    );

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

/// The proof of a Core asset is PIG-143's. Until it lands, a claim under a
/// `CoreCollection` rule fails, whatever it brings: here a Core asset of the
/// rule's own collection, which the wallet owns. This test turns around with
/// PIG-143.
#[test]
fn a_claim_under_a_core_rule_fails_until_its_proof_lands() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.pubkey();
    let asset = core_collection_asset(&mut claims.test, claims.collection, wallet);
    let core = Nft {
        rule_index: PIGGY_GANG,
        mint: asset,
        accounts: vec![asset],
    };

    assert_eq!(
        claims.refused(std::slice::from_ref(&core)),
        u32::from(RaffleError::InvalidRuleKind)
    );
    // Next to NFTs that pass, too: the claim fails whole.
    let sol = claims.piggy(SOL_GANG);
    assert_eq!(
        claims.refused(&[sol, core]),
        u32::from(RaffleError::InvalidRuleKind)
    );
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

    claims.claim(&[first, second]);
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

    claims.claim(&[first, second]);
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
/// isn't one there.
#[test]
fn a_claim_is_checked_against_the_raffles_own_rules() {
    let mut claims = Claims::new();
    let wallet = claims.wallet.insecure_clone();
    let old = claims.piggy(SOL_GANG);
    let earlier = claims.raffle;

    // The creator's key is replaced: the config's rules name another.
    let successor = Keypair::new();
    let deployer = claims.deployer.insecure_clone();
    let update = ConfigUpdate {
        membership_rules: Some(piggy_rules(
            successor.pubkey(),
            claims.test.payer.pubkey(),
            claims.collection,
        )),
        ..ConfigUpdate::default()
    };
    claims
        .test
        .send(&[update_config(deployer.pubkey(), update)], &[&deployer]);
    let later = raffle(&mut claims.test, &deployer, NONCE + 1);
    let mint = piggy(&mut claims.test, &successor, "PSG", wallet.pubkey());
    let new = Nft::token(SOL_GANG, &wallet.pubkey(), &mint);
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

    assert_eq!(claim_in(&mut claims, earlier, &old), Ok(()));
    assert_eq!(claim_in(&mut claims, earlier, &new), Err(not_met));
    assert_eq!(claim_in(&mut claims, later, &new), Ok(()));
    assert_eq!(claim_in(&mut claims, later, &old), Err(not_met));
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
            .map(|sent| sent.event::<EntriesClaimed>().nfts)
            .map_err(|failed| custom_error(&failed))
    };
    let not_met = Err(u32::from(RaffleError::MembershipRuleNotMet));

    assert_eq!(claim(&mut test, &nfts), Ok(vec![sol, girl]));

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
    assert_eq!(claim(&mut test, &nfts), Ok(vec![sol, girl]));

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
    assert_eq!(claim(&mut test, &nfts), Ok(vec![sol, girl]));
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
    let proved = |claims: &Claims, count: usize| EntriesClaimed {
        wallet,
        ..claims.proved(&nfts[..count])
    };
    let sent = claims.test.send(&transaction(&claims, BATCH), &[]);
    assert_eq!(sent.event::<EntriesClaimed>(), proved(&claims, BATCH));
    let units = sent.meta.compute_units_consumed;
    let sent = claims.test.send(&transaction(&claims, most), &[]);
    assert_eq!(sent.event::<EntriesClaimed>(), proved(&claims, most));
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
