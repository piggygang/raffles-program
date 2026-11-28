use {
    crate::{
        constants::{CONFIG_SEED, PRIZE_SEED},
        error::RaffleError,
        events::PrizeDelisted,
        state::{Config, PrizeEntry},
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
#[instruction(kind: u8, address: Pubkey)]
pub struct AllowlistRemove<'info> {
    /// `Config.authority`. It takes the entry's rent, whoever paid it.
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = authority @ RaffleError::Unauthorized,
    )]
    pub config: Account<'info, Config>,
    /// The entry for `kind` and `address`, closed here. The seeds tie it to
    /// both, spelled as in `allowlist_add`.
    #[account(
        mut,
        seeds = [PRIZE_SEED, &kind.to_le_bytes(), address.as_ref()],
        bump = prize_entry.bump,
    )]
    pub prize_entry: Account<'info, PrizeEntry>,
}

/// Open under a pause, like every instruction of the authority (spec §10).
///
/// It takes neither the mint nor the collection, so an entry can go whatever
/// became of what it admitted. It reads no raffle and writes none: a raffle
/// keeps no reference to the entry that admitted its prize, so the ones that
/// hold such a prize run on (spec E-C7).
pub fn handle_allowlist_remove(
    ctx: Context<AllowlistRemove>,
    kind: u8,
    address: Pubkey,
) -> Result<()> {
    // Closed here and not by a `close` constraint, which Anchor runs once the
    // handler has returned: the event has to come after the last change.
    ctx.accounts
        .prize_entry
        .close(ctx.accounts.authority.to_account_info())?;

    emit_cpi!(PrizeDelisted { kind, address });
    Ok(())
}
