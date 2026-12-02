use {
    super::create_raffle::{fund_vault, is_creator_entry, raffle_created},
    crate::{
        constants::{CONFIG_SEED, CREATOR_SEED, PRIZE_SEED, RAFFLE_SEED, VAULT_SEED},
        error::RaffleError,
        state::{Config, Creation, EscrowKind, PrizeEntry, Raffle, RaffleTerms},
    },
    anchor_lang::prelude::*,
    mpl_core::instructions::TransferV1CpiBuilder,
};

/// Metaplex Core as an account of an instruction: the program that keeps
/// every Core asset, and the only one that moves one.
#[derive(Clone)]
pub struct MplCore;

impl Id for MplCore {
    fn id() -> Pubkey {
        mpl_core::ID
    }
}

#[event_cpi]
#[derive(Accounts)]
#[instruction(nonce: u64)]
pub struct CreateCoreRaffle<'info> {
    /// Creates the raffle: `Config.authority`, or a wallet with an entry in
    /// the Creator Registry. It pays the Raffle's rent and the draw fee, and
    /// signs the prize over. A reclaimed prize, the rent and what the draw
    /// leaves of the fee return to it and to nobody else.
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
    /// The entry of the Prize Allowlist that admits the prize: its
    /// collection's, of the kind `CoreCollection`. Its seeds are its own kind
    /// and address, so the account is an entry at the address
    /// `allowlist_add` gave it.
    #[account(
        seeds = [PRIZE_SEED, &prize_entry.kind.to_le_bytes(), prize_entry.address.as_ref()],
        bump = prize_entry.bump,
    )]
    pub prize_entry: Account<'info, PrizeEntry>,
    /// The raffle, created here. A second one for the same creator and nonce
    /// fails for as long as the first exists, whatever kind of prize either
    /// has.
    #[account(
        init,
        payer = creator,
        space = Raffle::SPACE,
        seeds = [RAFFLE_SEED, creator.key().as_ref(), &nonce.to_le_bytes()],
        bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The raffle's draw-fee vault: a system account without data, which the
    /// creator funds here and the draw pays the VRF provider from.
    #[account(mut, seeds = [VAULT_SEED, raffle.key().as_ref()], bump)]
    pub vault: SystemAccount<'info>,
    /// The prize: a Core asset. The Raffle owns it from here on.
    /// CHECK: Read as an asset of mpl-core's, which then moves it or fails.
    #[account(mut)]
    pub prize_asset: UncheckedAccount<'info>,
    /// The asset's collection: the account at the address `prize_entry`
    /// names.
    /// CHECK: At the entry's address, and read only as a collection of mpl-core's.
    #[account(address = prize_entry.address)]
    pub prize_collection: UncheckedAccount<'info>,
    pub mpl_core_program: Program<'info, MplCore>,
    pub system_program: Program<'info, System>,
}

/// `create_raffle` for a prize that has no mint: a Metaplex Core asset (spec
/// D22). Blocked while the program is paused, like it.
///
/// What a create decides about its raffle is the same here, and done by the
/// same code: who may create, the terms, the copy of `Config`, the draw fee
/// and the event. The prize differs, and how the Raffle holds it.
///
/// The prize is an asset of the Core collection that the entry names. A Core
/// asset has no token account, so the escrow is the Raffle itself: mpl-core
/// makes the Raffle PDA the asset's owner (prize escrow §4). Nothing is
/// created for the prize, and its amount is always one.
///
/// Only the program signs for a Raffle. So nothing but an instruction of the
/// program's moves the asset from here on, and none exists yet: `claim_prize`
/// and `reclaim_prize` are PIG-82. `PrizeEntry::admits_asset` refuses an
/// asset that someone else could still move, burn or freeze while the Raffle
/// owns it (spec E-C10).
///
/// The raffle is created by the accounts' constraints, before any check
/// here. Whatever fails, the whole instruction fails with it: a raffle exists
/// only with its prize in escrow and its draw paid for (spec E-C4, E-C9).
pub fn handle_create_core_raffle(
    ctx: Context<CreateCoreRaffle>,
    nonce: u64,
    terms: RaffleTerms,
) -> Result<()> {
    let config = &ctx.accounts.config;
    config.require_not_paused()?;

    let creator = ctx.accounts.creator.key();
    // Whoever is the authority now, as in `create_raffle`.
    let created_by_authority = creator == config.authority;
    require!(
        created_by_authority || is_creator_entry(ctx.accounts.creator_entry.as_ref()),
        RaffleError::CreatorNotApproved
    );

    let entry = &ctx.accounts.prize_entry;
    let (asset, collection) = (&ctx.accounts.prize_asset, &ctx.accounts.prize_collection);
    entry.admits_asset(
        (asset.owner, &asset.try_borrow_data()?),
        (collection.owner, &collection.try_borrow_data()?),
    )?;

    // The settings as they are now. The terms are checked against this copy,
    // and the raffle keeps it.
    let settings = config.settings();
    let start_ts = Clock::get()?.unix_timestamp;
    terms.validate(&settings, start_ts)?;

    let draw_fee_lamports = Raffle::draw_fee(&Rent::get()?);
    ctx.accounts.raffle.set_inner(Raffle::new(
        Creation {
            bump: ctx.bumps.raffle,
            vault_bump: ctx.bumps.vault,
            creator,
            nonce,
            escrow_kind: EscrowKind::Core,
            // The asset's address stands where a token prize has its mint.
            prize_mint: asset.key(),
            // An asset is one of a kind.
            prize_amount: 1,
            start_ts,
            draw_fee_lamports,
        },
        &settings,
        &terms,
    ));

    // mpl-core makes the Raffle the asset's owner, or fails: the creator has
    // to be the one that may move the asset, and the asset free to move. A
    // frozen one isn't, and nor is one whose royalties refuse this program.
    // The collection is the asset's own, which `admits_asset` has checked.
    TransferV1CpiBuilder::new(&ctx.accounts.mpl_core_program)
        .asset(asset)
        .collection(Some(collection))
        .payer(&ctx.accounts.creator)
        .authority(Some(&ctx.accounts.creator))
        .new_owner(&ctx.accounts.raffle.to_account_info())
        .system_program(Some(&ctx.accounts.system_program))
        .invoke()?;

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
