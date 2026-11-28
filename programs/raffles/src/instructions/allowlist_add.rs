use {
    crate::{
        constants::{CONFIG_SEED, PRIZE_SEED},
        error::RaffleError,
        events::PrizeAllowlisted,
        state::{Config, PrizeEntry, PrizeKind},
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
#[instruction(kind: u8, address: Pubkey)]
pub struct AllowlistAdd<'info> {
    /// `Config.authority`. It pays the entry's rent, which `allowlist_remove`
    /// returns to whoever is the authority then.
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = authority @ RaffleError::Unauthorized,
    )]
    pub config: Account<'info, Config>,
    /// The entry for `kind` and `address`, created here: adding one that
    /// exists fails.
    // `&[kind]` is the same seed. Anchor can't write that spelling into the
    // IDL, and would leave the address out of it: the clients derive the
    // entry from what the IDL says.
    #[account(
        init,
        payer = authority,
        space = PrizeEntry::SPACE,
        seeds = [PRIZE_SEED, &kind.to_le_bytes(), address.as_ref()],
        bump,
    )]
    pub prize_entry: Account<'info, PrizeEntry>,
    /// The account at `address`: the mint or the Core collection that the
    /// entry admits.
    /// CHECK: The handler checks its owner and its data against `kind`.
    #[account(address = address)]
    pub prize: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

/// Open under a pause, like every instruction of the authority (spec §10).
///
/// The check of `prize` catches a pasted wallet, a token account or a
/// Token-2022 mint. Whether the collection or the token is one to give away
/// is for the authority to judge (registries §7c).
///
/// Anchor creates the entry before it checks the signer against `Config`, so
/// a stranger's call pays for an account first. The whole transaction fails,
/// and nothing of it stays.
pub fn handle_allowlist_add(ctx: Context<AllowlistAdd>, kind: u8, address: Pubkey) -> Result<()> {
    let prize_kind = PrizeKind::try_from(kind)?;
    let prize = &ctx.accounts.prize;
    require!(
        prize_kind.fits(prize.owner, &prize.try_borrow_data()?),
        RaffleError::InvalidPrizeAddress
    );

    let added_at = Clock::get()?.unix_timestamp;
    ctx.accounts.prize_entry.set_inner(PrizeEntry::new(
        ctx.bumps.prize_entry,
        prize_kind,
        address,
        added_at,
    ));

    emit_cpi!(PrizeAllowlisted { kind, address });
    Ok(())
}
