use {
    crate::{
        constants::{CONFIG_SEED, CREATOR_SEED, PRIZE_SEED, RAFFLE_SEED, VAULT_SEED},
        error::RaffleError,
        events::RaffleCreated,
        state::{
            Config, Creation, CreatorEntry, EscrowKind, PrizeEntry, PrizeKind, Raffle, RaffleTerms,
        },
    },
    anchor_lang::{
        prelude::*,
        system_program::{self, Transfer},
    },
    anchor_spl::{
        associated_token::AssociatedToken,
        metadata::mpl_token_metadata::{self, accounts::Metadata, types::Collection},
        token::{self, Mint, Token, TokenAccount, TransferChecked},
    },
};

#[event_cpi]
#[derive(Accounts)]
#[instruction(nonce: u64)]
pub struct CreateRaffle<'info> {
    /// Creates the raffle: `Config.authority`, or a wallet with an entry in
    /// the Creator Registry. It pays the Raffle's rent, the escrow's and the
    /// draw fee, and signs the prize over. A reclaimed prize, the rent and
    /// what the draw leaves of the fee return to it and to nobody else.
    #[account(mut)]
    pub creator: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// The creator's entry in the Creator Registry, which the authority
    /// doesn't need. The seeds tie the address to the creator, so another
    /// wallet's entry admits nobody.
    /// CHECK: At the creator's entry address, and read only as an entry of the program's.
    #[account(seeds = [CREATOR_SEED, creator.key().as_ref()], bump)]
    pub creator_entry: Option<UncheckedAccount<'info>>,
    /// The entry of the Prize Allowlist that admits the prize: the mint's
    /// own, or its collection's. Its seeds are its own kind and address, so
    /// the account is an entry at the address `allowlist_add` gave it.
    #[account(
        seeds = [PRIZE_SEED, &prize_entry.kind.to_le_bytes(), prize_entry.address.as_ref()],
        bump = prize_entry.bump,
    )]
    pub prize_entry: Account<'info, PrizeEntry>,
    /// The raffle, created here. A second one for the same creator and nonce
    /// fails for as long as the first exists.
    #[account(
        init,
        payer = creator,
        space = Raffle::SPACE,
        seeds = [RAFFLE_SEED, creator.key().as_ref(), &nonce.to_le_bytes()],
        bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The raffle's draw-fee vault: a system account without data, which the
    /// creator funds here and the draw pays the VRF provider from. Its
    /// address is known before the raffle exists, so anyone can have sent
    /// lamports to it already.
    #[account(mut, seeds = [VAULT_SEED, raffle.key().as_ref()], bump)]
    pub vault: SystemAccount<'info>,
    /// The prize: a mint of the classic Token program.
    pub prize_mint: Account<'info, Mint>,
    /// Token Metadata's account for `prize_mint`, which says what collection
    /// the prize is of. Only a `Collection` entry needs it.
    /// CHECK: At the mint's metadata address, and read only as Token Metadata's.
    #[account(
        seeds = [Metadata::PREFIX, mpl_token_metadata::ID.as_ref(), prize_mint.key().as_ref()],
        seeds::program = mpl_token_metadata::ID,
        bump,
    )]
    pub prize_metadata: Option<UncheckedAccount<'info>>,
    /// The creator's token account that the prize comes from.
    #[account(mut, token::mint = prize_mint, token::authority = creator)]
    pub creator_token: Account<'info, TokenAccount>,
    /// The escrow: the Raffle's associated token account for `prize_mint`.
    /// The Raffle's address is known before the raffle exists, so anyone can
    /// have created the escrow already, and sent tokens to it.
    #[account(
        init_if_needed,
        payer = creator,
        associated_token::mint = prize_mint,
        associated_token::authority = raffle,
    )]
    pub escrow: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

/// Blocked while the program is paused (spec §10).
///
/// The two registries are read here and nowhere else, and the raffle keeps no
/// reference to either entry. So removing a creator or delisting a prize
/// gates the next create, and never touches a raffle that exists (spec E-C6,
/// E-C7). The authority needs no `CreatorEntry`, and gets no way around the
/// allowlist (registries RD4, RD5).
///
/// Both optional accounts can always be passed. Each is read only when the
/// create depends on it: the creator's entry unless the creator is the
/// authority, and the prize's metadata under a `Collection` entry.
///
/// The raffle keeps `Config`'s rules, bonus and duration bounds as they are
/// now, and the cap its creator set under `Config`'s. It is checked against
/// that copy, and nothing reads those from `Config` for it again (spec D14).
///
/// The raffle and its escrow are created by the accounts' constraints, before
/// any check here. Whatever fails, the whole instruction fails with it: a
/// raffle exists only with its prize in escrow and its draw paid for (spec
/// E-C4, E-C9).
pub fn handle_create_raffle(
    ctx: Context<CreateRaffle>,
    nonce: u64,
    prize_amount: u64,
    terms: RaffleTerms,
) -> Result<()> {
    let config = &ctx.accounts.config;
    config.require_not_paused()?;

    let creator = ctx.accounts.creator.key();
    // Whoever is the authority now: it can have moved since the config was
    // made, and takes this with it.
    let created_by_authority = creator == config.authority;
    require!(
        created_by_authority || is_creator_entry(ctx.accounts.creator_entry.as_ref()),
        RaffleError::CreatorNotApproved
    );

    let entry = &ctx.accounts.prize_entry;
    let mint = &ctx.accounts.prize_mint;
    let collection = match entry.kind()? {
        PrizeKind::Collection => collection_of(ctx.accounts.prize_metadata.as_ref(), &mint.key())?,
        // The other kinds don't ask what collection the token is of.
        PrizeKind::Mint | PrizeKind::CoreCollection => None,
    };
    entry.admits_token(&mint.key(), mint.decimals, mint.supply, collection.as_ref())?;

    require!(prize_amount > 0, RaffleError::InvalidPrizeAmount);

    // The settings as they are now. The terms are checked against this copy,
    // and the raffle keeps it.
    let settings = config.settings();
    let start_ts = Clock::get()?.unix_timestamp;
    terms.validate(&settings, start_ts)?;

    // No argument sets the fee, so no raffle exists that paid less for its
    // draw than this (spec E-C9).
    let draw_fee_lamports = Raffle::draw_fee(&Rent::get()?);
    ctx.accounts.raffle.set_inner(Raffle::new(
        Creation {
            bump: ctx.bumps.raffle,
            vault_bump: ctx.bumps.vault,
            creator,
            nonce,
            escrow_kind: EscrowKind::Token,
            prize_mint: mint.key(),
            prize_amount,
            start_ts,
            draw_fee_lamports,
        },
        &settings,
        &terms,
    ));

    // The source is the creator's and the escrow the Raffle's, so the two
    // are never one account, and the transfer moves `prize_amount` or fails.
    token::transfer_checked(
        CpiContext::new(
            ctx.accounts.token_program.key(),
            TransferChecked {
                from: ctx.accounts.creator_token.to_account_info(),
                mint: mint.to_account_info(),
                to: ctx.accounts.escrow.to_account_info(),
                authority: ctx.accounts.creator.to_account_info(),
            },
        ),
        prize_amount,
        mint.decimals,
    )?;

    fund_vault(
        &ctx.accounts.system_program,
        &ctx.accounts.creator,
        &ctx.accounts.vault,
        draw_fee_lamports,
    )?;

    let raffle = &ctx.accounts.raffle;
    emit_cpi!(raffle_created(
        raffle.key(),
        raffle,
        created_by_authority,
        entry,
        terms.description,
    ));
    Ok(())
}

// What `create_raffle` shares with `create_core_raffle`, which creates the
// same raffle around a prize of another kind: how the draw is paid for, the
// event, and who may create.

/// Moves the draw fee from the creator into the raffle's vault.
///
/// The vault is an address of the system program's, with or without lamports
/// that someone sent there: a transfer is all that makes it the raffle's
/// vault. The whole fee moves, whatever the vault held before, so the Raffle
/// records what its creator paid.
pub(super) fn fund_vault<'info>(
    system: &Program<'info, System>,
    creator: &Signer<'info>,
    vault: &SystemAccount<'info>,
    draw_fee_lamports: u64,
) -> Result<()> {
    system_program::transfer(
        CpiContext::new(
            system.key(),
            Transfer {
                from: creator.to_account_info(),
                to: vault.to_account_info(),
            },
        ),
        draw_fee_lamports,
    )
}

/// The event of the create that wrote `raffle`, the Raffle at `address`.
///
/// A field named like one of the Raffle's holds what the account holds now.
/// The others say why the create was let through: whether the creator is the
/// authority, and which `entry` admitted the prize. `description` is the
/// create's own argument, which no account keeps.
pub(super) fn raffle_created(
    address: Pubkey,
    raffle: &Raffle,
    created_by_authority: bool,
    entry: &PrizeEntry,
    description: String,
) -> RaffleCreated {
    RaffleCreated {
        raffle: address,
        creator: raffle.creator,
        nonce: raffle.nonce,
        created_by_authority,
        escrow_kind: raffle.escrow_kind,
        prize_mint: raffle.prize_mint,
        prize_amount: raffle.prize_amount,
        allowlist_kind: entry.kind,
        allowlist_address: entry.address,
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
        description,
    }
}

/// Whether the creator is in the Creator Registry: its entry exists.
///
/// `entry` is the account at the creator's entry address, which the accounts'
/// seeds have checked. `creator_add` creates a `CreatorEntry` there and
/// `creator_remove` closes it, so the wallet is in the registry exactly while
/// the program owns an account there that reads as one. An address with
/// nothing at it isn't an entry, and nor are lamports that someone sent
/// there.
///
/// The account isn't typed in the accounts struct, where a missing entry
/// would fail in Anchor before this runs. A client can then always pass the
/// address, as one that follows the IDL does: the authority's too, which has
/// no entry, and every wallet that isn't approved gets the same error.
pub(super) fn is_creator_entry(entry: Option<&UncheckedAccount>) -> bool {
    entry.is_some_and(|entry| {
        *entry.owner == crate::ID
            && entry
                .try_borrow_data()
                .is_ok_and(|data| CreatorEntry::try_deserialize(&mut &data[..]).is_ok())
    })
}

/// The collection that the Token Metadata of the prize, `mint`, names, with
/// the flag that says the prize is verified as part of it. `None` when it
/// names none: the mint has no metadata, or the metadata no collection.
///
/// `metadata` is the account at the mint's metadata address, which the
/// accounts' seeds have checked. Token Metadata creates a mint's metadata
/// there and nowhere else, and writes the mint into it. So the account is
/// this mint's metadata when Token Metadata owns it and it names the mint,
/// and each of the three is checked. Anything else at that address, lamports
/// that someone sent for one, is no metadata.
fn collection_of(metadata: Option<&UncheckedAccount>, mint: &Pubkey) -> Result<Option<Collection>> {
    // A `Collection` entry can't be checked without it. An instruction that
    // leaves it out is malformed, like one with an account at the wrong
    // address, and gets Anchor's error for a missing account.
    let metadata = metadata.ok_or_else(|| {
        Error::from(ErrorCode::ConstraintAccountIsNone).with_account_name("prize_metadata")
    })?;
    if *metadata.owner != mpl_token_metadata::ID {
        return Ok(None);
    }
    // Token Metadata keeps a burned NFT's metadata account as a single byte.
    // It reads as no metadata, and so as no collection.
    let metadata = Metadata::safe_deserialize(&metadata.try_borrow_data()?).ok();
    Ok(metadata
        .filter(|metadata| metadata.mint == *mint)
        .and_then(|metadata| metadata.collection))
}
