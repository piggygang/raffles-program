//! `create_raffle` (docs/instructions.md): who may create a raffle, what
//! admits its prize, what the Raffle and its escrow hold afterwards, each way
//! the create fails, and the event it emits.
//!
//! The end time, the draw fee, the rules and the copy of `Config` land with
//! PIG-141, and Core prizes with PIG-142. Until then a raffle holds zero for
//! each of the first, which the tests here pin, and no Core asset is a prize.

use {
    crate::{
        harness::{
            accept_authority, allowlist_add, allowlist_remove, create_raffle,
            create_raffle_accounts, creator_add, creator_remove, custom_error, decode_event,
            failed_account, failed_program, label, set_authority, settings, update_config,
            wire_size, Sent, Test, LAMPORTS_PER_SOL, MAX_TRANSACTION_BYTES,
        },
        metaplex::{
            burn_nft, collection_asset, collection_item, collection_nft, core_collection,
            create_associated_token_account, freeze, give, metadata, mint, nft,
            other_token_account, plain_token, print_edition, printable_collection_item,
            programmable_nft, send_tokens, token, wrapped_sol, ASSET_SUPPLY,
        },
    },
    anchor_lang::{
        error::ErrorCode,
        prelude::Pubkey,
        solana_program::{
            instruction::{error::InstructionError, Instruction},
            program_option::COption,
            program_pack::Pack,
            system_program,
        },
        AccountSerialize,
    },
    anchor_spl::{
        associated_token::get_associated_token_address, metadata::mpl_token_metadata,
        token::spl_token,
    },
    litesvm::types::FailedTransactionMetadata,
    raffles::{
        error::RaffleError,
        events::RaffleCreated,
        state::{
            CancelReason, ConfigUpdate, EscrowKind, MembershipRule, PrizeEntry, PrizeKind, Raffle,
            RaffleState,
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

/// Cluster time in these tests: what a raffle's `start_ts` has to be.
const NOW: i64 = 1_794_000_000;
/// The nonce of a test's raffle, unless the test is about nonces.
const NONCE: u64 = 0x0807_0605_0403_0201;

/// A config under the deployer, at a known time.
fn initialized() -> (Test, Keypair) {
    let mut test = Test::new();
    test.init_config(settings(0));
    test.set_time(NOW);
    let deployer = test.deployer.insecure_clone();
    (test, deployer)
}

/// A wallet that the authority has added to the Creator Registry.
fn partner(test: &mut Test, authority: &Keypair) -> Keypair {
    let partner = test.stranger();
    test.send(
        &[creator_add(
            authority.pubkey(),
            partner.pubkey(),
            label("Partner X"),
        )],
        &[authority],
    );
    partner
}

fn allowlist(test: &mut Test, authority: &Keypair, kind: PrizeKind, address: Pubkey) {
    test.send(
        &[allowlist_add(authority.pubkey(), kind, address)],
        &[authority],
    );
}

/// A 1/1 that `owner` holds, and that the allowlist lists by its mint.
fn listed_nft(test: &mut Test, authority: &Keypair, owner: Pubkey) -> Pubkey {
    let mint = nft(test);
    give(test, mint, owner, 1);
    allowlist(test, authority, PrizeKind::Mint, mint);
    mint
}

/// A certified collection that the allowlist lists, and one NFT of it that
/// `owner` holds.
fn listed_collection(test: &mut Test, authority: &Keypair, owner: Pubkey) -> (Pubkey, Pubkey) {
    let collection = collection_nft(test);
    allowlist(test, authority, PrizeKind::Collection, collection);
    let item = collection_item(test, collection, true);
    give(test, item, owner, 1);
    (collection, item)
}

fn rent(test: &Test, space: usize) -> u64 {
    test.svm.minimum_balance_for_rent_exemption(space)
}

/// The bytes of a Raffle's account: the raffle, then zero bytes up to the
/// size every Raffle is allocated at.
fn stored(raffle: &Raffle) -> Vec<u8> {
    let mut data = Vec::new();
    raffle.try_serialize(&mut data).unwrap();
    assert!(data.len() <= Raffle::SPACE);
    data.resize(Raffle::SPACE, 0);
    data
}

/// The event of the create that left `raffle` at `address`. A field named
/// like one of the Raffle's holds what the account holds, and the other three
/// say why the create was let through.
fn created_event(
    address: Pubkey,
    raffle: &Raffle,
    created_by_authority: bool,
    allowlist_kind: PrizeKind,
    allowlist_address: Pubkey,
) -> RaffleCreated {
    RaffleCreated {
        raffle: address,
        creator: raffle.creator,
        nonce: raffle.nonce,
        created_by_authority,
        escrow_kind: raffle.escrow_kind,
        prize_mint: raffle.prize_mint,
        prize_amount: raffle.prize_amount,
        allowlist_kind: allowlist_kind.into(),
        allowlist_address,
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
        // PIG-141 takes it as an argument. Until then there is none.
        description: String::new(),
    }
}

/// One `create_raffle`: its accounts and its arguments. A test changes what
/// it is about.
struct Create {
    accounts: raffles::accounts::CreateRaffle,
    nonce: u64,
    prize_amount: u64,
}

impl Create {
    /// By `creator`, with `NONCE`: `prize_amount` of `prize_mint` out of the
    /// creator's associated token account, admitted by the entry for `kind`
    /// and `address`. Both optional accounts are passed.
    fn new(
        creator: Pubkey,
        prize_mint: Pubkey,
        kind: PrizeKind,
        address: Pubkey,
        prize_amount: u64,
    ) -> Self {
        Self::with_nonce(creator, NONCE, prize_mint, kind, address, prize_amount)
    }

    fn with_nonce(
        creator: Pubkey,
        nonce: u64,
        prize_mint: Pubkey,
        kind: PrizeKind,
        address: Pubkey,
        prize_amount: u64,
    ) -> Self {
        Self {
            accounts: create_raffle_accounts(creator, nonce, prize_mint, kind, address),
            nonce,
            prize_amount,
        }
    }

    /// Without the creator's entry: what the authority passes.
    fn without_entry(mut self) -> Self {
        self.accounts.creator_entry = None;
        self
    }

    fn instruction(&self) -> Instruction {
        create_raffle(&self.accounts, self.nonce, self.prize_amount)
    }

    fn send(&self, test: &mut Test, creator: &Keypair) -> Sent {
        test.send(&[self.instruction()], &[creator])
    }

    /// The failure of a create that mustn't go through. The create is one
    /// instruction, so the runtime leaves nothing of one that fails: no
    /// raffle, no escrow, and the prize where it was (spec E-C4).
    fn fail(&self, test: &mut Test, creator: &Keypair) -> Box<FailedTransactionMetadata> {
        match test.try_send(&[self.instruction()], &[creator]) {
            Ok(sent) => panic!("the create went through:\n{}", sent.meta.pretty_logs()),
            Err(failed) => failed,
        }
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

    /// `fail` for a create whose error names one of its accounts, which has
    /// to be `account`: Anchor's, for an account that isn't what its place
    /// asks for, and the program's for the metadata it needed and wasn't
    /// given. The number alone could be about another account.
    fn refused_at(&self, test: &mut Test, creator: &Keypair, account: &str) -> u32 {
        let failed = self.fail(test, creator);
        let logs = failed.meta.pretty_logs();
        assert_eq!(failed_program(&failed), raffles::ID, "{logs}");
        assert_eq!(failed_account(&failed).as_deref(), Some(account), "{logs}");
        custom_error(&failed)
    }

    /// The raffle this create makes, as the chain has it.
    fn raffle(&self, test: &Test) -> Option<Raffle> {
        test.raffle(&self.accounts.raffle)
    }

    /// What the create has to leave at the raffle's address.
    fn expected(&self) -> Raffle {
        let (address, bump) = pda::raffle(&self.accounts.creator, self.nonce);
        assert_eq!(address, self.accounts.raffle);
        Raffle::new(
            bump,
            self.accounts.creator,
            self.nonce,
            EscrowKind::Token,
            self.accounts.prize_mint,
            self.prize_amount,
            NOW,
        )
    }
}

// A raffle and its escrow.

#[test]
fn create_raffle_creates_the_raffle_and_escrows_its_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = listed_nft(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
    let (address, bump) = pda::raffle(&creator.pubkey(), NONCE);
    let escrow = pda::token_escrow(&address, &prize).0;
    let before = test.lamports(&creator.pubkey());
    assert!(test.raffle(&address).is_none());
    assert!(test.token_account(&escrow).is_none());

    let sent = create.send(&mut test, &creator);

    // Every field: what the create gives the raffle, and zero for what
    // nothing has happened to yet, or what PIG-141 will fill.
    let raffle = Raffle {
        bump,
        vault_bump: 0,
        creator: creator.pubkey(),
        nonce: NONCE,
        state: RaffleState::Active.into(),
        cancel_reason: CancelReason::NotCancelled.into(),
        escrow_kind: EscrowKind::Token.into(),
        prize_out: false,
        prize_mint: prize,
        prize_amount: 1,
        start_ts: NOW,
        end_ts: 0,
        total_entries: 0,
        open_entry_accounts: 0,
        draw_fee_lamports: 0,
        draw_requested_at: 0,
        vrf_requests: 0,
        vrf_requested_slot: 0,
        vrf_seed: [0; 32],
        vrf_randomness: [0; 64],
        winner_index: 0,
        winner: Pubkey::default(),
        drawn_at: 0,
        membership_rules: [MembershipRule::default(); 3],
        entry_cap: 0,
        full_gang_bonus: 0,
        min_duration: 0,
        max_duration: 0,
        _reserved: [0; 32],
        rules_hash: [0; 32],
        rules_uri: String::new(),
        title: String::new(),
    };
    assert_eq!(test.raffle(&address), Some(raffle.clone()));
    assert_eq!(raffle, create.expected());
    // The account is exactly the raffle, at the size every Raffle has, and
    // holds its rent.
    let account = test.svm.get_account(&address).unwrap();
    assert_eq!(account.owner, raffles::ID);
    assert_eq!(account.data, stored(&raffle));
    assert_eq!(account.data.len(), Raffle::SPACE);
    assert_eq!(account.lamports, rent(&test, Raffle::SPACE));

    // The prize is in the Raffle's associated token account: the Token
    // program's, for this mint, with the Raffle as its owner. Nobody else can
    // move what it holds: it has no delegate and no close authority, and
    // only the program signs for a Raffle.
    assert_eq!(escrow, Raffle::escrow_address(&address, &prize));
    assert_eq!(escrow, get_associated_token_address(&address, &prize));
    assert_eq!(
        test.token_account(&escrow),
        Some(spl_token::state::Account {
            mint: prize,
            owner: address,
            amount: 1,
            delegate: COption::None,
            state: spl_token::state::AccountState::Initialized,
            is_native: COption::None,
            delegated_amount: 0,
            close_authority: COption::None,
        })
    );
    // That one token is all there is of the NFT, and the creator's own token
    // account is empty.
    assert_eq!(mint(&test, &prize).supply, 1);
    assert_eq!(test.tokens(&create.accounts.creator_token), 0);
    // The creator paid both rents, and nothing else: the payer covered the
    // fee.
    let escrow_account = test.svm.get_account(&escrow).unwrap();
    assert_eq!(
        escrow_account.lamports,
        rent(&test, spl_token::state::Account::LEN)
    );
    assert_eq!(
        test.lamports(&creator.pubkey()),
        before - account.lamports - escrow_account.lamports
    );

    assert_eq!(
        sent.event::<RaffleCreated>(),
        created_event(address, &raffle, false, PrizeKind::Mint, prize)
    );
    // Right under the instruction a wallet sent.
    assert_eq!(sent.events()[0].stack_height, 2);
}

/// A fungible prize is an amount of its token (spec D11). The creator keeps
/// what it didn't put up.
#[test]
fn a_token_prize_is_escrowed_by_its_amount() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    give(&mut test, prize, creator.pubkey(), 800_000_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 250_000_000);

    let sent = create.send(&mut test, &creator);

    let raffle = create.raffle(&test).unwrap();
    assert_eq!(raffle, create.expected());
    assert_eq!(raffle.prize_amount, 250_000_000);
    assert_eq!(test.tokens(&create.accounts.escrow), 250_000_000);
    assert_eq!(test.tokens(&create.accounts.creator_token), 550_000_000);
    assert_eq!(
        sent.event::<RaffleCreated>(),
        created_event(
            create.accounts.raffle,
            &raffle,
            false,
            PrizeKind::Mint,
            prize
        )
    );
}

/// A SOL prize is wrapped SOL (spec D11): a `Mint` entry for the native
/// mint, and an escrow whose tokens are the lamports it holds on top of its
/// rent.
#[test]
fn a_sol_prize_is_wrapped_sol() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = wrapped_sol(&mut test, creator.pubkey(), 3 * LAMPORTS_PER_SOL);
    assert_eq!(prize, spl_token::native_mint::ID);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let create = Create::new(
        creator.pubkey(),
        prize,
        PrizeKind::Mint,
        prize,
        2 * LAMPORTS_PER_SOL,
    );

    create.send(&mut test, &creator);

    assert_eq!(create.raffle(&test), Some(create.expected()));
    let escrow = test.token_account(&create.accounts.escrow).unwrap();
    assert!(escrow.is_native());
    assert_eq!(escrow.amount, 2 * LAMPORTS_PER_SOL);
    assert_eq!(
        test.lamports(&create.accounts.escrow),
        rent(&test, spl_token::state::Account::LEN) + 2 * LAMPORTS_PER_SOL
    );
    assert_eq!(
        test.tokens(&create.accounts.creator_token),
        LAMPORTS_PER_SOL
    );
}

/// A token needs no Token Metadata to be a prize: a `Mint` entry lists the
/// mint, and asks nothing of what Metaplex knows about it.
#[test]
fn a_mint_entry_admits_a_token_without_metadata() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = plain_token(&mut test, 9, 5_000_000_000);
    give(&mut test, prize, creator.pubkey(), 5_000_000_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    assert!(test
        .svm
        .get_account(&pda::token_metadata(&prize).0)
        .is_none());

    // With the address where its metadata would be, and without.
    for (nonce, with_metadata) in [(1, true), (2, false)] {
        let mut create = Create::with_nonce(
            creator.pubkey(),
            nonce,
            prize,
            PrizeKind::Mint,
            prize,
            1_000_000_000,
        );
        if !with_metadata {
            create.accounts.prize_metadata = None;
        }

        create.send(&mut test, &creator);

        assert_eq!(create.raffle(&test), Some(create.expected()));
        assert_eq!(test.tokens(&create.accounts.escrow), 1_000_000_000);
    }
}

/// The prize comes out of any token account of the creator's for the mint,
/// not only the associated one.
#[test]
fn the_prize_comes_from_any_token_account_of_the_creators() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let source = other_token_account(&mut test, prize, creator.pubkey());
    send_tokens(&mut test, prize, source, 1_000);
    let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    assert_ne!(create.accounts.creator_token, source);
    create.accounts.creator_token = source;

    create.send(&mut test, &creator);

    assert_eq!(test.tokens(&create.accounts.escrow), 400);
    assert_eq!(test.tokens(&source), 600);
}

/// A token account of somebody else's isn't the creator's to give from, and
/// one of another mint doesn't hold the prize.
#[test]
fn the_prize_comes_from_the_creators_own_account_for_the_mint() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    give(&mut test, prize, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let other = token(&mut test, 6);
    give(&mut test, other, creator.pubkey(), 1_000);
    let payer = test.payer.pubkey();

    // The payer's account for the prize, which holds plenty of it.
    let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    create.accounts.creator_token = get_associated_token_address(&payer, &prize);
    assert_eq!(
        create.refused_at(&mut test, &creator, "creator_token"),
        u32::from(ErrorCode::ConstraintTokenOwner)
    );

    // The creator's account for another token.
    let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    create.accounts.creator_token = get_associated_token_address(&creator.pubkey(), &other);
    assert_eq!(
        create.refused_at(&mut test, &creator, "creator_token"),
        u32::from(ErrorCode::ConstraintTokenMint)
    );
}

/// Spec E-C4: a raffle exists only with its prize in escrow.
#[test]
fn a_prize_of_zero_is_refused() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = listed_nft(&mut test, &deployer, creator.pubkey());

    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 0);

    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::InvalidPrizeAmount)
    );
}

/// The Token program refuses to move more than the creator's account holds,
/// and the create fails with it: the raffle and the escrow that Anchor had
/// created by then are gone again (spec E-C4).
#[test]
fn a_creator_escrows_only_what_it_holds() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let nft = listed_nft(&mut test, &deployer, creator.pubkey());
    let fungible = token(&mut test, 6);
    give(&mut test, fungible, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, fungible);

    // Two of an NFT, one token more than the creator has, and the most a
    // `u64` holds.
    for (prize, amount) in [(nft, 2), (fungible, 1_001), (fungible, u64::MAX)] {
        let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, amount);

        let failed = create.fail(&mut test, &creator);

        // The Token program's `InsufficientFunds`.
        assert_eq!(failed_program(&failed), spl_token::ID, "{amount}");
        assert_eq!(custom_error(&failed), 1, "{amount}");
        assert!(create.raffle(&test).is_none());
    }

    // What the creator does hold goes through.
    let create = Create::new(creator.pubkey(), fungible, PrizeKind::Mint, fungible, 1_000);
    create.send(&mut test, &creator);
    assert_eq!(test.tokens(&create.accounts.escrow), 1_000);
    assert_eq!(test.tokens(&create.accounts.creator_token), 0);
}

/// Anchor creates the Raffle and the escrow at the creator's cost before the
/// program checks anything. A creator that can't pay for either fails there,
/// with the system program's error, and nothing is created.
///
/// A creator that can pay, and would be left with less than an account may
/// hold, fails too, in the runtime and with no program's error: an account is
/// empty, or it holds the rent of an account without data.
#[test]
fn a_creator_without_the_rent_creates_nothing() {
    let (mut test, deployer) = initialized();
    let raffle_rent = rent(&test, Raffle::SPACE);
    let rents = raffle_rent + rent(&test, spl_token::state::Account::LEN);
    let least = rent(&test, 0);
    // A creator of the registry with `balance` lamports, and its create.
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
        let prize = listed_nft(&mut test, &deployer, creator.pubkey());
        let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
        let result = test.try_send(&[create.instruction()], &[&creator]);
        (result, test.lamports(&creator.pubkey()))
    };

    // One lamport short of the Raffle's rent, and one short of both rents:
    // the system program's "insufficient funds".
    for balance in [raffle_rent - 1, rents - 1] {
        let (result, _) = create_with(balance);
        let failed = result.unwrap_err();
        assert_eq!(failed_program(&failed), system_program::ID, "{balance}");
        assert_eq!(custom_error(&failed), 1, "{balance}");
    }

    // Both rents and a remainder that no account may hold.
    for left in [1, least - 1] {
        let (result, _) = create_with(rents + left);
        let failed = result.unwrap_err();
        assert!(
            matches!(
                failed.err,
                TransactionError::InsufficientFundsForRent { .. }
            ),
            "{left}: {:?}",
            failed.err
        );
    }

    // Both rents to the lamport, which empties the creator, and both with
    // the least an account holds on top.
    for left in [0, least] {
        let (result, balance) = create_with(rents + left);
        assert!(result.is_ok(), "{left}");
        assert_eq!(balance, left);
    }
}

/// A programmable NFT's token account is frozen, and only Token Metadata's
/// own transfer moves it (registries §11, Q1). The plain transfer the create
/// makes fails, and the create with it: such an NFT can't be a prize yet.
#[test]
fn a_programmable_nft_is_not_escrowed() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = programmable_nft(&mut test, creator.pubkey());
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
    assert_eq!(test.tokens(&create.accounts.creator_token), 1);

    let failed = create.fail(&mut test, &creator);

    // The Token program's `AccountFrozen`.
    assert_eq!(failed_program(&failed), spl_token::ID);
    assert_eq!(custom_error(&failed), 17);
}

/// A token's issuer can freeze any account of it, the escrow too (registries
/// §7c). Frozen before the create, it takes no prize, and no raffle comes of
/// it.
#[test]
fn an_escrow_that_the_issuer_froze_takes_no_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = plain_token(&mut test, 6, 1_000);
    give(&mut test, prize, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    let escrow = create_associated_token_account(&test, &prize, &create.accounts.raffle);
    test.send(&[escrow], &[]);
    freeze(&mut test, prize, create.accounts.escrow);

    let failed = create.fail(&mut test, &creator);

    assert_eq!(failed_program(&failed), spl_token::ID);
    assert_eq!(custom_error(&failed), 17);
    assert!(create.raffle(&test).is_none());
}

/// A raffle's address is known before the raffle exists: the rules document
/// names it (rules §5). So anyone can create its escrow first, and a create
/// that insisted on creating it would fail. The creator then pays the
/// Raffle's rent only.
#[test]
fn an_escrow_that_exists_already_is_no_obstacle() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = listed_nft(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
    let escrow = create_associated_token_account(&test, &prize, &create.accounts.raffle);
    test.send(&[escrow], &[]);
    assert_eq!(
        test.token_account(&create.accounts.escrow).unwrap().owner,
        create.accounts.raffle
    );
    let before = test.lamports(&creator.pubkey());

    create.send(&mut test, &creator);

    assert_eq!(create.raffle(&test), Some(create.expected()));
    assert_eq!(test.tokens(&create.accounts.escrow), 1);
    assert_eq!(
        test.lamports(&creator.pubkey()),
        before - rent(&test, Raffle::SPACE)
    );
}

/// Anyone can send tokens to an escrow, before the raffle exists too. They
/// are in the escrow, and they aren't the prize: `prize_amount` is what the
/// creator put up, which the balance can't say (account model, section 8).
#[test]
fn tokens_already_in_the_escrow_are_not_the_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    give(&mut test, prize, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    give(&mut test, prize, create.accounts.raffle, 7);
    assert_eq!(test.tokens(&create.accounts.escrow), 7);

    let sent = create.send(&mut test, &creator);

    assert_eq!(test.tokens(&create.accounts.escrow), 407);
    assert_eq!(test.tokens(&create.accounts.creator_token), 600);
    let raffle = create.raffle(&test).unwrap();
    assert_eq!(raffle.prize_amount, 400);
    assert_eq!(sent.event::<RaffleCreated>().prize_amount, 400);
}

/// Anyone can send lamports to the raffle's address and to its escrow's
/// before either exists. That must not keep the raffle from being created: a
/// plain create fails on an address that already holds lamports. The creator
/// pays what is missing.
#[test]
fn lamports_sent_to_the_raffles_addresses_are_no_obstacle() {
    for more_than_the_rent in [false, true] {
        let (mut test, deployer) = initialized();
        let creator = partner(&mut test, &deployer);
        let prize = listed_nft(&mut test, &deployer, creator.pubkey());
        let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
        let rents = [
            (create.accounts.raffle, rent(&test, Raffle::SPACE)),
            (
                create.accounts.escrow,
                rent(&test, spl_token::state::Account::LEN),
            ),
        ];
        // Twice an account's rent, or the least an empty address can be sent,
        // which is less than either rent.
        let sent = |rent: u64| {
            if more_than_the_rent {
                2 * rent
            } else {
                test.svm.minimum_balance_for_rent_exemption(0)
            }
        };
        let gifts = rents.map(|(address, rent)| (address, rent, sent(rent)));
        for (address, rent, gift) in gifts {
            assert!(more_than_the_rent || gift < rent);
            test.svm.airdrop(&address, gift).unwrap();
        }
        let before = test.lamports(&creator.pubkey());

        create.send(&mut test, &creator);

        assert_eq!(create.raffle(&test), Some(create.expected()));
        assert_eq!(test.tokens(&create.accounts.escrow), 1);
        let mut paid = 0;
        for (address, rent, gift) in gifts {
            assert_eq!(test.lamports(&address), rent.max(gift));
            paid += rent.saturating_sub(gift);
        }
        assert_eq!(test.lamports(&creator.pubkey()), before - paid);
    }
}

/// The escrow is the Raffle's associated token account, and no other account
/// in its place takes the prize.
#[test]
fn the_escrow_is_the_raffles_associated_token_account() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    give(&mut test, prize, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let payer = test.payer.pubkey();

    // A token account of the prize's that isn't the Raffle's: the payer's.
    let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    create.accounts.escrow = get_associated_token_address(&payer, &prize);
    assert_eq!(
        create.refused_at(&mut test, &creator, "escrow"),
        u32::from(ErrorCode::ConstraintTokenOwner)
    );

    // The Raffle's own token account, at another address than the associated
    // one. Only the program signs for a Raffle, so nothing could ever move a
    // prize out of an account the program doesn't look for.
    let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    create.accounts.escrow = other_token_account(&mut test, prize, create.accounts.raffle);
    assert_eq!(
        create.refused_at(&mut test, &creator, "escrow"),
        u32::from(ErrorCode::AccountNotAssociatedTokenAccount)
    );

    // An address with nothing at it. Anchor asks the Associated Token program
    // to create the Raffle's account, which that program derives itself: the
    // instruction didn't bring it, so the runtime stops the call.
    let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    create.accounts.escrow = Keypair::new().pubkey();
    let failed = create.fail(&mut test, &creator);
    assert_eq!(
        failed.err,
        TransactionError::InstructionError(0, InstructionError::MissingAccount),
        "{}",
        failed.meta.pretty_logs()
    );
}

// The nonce.

/// The nonce is the creator's own number for a raffle, and a seed of its
/// address. A second raffle for the same creator and nonce fails for as long
/// as the first exists: that is what makes the GM bot's create for a period
/// idempotent (rules §6).
#[test]
fn a_creator_uses_a_nonce_once_at_a_time() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    give(&mut test, prize, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let first = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    first.send(&mut test, &creator);
    let raffle = test.svm.get_account(&first.accounts.raffle).unwrap();

    // Another prize amount doesn't make it another raffle.
    let again = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 100);
    let failed = test
        .try_send(&[again.instruction()], &[&creator])
        .unwrap_err();

    // The system program's "already in use": Anchor creates the Raffle
    // before the program checks anything.
    assert_eq!(failed_program(&failed), system_program::ID);
    assert_eq!(custom_error(&failed), 0);
    // The first raffle is as it was, and so is its escrow.
    assert_eq!(test.svm.get_account(&first.accounts.raffle), Some(raffle));
    assert_eq!(test.tokens(&first.accounts.escrow), 400);
    assert_eq!(test.tokens(&first.accounts.creator_token), 600);
}

/// Each nonce is a raffle of its own, and so is each creator's use of one. A
/// second raffle for the same token shares nothing with the first: each has
/// its own escrow.
#[test]
fn each_creator_and_nonce_is_a_raffle_of_its_own() {
    let (mut test, deployer) = initialized();
    let (first, second) = (partner(&mut test, &deployer), partner(&mut test, &deployer));
    let prize = token(&mut test, 6);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    for creator in [&first, &second] {
        give(&mut test, prize, creator.pubkey(), 1_000);
    }

    // The lowest nonce and the highest are nonces like any other.
    let creates = [(&first, 0, 100), (&first, u64::MAX, 200), (&second, 0, 300)].map(
        |(creator, nonce, amount)| {
            let create = Create::with_nonce(
                creator.pubkey(),
                nonce,
                prize,
                PrizeKind::Mint,
                prize,
                amount,
            );
            create.send(&mut test, creator);
            create
        },
    );

    for create in &creates {
        assert_eq!(create.raffle(&test), Some(create.expected()));
        assert_eq!(test.tokens(&create.accounts.escrow), create.prize_amount);
    }
    let [a, b, c] = creates.map(|create| (create.accounts.raffle, create.accounts.escrow));
    assert!(a.0 != b.0 && a.0 != c.0 && b.0 != c.0);
    assert!(a.1 != b.1 && a.1 != c.1 && b.1 != c.1);
    assert_eq!(
        test.tokens(&get_associated_token_address(&first.pubkey(), &prize)),
        700
    );
    assert_eq!(
        test.tokens(&get_associated_token_address(&second.pubkey(), &prize)),
        700
    );
}

/// A raffle has one address, and `create_raffle` creates it nowhere else.
#[test]
fn create_raffle_creates_the_raffle_only_at_its_seeds() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let other = partner(&mut test, &deployer);
    let prize = listed_nft(&mut test, &deployer, creator.pubkey());

    for elsewhere in [
        // Another nonce's raffle, another creator's, and no raffle's at all.
        pda::raffle(&creator.pubkey(), NONCE + 1).0,
        pda::raffle(&other.pubkey(), NONCE).0,
        Keypair::new().pubkey(),
    ] {
        let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
        create.accounts.raffle = elsewhere;
        // The escrow a client would derive for the address it names.
        create.accounts.escrow = pda::token_escrow(&elsewhere, &prize).0;

        assert_eq!(
            create.refused_at(&mut test, &creator, "raffle"),
            u32::from(ErrorCode::ConstraintSeeds),
            "{elsewhere}"
        );
    }
}

// The creator.

/// Registries RD4: the authority is a creator without an entry. Its create
/// says so. It can leave the entry out, or pass the address one would have,
/// as a client that follows the IDL does: nothing is there, and nothing has
/// to be.
#[test]
fn the_authority_creates_without_an_entry() {
    let (mut test, deployer) = initialized();
    let prize = token(&mut test, 6);
    give(&mut test, prize, deployer.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    assert!(test.creator_entry(&deployer.pubkey()).is_none());

    for (nonce, with_the_address) in [(1, false), (2, true)] {
        let mut create =
            Create::with_nonce(deployer.pubkey(), nonce, prize, PrizeKind::Mint, prize, 100);
        if !with_the_address {
            create = create.without_entry();
        }

        let sent = create.send(&mut test, &deployer);

        let raffle = create.raffle(&test).unwrap();
        assert_eq!(raffle, create.expected());
        assert_eq!(raffle.creator, deployer.pubkey());
        assert_eq!(
            sent.event::<RaffleCreated>(),
            created_event(
                create.accounts.raffle,
                &raffle,
                true,
                PrizeKind::Mint,
                prize
            )
        );
    }
    // Creating made it no entry.
    assert!(test.creator_entry(&deployer.pubkey()).is_none());
}

/// The authority can have an entry it doesn't need (docs/instructions.md,
/// `creator_add`). Its create is the authority's whether or not it passes
/// the entry: the event says who the creator is, not what it passed.
#[test]
fn the_authority_is_the_authority_with_an_entry_too() {
    let (mut test, deployer) = initialized();
    test.send(
        &[creator_add(
            deployer.pubkey(),
            deployer.pubkey(),
            label("PiggyGang DAO"),
        )],
        &[&deployer],
    );
    let prize = token(&mut test, 6);
    give(&mut test, prize, deployer.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);

    for (nonce, with_entry) in [(1, true), (2, false)] {
        let mut create =
            Create::with_nonce(deployer.pubkey(), nonce, prize, PrizeKind::Mint, prize, 100);
        if !with_entry {
            create = create.without_entry();
        }

        let sent = create.send(&mut test, &deployer);

        assert!(sent.event::<RaffleCreated>().created_by_authority);
    }
}

/// Spec E-C1: a wallet that is neither the authority nor in the Creator
/// Registry creates nothing, whatever it passes for an entry.
#[test]
fn a_wallet_outside_the_registry_creates_nothing() {
    let (mut test, deployer) = initialized();
    let stranger = test.stranger();
    // The prize is one a creator could raffle.
    let prize = listed_nft(&mut test, &deployer, stranger.pubkey());

    // No entry.
    let create = Create::new(stranger.pubkey(), prize, PrizeKind::Mint, prize, 1).without_entry();
    assert_eq!(
        create.refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );

    // The address its entry would have: nothing is there.
    let create = Create::new(stranger.pubkey(), prize, PrizeKind::Mint, prize, 1);
    assert!(test.creator_entry(&stranger.pubkey()).is_none());
    assert_eq!(
        create.refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );

    // Lamports that someone sent to that address are no entry either.
    test.svm
        .airdrop(&pda::creator_entry(&stranger.pubkey()).0, 2_000_000)
        .unwrap();
    assert_eq!(
        create.refused(&mut test, &stranger),
        u32::from(RaffleError::CreatorNotApproved)
    );
}

/// The entry is an account that `creator_add` created: the program's, and a
/// `CreatorEntry`. The create reads the account itself, so each of the two
/// is checked here: nothing else at a wallet's entry address admits it. No
/// instruction leaves such an account there.
#[test]
fn only_an_entry_of_the_registry_admits_a_creator() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let stranger = test.stranger();
    let prize = listed_nft(&mut test, &deployer, stranger.pubkey());
    let entry = test
        .svm
        .get_account(&pda::creator_entry(&creator.pubkey()).0)
        .unwrap();
    let prize_entry = test
        .svm
        .get_account(&pda::prize_entry(PrizeKind::Mint.into(), &prize).0)
        .unwrap();
    let address = pda::creator_entry(&stranger.pubkey()).0;
    let create = Create::new(stranger.pubkey(), prize, PrizeKind::Mint, prize, 1);
    assert_eq!(create.accounts.creator_entry, Some(address));

    for (what, account) in [
        (
            "an entry's bytes under another program",
            Account {
                owner: spl_token::ID,
                ..entry.clone()
            },
        ),
        ("another account of the program's", prize_entry),
        (
            "an account the program was only assigned",
            Account {
                data: vec![0; entry.data.len()],
                ..entry.clone()
            },
        ),
        (
            "an entry cut short",
            Account {
                data: entry.data[..entry.data.len() - 1].to_vec(),
                ..entry.clone()
            },
        ),
    ] {
        test.svm.set_account(address, account).unwrap();

        assert_eq!(
            create.refused(&mut test, &stranger),
            u32::from(RaffleError::CreatorNotApproved),
            "{what}"
        );
    }

    // An entry is what admits it: the address is cleared of what was put
    // there, the authority adds the wallet, and the same create goes through.
    test.svm.set_account(address, Account::default()).unwrap();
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

/// An entry admits the wallet it was added for. The seeds tie its address to
/// the creator, so no wallet creates on another's entry, and no account at
/// another address passes for one.
#[test]
fn an_entry_admits_only_its_own_wallet() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let stranger = test.stranger();
    let prize = listed_nft(&mut test, &deployer, stranger.pubkey());

    // The entry of a wallet that is in the registry.
    let mut create = Create::new(stranger.pubkey(), prize, PrizeKind::Mint, prize, 1);
    create.accounts.creator_entry = Some(pda::creator_entry(&creator.pubkey()).0);
    assert_eq!(
        create.refused_at(&mut test, &stranger, "creator_entry"),
        u32::from(ErrorCode::ConstraintSeeds)
    );

    // Any other account, the program's own among them, is at another
    // address too.
    for other in [
        pda::config().0,
        pda::prize_entry(PrizeKind::Mint.into(), &prize).0,
        stranger.pubkey(),
    ] {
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
fn create_raffle_needs_the_creators_signature() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = listed_nft(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
    let mut instruction = create.instruction();
    assert_eq!(instruction.accounts[0].pubkey, creator.pubkey());
    instruction.accounts[0].is_signer = false;

    let failed = test.try_send(&[instruction], &[]).unwrap_err();

    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::AccountNotSigner)
    );
    assert_eq!(failed_account(&failed).as_deref(), Some("creator"));
    assert!(create.raffle(&test).is_none());
    assert_eq!(test.tokens(&create.accounts.creator_token), 1);
}

/// Spec E-C6: removing a creator gates its next create, and nothing else. Its
/// raffle and the prize in it stay exactly as they are.
#[test]
fn a_removed_creator_keeps_its_raffle_and_creates_no_other() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    give(&mut test, prize, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let first = Create::with_nonce(creator.pubkey(), 1, prize, PrizeKind::Mint, prize, 400);
    first.send(&mut test, &creator);
    let live = [first.accounts.raffle, first.accounts.escrow]
        .map(|address| test.svm.get_account(&address).unwrap());

    test.send(
        &[creator_remove(deployer.pubkey(), creator.pubkey())],
        &[&deployer],
    );

    assert_eq!(
        [first.accounts.raffle, first.accounts.escrow]
            .map(|address| test.svm.get_account(&address).unwrap()),
        live
    );
    // With the address its entry had, and without.
    let second = Create::with_nonce(creator.pubkey(), 2, prize, PrizeKind::Mint, prize, 400);
    assert_eq!(
        second.refused(&mut test, &creator),
        u32::from(RaffleError::CreatorNotApproved)
    );
    assert_eq!(
        second.without_entry().refused(&mut test, &creator),
        u32::from(RaffleError::CreatorNotApproved)
    );

    // Added again, it creates again (registries §2).
    test.send(
        &[creator_add(
            deployer.pubkey(),
            creator.pubkey(),
            label("Partner X"),
        )],
        &[&deployer],
    );
    let second = Create::with_nonce(creator.pubkey(), 2, prize, PrizeKind::Mint, prize, 400);
    second.send(&mut test, &creator);
    assert_eq!(second.raffle(&test), Some(second.expected()));
}

/// Registries RD4: creating without an entry belongs to whoever is the
/// authority at that moment. It moves with the authority, and a proposed
/// successor doesn't have it yet.
#[test]
fn creating_without_an_entry_moves_with_the_authority() {
    let (mut test, deployer) = initialized();
    let heir = test.stranger();
    let prize = token(&mut test, 6);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    for wallet in [&deployer, &heir] {
        give(&mut test, prize, wallet.pubkey(), 1_000);
    }
    let create = |wallet: &Keypair, nonce| {
        Create::with_nonce(wallet.pubkey(), nonce, prize, PrizeKind::Mint, prize, 100)
            .without_entry()
    };

    test.send(
        &[set_authority(deployer.pubkey(), heir.pubkey())],
        &[&deployer],
    );
    // Proposed, not accepted: the deployer is still the authority.
    assert_eq!(
        create(&heir, 1).refused(&mut test, &heir),
        u32::from(RaffleError::CreatorNotApproved)
    );
    let sent = create(&deployer, 1).send(&mut test, &deployer);
    assert!(sent.event::<RaffleCreated>().created_by_authority);

    test.send(&[accept_authority(heir.pubkey())], &[&heir]);

    let sent = create(&heir, 2).send(&mut test, &heir);
    assert!(sent.event::<RaffleCreated>().created_by_authority);
    // The old authority is a wallet like any other from here on. Its raffle
    // stays, and still names it as its creator.
    assert_eq!(
        create(&deployer, 2).refused(&mut test, &deployer),
        u32::from(RaffleError::CreatorNotApproved)
    );
    let (first, _) = pda::raffle(&deployer.pubkey(), 1);
    assert_eq!(test.raffle(&first).unwrap().creator, deployer.pubkey());
}

// The prize.

/// A `Collection` entry admits every NFT that its collection has verified,
/// and the event names the entry that admitted the prize (registries §5).
#[test]
fn a_collection_entry_admits_an_nft_of_its_collection() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, item) = listed_collection(&mut test, &deployer, creator.pubkey());
    // The item has no entry of its own.
    assert!(test.prize_entry(PrizeKind::Mint, &item).is_none());
    let create = Create::new(creator.pubkey(), item, PrizeKind::Collection, collection, 1);

    let sent = create.send(&mut test, &creator);

    let raffle = create.raffle(&test).unwrap();
    assert_eq!(raffle, create.expected());
    assert_eq!(raffle.prize_mint, item);
    assert_eq!(test.tokens(&create.accounts.escrow), 1);
    assert_eq!(
        sent.event::<RaffleCreated>(),
        created_event(
            create.accounts.raffle,
            &raffle,
            false,
            PrizeKind::Collection,
            collection
        )
    );

    // A second NFT of the collection needs no entry either.
    let second = collection_item(&mut test, collection, true);
    give(&mut test, second, creator.pubkey(), 1);
    let create = Create::with_nonce(
        creator.pubkey(),
        NONCE + 1,
        second,
        PrizeKind::Collection,
        collection,
        1,
    );
    create.send(&mut test, &creator);
    assert_eq!(test.tokens(&create.accounts.escrow), 1);
}

/// Spec E-C2, for a collection: what the collection hasn't verified isn't of
/// it. A look-alike that names the collection gets an error of its own, which
/// tells it from a prize of another collection (registries §5).
#[test]
fn a_collection_entry_refuses_what_its_collection_has_not_verified() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, _) = listed_collection(&mut test, &deployer, creator.pubkey());
    let other_collection = collection_nft(&mut test);
    let create = |prize| {
        Create::new(
            creator.pubkey(),
            prize,
            PrizeKind::Collection,
            collection,
            1,
        )
    };

    // Anyone can mint an NFT whose metadata names the collection.
    let look_alike = collection_item(&mut test, collection, false);
    give(&mut test, look_alike, creator.pubkey(), 1);
    assert_eq!(
        create(look_alike).refused(&mut test, &creator),
        u32::from(RaffleError::PrizeCollectionUnverified)
    );

    // An NFT that another collection has verified, one in no collection, and
    // the collection's own NFT, which the entry names and doesn't admit.
    let of_another = collection_item(&mut test, other_collection, true);
    let single = nft(&mut test);
    for prize in [of_another, single, collection] {
        give(&mut test, prize, creator.pubkey(), 1);
        assert_eq!(
            create(prize).refused(&mut test, &creator),
            u32::from(RaffleError::PrizeNotAllowlisted),
            "{prize}"
        );
    }
}

/// A `Collection` entry reads the verified flag, which is Token Metadata's
/// word and not the collection authority's on each prize. Token Metadata
/// copies a verified NFT's collection, flag included, onto every edition
/// printed from it, and whoever holds the NFT prints one, alone, as far as
/// its print supply goes. So the entry admits such a print like the NFT.
#[test]
fn a_collection_entry_admits_a_print_of_a_verified_nft() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let collection = collection_nft(&mut test);
    allowlist(&mut test, &deployer, PrizeKind::Collection, collection);
    let original = printable_collection_item(&mut test, collection);
    // The creator holds the NFT, and is no authority of it or of its
    // collection.
    give(&mut test, original, creator.pubkey(), 1);
    assert_ne!(
        metadata(&test, &original).update_authority,
        creator.pubkey()
    );

    let print = print_edition(&mut test, &creator, original, 1);

    let printed = metadata(&test, &print);
    assert_eq!(
        printed.collection.map(|named| (named.key, named.verified)),
        Some((collection, true))
    );
    assert_eq!(
        (mint(&test, &print).decimals, mint(&test, &print).supply),
        (0, 1)
    );
    let create = Create::new(
        creator.pubkey(),
        print,
        PrizeKind::Collection,
        collection,
        1,
    );
    create.send(&mut test, &creator);
    assert_eq!(create.raffle(&test).unwrap().prize_mint, print);
    assert_eq!(test.tokens(&create.accounts.escrow), 1);
    // The NFT it was printed from is still the creator's.
    assert_eq!(
        test.tokens(&get_associated_token_address(&creator.pubkey(), &original)),
        1
    );
}

/// A collection is an NFT that others are verified into, and any NFT can be
/// one: Token Metadata asks only its update authority. So a `Collection`
/// entry admits whatever the update authority of the mint it names verifies,
/// also where that mint was meant as a 1/1. Such a mint belongs under `Mint`.
#[test]
fn a_collection_entry_trusts_the_update_authority_of_the_mint_it_names() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    // A 1/1: nothing says it is a collection.
    let single = nft(&mut test);
    assert_eq!(metadata(&test, &single).collection_details, None);
    allowlist(&mut test, &deployer, PrizeKind::Collection, single);
    // Its update authority, the payer here, verifies another NFT into it.
    let item = collection_item(&mut test, single, true);
    give(&mut test, item, creator.pubkey(), 1);

    let create = Create::new(creator.pubkey(), item, PrizeKind::Collection, single, 1);
    create.send(&mut test, &creator);

    assert_eq!(test.tokens(&create.accounts.escrow), 1);
}

/// A collection can verify a token that is no NFT. A `Collection` entry
/// admits NFTs: one token, without decimals (registries §5).
#[test]
fn a_collection_entry_admits_only_an_nft() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, _) = listed_collection(&mut test, &deployer, creator.pubkey());
    let asset = collection_asset(&mut test, collection);
    give(&mut test, asset, creator.pubkey(), ASSET_SUPPLY);
    assert_eq!(
        (mint(&test, &asset).decimals, mint(&test, &asset).supply),
        (0, ASSET_SUPPLY)
    );

    let create = Create::new(
        creator.pubkey(),
        asset,
        PrizeKind::Collection,
        collection,
        1,
    );

    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotNft)
    );
}

/// A `Collection` entry is checked against the prize's Token Metadata, which
/// the create has to bring: the account at the mint's metadata address, and
/// no other.
#[test]
fn a_collection_entry_needs_the_prizes_metadata() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, item) = listed_collection(&mut test, &deployer, creator.pubkey());
    let create = || Create::new(creator.pubkey(), item, PrizeKind::Collection, collection, 1);

    // None: an instruction that leaves out an account it needs.
    let mut without = create();
    without.accounts.prize_metadata = None;
    assert_eq!(
        without.refused_at(&mut test, &creator, "prize_metadata"),
        u32::from(ErrorCode::ConstraintAccountIsNone)
    );

    // Another NFT's metadata, of the same collection and just as verified: it
    // says nothing about this prize.
    let other = collection_item(&mut test, collection, true);
    let mut with_another = create();
    with_another.accounts.prize_metadata = Some(pda::token_metadata(&other).0);
    assert_eq!(
        with_another.refused_at(&mut test, &creator, "prize_metadata"),
        u32::from(ErrorCode::ConstraintSeeds)
    );

    // Its own goes through.
    create().send(&mut test, &creator);
}

/// A token without Token Metadata is of no collection. Nor do lamports at
/// its metadata address make it one.
#[test]
fn a_collection_entry_refuses_a_token_without_metadata() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, _) = listed_collection(&mut test, &deployer, creator.pubkey());
    // One token without decimals: an NFT's mint, as far as the Token program
    // can tell.
    let prize = plain_token(&mut test, 0, 1);
    give(&mut test, prize, creator.pubkey(), 1);
    let create = Create::new(
        creator.pubkey(),
        prize,
        PrizeKind::Collection,
        collection,
        1,
    );

    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );

    test.svm
        .airdrop(&pda::token_metadata(&prize).0, 2_000_000)
        .unwrap();
    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );

    // The metadata is the mint's when three things hold: it is at the mint's
    // metadata address, Token Metadata owns it, and it names the mint. The
    // seeds hold the first (`the_prizes_metadata_is_the_account_at_its_address`).
    // Only Token Metadata can put an account at that address, so no
    // instruction leaves the two below: each check is what would catch one.
    let item = collection_item(&mut test, collection, true);
    let of_the_item = test.svm.get_account(&pda::token_metadata(&item).0).unwrap();
    // A verified NFT's metadata with this mint in the place of its own: what
    // a metadata of this mint's would be. The mint follows the key byte and
    // the update authority.
    let mut of_the_prize = of_the_item.clone();
    assert_eq!(of_the_prize.data[33..65], item.to_bytes());
    of_the_prize.data[33..65].copy_from_slice(prize.as_ref());
    let address = pda::token_metadata(&prize).0;
    let place = |test: &mut Test, account: &Account| {
        test.svm.set_account(address, account.clone()).unwrap();
    };

    // It names the mint, in an account that isn't Token Metadata's.
    let elsewhere = Account {
        owner: spl_token::ID,
        ..of_the_prize.clone()
    };
    place(&mut test, &elsewhere);
    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );

    // Token Metadata's, and it names the NFT it was copied from.
    place(&mut test, &of_the_item);
    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );

    // Token Metadata's, and it names the mint: that is admitted.
    place(&mut test, &of_the_prize);
    create.send(&mut test, &creator);
}

/// Token Metadata keeps the metadata account of an NFT that was burned: one
/// byte, which is no metadata. An account of Token Metadata's that doesn't
/// read as one names no collection.
#[test]
fn a_collection_entry_refuses_a_prize_whose_metadata_is_no_metadata() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, item) = listed_collection(&mut test, &deployer, creator.pubkey());
    burn_nft(&mut test, item, &creator, collection);
    let remains = test.svm.get_account(&pda::token_metadata(&item).0).unwrap();
    assert_eq!(remains.owner, mpl_token_metadata::ID);
    assert_eq!(remains.data, [0]);
    // Nothing is left of a burned NFT to put up. So the same remains go
    // under a token the creator does hold: one token, no decimals.
    let prize = plain_token(&mut test, 0, 1);
    give(&mut test, prize, creator.pubkey(), 1);
    test.svm
        .set_account(pda::token_metadata(&prize).0, remains)
        .unwrap();

    let create = Create::new(
        creator.pubkey(),
        prize,
        PrizeKind::Collection,
        collection,
        1,
    );

    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );
}

/// The metadata's address is checked whenever a create passes it, also under
/// a `Mint` entry, which doesn't read it: an account at the wrong address is
/// a malformed instruction.
#[test]
fn the_prizes_metadata_is_the_account_at_its_address() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = listed_nft(&mut test, &deployer, creator.pubkey());
    let other = nft(&mut test);

    let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
    create.accounts.prize_metadata = Some(pda::token_metadata(&other).0);

    assert_eq!(
        create.refused_at(&mut test, &creator, "prize_metadata"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
}

/// Spec E-C2: a prize that no entry admits is no raffle's prize. A `Mint`
/// entry admits its own mint and no other.
#[test]
fn a_prize_that_no_entry_admits_is_refused() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let listed = listed_nft(&mut test, &deployer, creator.pubkey());
    let unlisted = nft(&mut test);
    give(&mut test, unlisted, creator.pubkey(), 1);

    // The address its own entry would have: nothing is there.
    let create = Create::new(creator.pubkey(), unlisted, PrizeKind::Mint, unlisted, 1);
    assert_eq!(
        create.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::AccountNotInitialized)
    );

    // The entry of a prize that is listed.
    let create = Create::new(creator.pubkey(), unlisted, PrizeKind::Mint, listed, 1);
    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );
}

/// Registries RD5: the authority creates without a `CreatorEntry`, and not
/// without a `PrizeEntry`. Every prize in escrow passed the allowlist.
#[test]
fn the_authority_gets_no_way_around_the_allowlist() {
    let (mut test, deployer) = initialized();
    let listed = listed_nft(&mut test, &deployer, deployer.pubkey());
    let unlisted = nft(&mut test);
    give(&mut test, unlisted, deployer.pubkey(), 1);

    let create =
        Create::new(deployer.pubkey(), unlisted, PrizeKind::Mint, listed, 1).without_entry();
    assert_eq!(
        create.refused(&mut test, &deployer),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );

    let create =
        Create::new(deployer.pubkey(), unlisted, PrizeKind::Mint, unlisted, 1).without_entry();
    assert_eq!(
        create.refused_at(&mut test, &deployer, "prize_entry"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
}

/// An address can have an entry of each kind it fits, and each says what it
/// admits (registries §3). A collection's mint listed both ways: the `Mint`
/// entry admits the collection's own NFT, the `Collection` entry its members,
/// and neither the other's.
#[test]
fn an_entry_admits_what_its_own_kind_names() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, item) = listed_collection(&mut test, &deployer, creator.pubkey());
    allowlist(&mut test, &deployer, PrizeKind::Mint, collection);
    give(&mut test, collection, creator.pubkey(), 1);

    let mut nonce = 0;
    let mut create = |prize, kind| {
        nonce += 1;
        Create::with_nonce(creator.pubkey(), nonce, prize, kind, collection, 1)
    };

    assert_eq!(
        create(item, PrizeKind::Mint).refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );
    assert_eq!(
        create(collection, PrizeKind::Collection).refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );
    create(item, PrizeKind::Collection).send(&mut test, &creator);
    create(collection, PrizeKind::Mint).send(&mut test, &creator);
}

/// A `CoreCollection` entry admits Core assets, which have no mint: no token
/// is of a Core collection. The escrow of a Core asset lands with PIG-142.
#[test]
fn a_core_collection_entry_admits_no_token() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let collection = core_collection(&mut test);
    allowlist(&mut test, &deployer, PrizeKind::CoreCollection, collection);
    let prize = nft(&mut test);
    give(&mut test, prize, creator.pubkey(), 1);

    let create = Create::new(
        creator.pubkey(),
        prize,
        PrizeKind::CoreCollection,
        collection,
        1,
    );

    assert_eq!(
        create.refused(&mut test, &creator),
        u32::from(RaffleError::PrizeNotAllowlisted)
    );
}

/// Spec E-C7: delisting a prize gates the next create with it, and nothing
/// else. The raffle that holds such a prize stays exactly as it is.
#[test]
fn a_delisted_prize_stays_in_its_raffle_and_enters_no_other() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, item) = listed_collection(&mut test, &deployer, creator.pubkey());
    let second = collection_item(&mut test, collection, true);
    give(&mut test, second, creator.pubkey(), 1);
    let first = Create::with_nonce(
        creator.pubkey(),
        1,
        item,
        PrizeKind::Collection,
        collection,
        1,
    );
    first.send(&mut test, &creator);
    let live = [first.accounts.raffle, first.accounts.escrow]
        .map(|address| test.svm.get_account(&address).unwrap());

    test.send(
        &[allowlist_remove(
            deployer.pubkey(),
            PrizeKind::Collection,
            collection,
        )],
        &[&deployer],
    );

    assert_eq!(
        [first.accounts.raffle, first.accounts.escrow]
            .map(|address| test.svm.get_account(&address).unwrap()),
        live
    );
    let next = Create::with_nonce(
        creator.pubkey(),
        2,
        second,
        PrizeKind::Collection,
        collection,
        1,
    );
    assert_eq!(
        next.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
}

/// The prize's entry is an account that `allowlist_add` created, at the
/// address it created it at. Nothing else in its place admits a prize.
#[test]
fn only_an_entry_of_the_allowlist_admits_a_prize() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = listed_nft(&mut test, &deployer, creator.pubkey());
    let entry = pda::prize_entry(PrizeKind::Mint.into(), &prize).0;
    let mut create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);

    // The program's accounts that are no `PrizeEntry`.
    for other in [pda::config().0, pda::creator_entry(&creator.pubkey()).0] {
        create.accounts.prize_entry = other;
        assert_eq!(
            create.refused_at(&mut test, &creator, "prize_entry"),
            u32::from(ErrorCode::AccountDiscriminatorMismatch),
            "{other}"
        );
    }

    // The entry's bytes in an account of the creator's own program: here the
    // Token program's.
    let mut copy = test.svm.get_account(&entry).unwrap();
    copy.owner = spl_token::ID;
    let copied = Keypair::new().pubkey();
    test.svm.set_account(copied, copy).unwrap();
    create.accounts.prize_entry = copied;
    assert_eq!(
        create.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::AccountOwnedByWrongProgram)
    );

    // An account of the program's that reads as an entry for the prize, away
    // from the entry's address. No instruction creates such an account: the
    // seeds are what would catch it.
    let forged = Keypair::new().pubkey();
    test.svm
        .set_account(forged, test.svm.get_account(&entry).unwrap())
        .unwrap();
    create.accounts.prize_entry = forged;
    assert_eq!(
        create.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::ConstraintSeeds)
    );

    // The entry itself goes through.
    create.accounts.prize_entry = entry;
    create.send(&mut test, &creator);
}

/// Registries RD10: a prize is a mint of the classic Token program. A
/// Token-2022 mint has no entry, and isn't read as a prize under another's.
#[test]
fn the_prize_is_a_mint_of_the_classic_token_program() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let listed = listed_nft(&mut test, &deployer, creator.pubkey());
    // The same bytes under the other token program.
    let token_2022_mint = Keypair::new().pubkey();
    let account = Account {
        owner: anchor_spl::token_2022::ID,
        ..test.svm.get_account(&listed).unwrap()
    };
    test.svm.set_account(token_2022_mint, account).unwrap();

    let create = Create::new(
        creator.pubkey(),
        token_2022_mint,
        PrizeKind::Mint,
        listed,
        1,
    );

    assert_eq!(
        create.refused_at(&mut test, &creator, "prize_mint"),
        u32::from(ErrorCode::AccountOwnedByWrongProgram)
    );
}

/// The three programs a create calls are taken at their addresses, and the
/// event authority is the program's own. Another program in the place of one
/// of the three is refused before anything is created.
#[test]
fn the_programs_of_a_create_are_the_ones_it_names() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = listed_nft(&mut test, &deployer, creator.pubkey());
    let create = || Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);
    // A program that is none of the three.
    let other = mpl_token_metadata::ID;

    let mut wrong = create();
    wrong.accounts.token_program = other;
    assert_eq!(
        wrong.refused_at(&mut test, &creator, "token_program"),
        u32::from(ErrorCode::InvalidProgramId)
    );
    // Token-2022 is another program too (registries RD10).
    let mut wrong = create();
    wrong.accounts.token_program = anchor_spl::token_2022::ID;
    assert_eq!(
        wrong.refused_at(&mut test, &creator, "token_program"),
        u32::from(ErrorCode::InvalidProgramId)
    );
    let mut wrong = create();
    wrong.accounts.associated_token_program = other;
    assert_eq!(
        wrong.refused_at(&mut test, &creator, "associated_token_program"),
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
    // the accounts for the event: without it the create can't emit
    // (docs/instructions.md, section 1).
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

// The registries, the pause and the config.

/// A remove and a create in one transaction run in their order (registries
/// §5): an entry is gone for the create that follows its remove, and there
/// for the create that comes before it. A transaction is all or nothing, so
/// a create that fails takes the remove before it along.
#[test]
fn a_remove_and_a_create_in_one_transaction_run_in_their_order() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    give(&mut test, prize, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 400);
    let remove_creator = creator_remove(deployer.pubkey(), creator.pubkey());
    let delist = allowlist_remove(deployer.pubkey(), PrizeKind::Mint, prize);
    let signers = [&deployer, &creator];

    let failed = test
        .try_send(&[remove_creator.clone(), create.instruction()], &signers)
        .unwrap_err();
    assert_eq!(
        custom_error(&failed),
        u32::from(RaffleError::CreatorNotApproved)
    );
    assert!(test.creator_entry(&creator.pubkey()).is_some());

    let failed = test
        .try_send(&[delist.clone(), create.instruction()], &signers)
        .unwrap_err();
    assert_eq!(
        custom_error(&failed),
        u32::from(ErrorCode::AccountNotInitialized)
    );
    assert_eq!(failed_account(&failed).as_deref(), Some("prize_entry"));
    assert!(test.prize_entry(PrizeKind::Mint, &prize).is_some());

    // The create first: the raffle is there, and both entries are gone.
    let sent = test.send(&[create.instruction(), remove_creator, delist], &signers);
    assert_eq!(create.raffle(&test), Some(create.expected()));
    assert_eq!(test.tokens(&create.accounts.escrow), 400);
    assert!(test.creator_entry(&creator.pubkey()).is_none());
    assert!(test.prize_entry(PrizeKind::Mint, &prize).is_none());
    assert_eq!(sent.events().len(), 3);
}

/// Spec E-C6 and E-C7 in their mechanical form (registries §5): the create
/// reads both entries and writes neither, and the raffle holds no reference
/// to them. So nothing that happens to an entry later can reach the raffle.
#[test]
fn create_raffle_reads_the_registries_and_keeps_no_reference() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, item) = listed_collection(&mut test, &deployer, creator.pubkey());
    let entries = [
        pda::creator_entry(&creator.pubkey()).0,
        pda::prize_entry(PrizeKind::Collection.into(), &collection).0,
    ];
    let before = entries.map(|address| test.svm.get_account(&address).unwrap());
    let create = Create::new(creator.pubkey(), item, PrizeKind::Collection, collection, 1);

    create.send(&mut test, &creator);

    assert_eq!(
        entries.map(|address| test.svm.get_account(&address).unwrap()),
        before
    );
    // Neither entry's address is anywhere in the Raffle, and nor is the
    // collection that admitted the prize: the event is where that is.
    let raffle = test.svm.get_account(&create.accounts.raffle).unwrap();
    for absent in [entries[0], entries[1], collection] {
        assert!(
            !raffle
                .data
                .windows(32)
                .any(|window| window == absent.as_ref()),
            "{absent}"
        );
    }

    // Both entries go, and the raffle and its prize are as they were.
    let live = [create.accounts.raffle, create.accounts.escrow]
        .map(|address| test.svm.get_account(&address).unwrap());
    test.send(
        &[
            creator_remove(deployer.pubkey(), creator.pubkey()),
            allowlist_remove(deployer.pubkey(), PrizeKind::Collection, collection),
        ],
        &[&deployer],
    );
    assert_eq!(
        [create.accounts.raffle, create.accounts.escrow]
            .map(|address| test.svm.get_account(&address).unwrap()),
        live
    );
}

/// Spec E-C5: a pause blocks creation for everyone, the authority included,
/// and lifting it opens it again.
#[test]
fn create_raffle_is_blocked_while_the_program_is_paused() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    for wallet in [&creator, &deployer] {
        give(&mut test, prize, wallet.pubkey(), 1_000);
    }
    let pause = |paused| {
        update_config(
            deployer.pubkey(),
            ConfigUpdate {
                paused: Some(paused),
                ..ConfigUpdate::default()
            },
        )
    };
    let by_the_partner = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 100);
    let by_the_authority =
        Create::new(deployer.pubkey(), prize, PrizeKind::Mint, prize, 100).without_entry();

    test.send(&[pause(true)], &[&deployer]);

    assert_eq!(
        by_the_partner.refused(&mut test, &creator),
        u32::from(RaffleError::Paused)
    );
    assert_eq!(
        by_the_authority.refused(&mut test, &deployer),
        u32::from(RaffleError::Paused)
    );

    test.send(&[pause(false)], &[&deployer]);

    by_the_partner.send(&mut test, &creator);
    by_the_authority.send(&mut test, &deployer);
}

/// The pause is the first thing the program checks itself: a paused program
/// doesn't say what else its handler would refuse.
#[test]
fn the_pause_is_the_first_of_the_programs_own_checks() {
    let mut test = Test::new();
    test.init_config(raffles::state::ConfigSettings {
        paused: true,
        ..settings(0)
    });
    let deployer = test.deployer.insecure_clone();
    let stranger = test.stranger();
    // An entry can be added under a pause, and a prize allowlisted.
    let prize = listed_nft(&mut test, &deployer, stranger.pubkey());

    // A wallet outside the registry, with a prize of zero.
    let create = Create::new(stranger.pubkey(), prize, PrizeKind::Mint, prize, 0).without_entry();

    assert_eq!(
        create.refused(&mut test, &stranger),
        u32::from(RaffleError::Paused)
    );
}

/// A create with several things wrong fails at the first that is checked
/// (docs/instructions.md, section 3). Anchor reads the accounts, creates the
/// Raffle and its escrow, and checks the other accounts. Only then does the
/// program check the pause, the creator, the prize and the amount.
#[test]
fn a_create_fails_at_the_first_thing_that_is_checked() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let prize = token(&mut test, 6);
    give(&mut test, prize, creator.pubkey(), 1_000);
    allowlist(&mut test, &deployer, PrizeKind::Mint, prize);
    let unlisted = nft(&mut test);
    give(&mut test, unlisted, creator.pubkey(), 1);
    let payers = get_associated_token_address(&test.payer.pubkey(), &prize);
    let create = |nonce, amount| {
        Create::with_nonce(
            creator.pubkey(),
            nonce,
            prize,
            PrizeKind::Mint,
            prize,
            amount,
        )
    };
    // Nonce 1 is in use, and the program is paused from here on.
    create(1, 100).send(&mut test, &creator);
    test.send(
        &[update_config(
            deployer.pubkey(),
            ConfigUpdate {
                paused: Some(true),
                ..ConfigUpdate::default()
            },
        )],
        &[&deployer],
    );

    // The accounts are read before the Raffle is created: a nonce in use,
    // and a prize without an entry.
    let no_entry = Create::with_nonce(creator.pubkey(), 1, unlisted, PrizeKind::Mint, unlisted, 1);
    assert_eq!(
        no_entry.refused_at(&mut test, &creator, "prize_entry"),
        u32::from(ErrorCode::AccountNotInitialized)
    );

    // The Raffle's address is checked before it is paid for: a creator
    // without a lamport, and another nonce's address.
    let poor = Keypair::new();
    test.send(
        &[creator_add(
            deployer.pubkey(),
            poor.pubkey(),
            label("Partner Y"),
        )],
        &[&deployer],
    );
    give(&mut test, prize, poor.pubkey(), 1_000);
    let mut elsewhere = Create::with_nonce(poor.pubkey(), 1, prize, PrizeKind::Mint, prize, 100);
    elsewhere.accounts.raffle = pda::raffle(&poor.pubkey(), 2).0;
    assert_eq!(
        elsewhere.refused_at(&mut test, &poor, "raffle"),
        u32::from(ErrorCode::ConstraintSeeds)
    );

    // The Raffle is created before the other accounts are checked: a nonce
    // in use, and a token account that isn't the creator's.
    let mut in_use = create(1, 100);
    in_use.accounts.creator_token = payers;
    let failed = in_use.fail(&mut test, &creator);
    assert_eq!(failed_program(&failed), system_program::ID);
    assert_eq!(custom_error(&failed), 0);

    // The other accounts are checked before the pause: a free nonce, and the
    // same token account.
    let mut not_its_own = create(2, 100);
    not_its_own.accounts.creator_token = payers;
    assert_eq!(
        not_its_own.refused_at(&mut test, &creator, "creator_token"),
        u32::from(ErrorCode::ConstraintTokenOwner)
    );

    // And the pause before the prize is moved: more than the creator holds.
    assert_eq!(
        create(2, 5_000).refused(&mut test, &creator),
        u32::from(RaffleError::Paused)
    );
}

/// Without a config there is no authority, no pause flag and no registry.
#[test]
fn create_raffle_needs_a_config() {
    let mut test = Test::new();
    let creator = test.stranger();
    let prize = nft(&mut test);
    give(&mut test, prize, creator.pubkey(), 1);
    // No entry can be added without a config. So that the config is all
    // that is missing, the prize's entry is put where `allowlist_add` would
    // have created it.
    let (address, bump) = pda::prize_entry(PrizeKind::Mint.into(), &prize);
    let mut data = Vec::new();
    PrizeEntry::new(bump, PrizeKind::Mint, prize, NOW)
        .try_serialize(&mut data)
        .unwrap();
    let entry = Account {
        lamports: rent(&test, data.len()),
        data,
        owner: raffles::ID,
        executable: false,
        rent_epoch: 0,
    };
    test.svm.set_account(address, entry).unwrap();
    assert!(test.prize_entry(PrizeKind::Mint, &prize).is_some());

    let create = Create::new(creator.pubkey(), prize, PrizeKind::Mint, prize, 1);

    assert_eq!(
        create.refused_at(&mut test, &creator, "config"),
        u32::from(ErrorCode::AccountNotInitialized)
    );
}

/// The authority is the one that the config at its seed names. An account of
/// the program's at another address isn't read, even if it reads as a config
/// that names the creator: a stranger can't make itself the authority.
#[test]
fn create_raffle_takes_the_authority_from_the_config_at_its_seed() {
    let (mut test, deployer) = initialized();
    let stranger = test.stranger();
    let prize = listed_nft(&mut test, &deployer, stranger.pubkey());
    let forged = test.forged_config(stranger.pubkey());

    let mut create =
        Create::new(stranger.pubkey(), prize, PrizeKind::Mint, prize, 1).without_entry();
    create.accounts.config = forged;

    assert_eq!(
        create.refused_at(&mut test, &stranger, "config"),
        u32::from(ErrorCode::ConstraintSeeds)
    );
}

/// The prize's entry has to exist before the raffle, and one transaction can
/// do both: a DAO Drop allowlists its prize and creates its raffle together
/// (registries RD5). Each instruction emits its event, in order.
#[test]
fn a_prize_is_allowlisted_and_raffled_in_one_transaction() {
    let (mut test, deployer) = initialized();
    let prize = nft(&mut test);
    give(&mut test, prize, deployer.pubkey(), 1);
    let create = Create::new(deployer.pubkey(), prize, PrizeKind::Mint, prize, 1).without_entry();

    let sent = test.send(
        &[
            allowlist_add(deployer.pubkey(), PrizeKind::Mint, prize),
            create.instruction(),
        ],
        &[&deployer],
    );

    assert_eq!(create.raffle(&test), Some(create.expected()));
    let events = sent.events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        decode_event::<RaffleCreated>(&events[1].data).raffle,
        create.accounts.raffle
    );
    // The entry that admitted the prize is an entry like any other.
    assert_eq!(
        test.prize_entry(PrizeKind::Mint, &prize),
        Some(PrizeEntry::new(
            pda::prize_entry(PrizeKind::Mint.into(), &prize).1,
            PrizeKind::Mint,
            prize,
            NOW
        ))
    );
}

/// The largest create there is: an entry for the creator, a collection's
/// metadata to read, and an escrow to create. It fits one transaction with
/// room to spare, and the compute budget an instruction has by default, so a
/// creator's transaction needs no budget instruction.
#[test]
fn the_largest_create_fits_a_transaction_and_the_default_compute_budget() {
    let (mut test, deployer) = initialized();
    let creator = partner(&mut test, &deployer);
    let (collection, item) = listed_collection(&mut test, &deployer, creator.pubkey());
    let create = Create::new(creator.pubkey(), item, PrizeKind::Collection, collection, 1);
    assert!(create.accounts.creator_entry.is_some() && create.accounts.prize_metadata.is_some());

    // As a creator sends it: one instruction, and the creator pays the fee.
    let message = Message::new_with_blockhash(
        &[create.instruction()],
        Some(&creator.pubkey()),
        &test.svm.latest_blockhash(),
    );
    let bytes = wire_size(&message);
    let sent = create.send(&mut test, &creator);

    // The figures docs/instructions.md gives. What PIG-141 adds to the
    // arguments comes out of the difference.
    assert_eq!(bytes, 591);
    assert!(
        INSTRUCTIONS.contains(&format!(
            "{bytes} bytes of the {}",
            grouped(MAX_TRANSACTION_BYTES)
        )),
        "{bytes}"
    );
    // The Token program of a cluster may cost more than the one LiteSVM
    // runs, so the bar is half of the budget.
    let units = sent.meta.compute_units_consumed;
    assert!(units < 100_000, "{units}");
}

/// `1232` as the document writes it: `1,232`.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    match digits.len() {
        0..=3 => digits,
        length => format!("{},{}", &digits[..length - 3], &digits[length - 3..]),
    }
}
