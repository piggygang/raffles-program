use {
    crate::{
        constants::{CONFIG_SEED, CREATOR_SEED},
        error::RaffleError,
        events::CreatorRemoved,
        state::{Config, CreatorEntry},
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
#[instruction(wallet: Pubkey)]
pub struct CreatorRemove<'info> {
    /// `Config.authority`. It takes the entry's rent, whoever paid it.
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = authority @ RaffleError::Unauthorized,
    )]
    pub config: Account<'info, Config>,
    /// The wallet's entry, closed here. The seeds tie it to `wallet`.
    #[account(
        mut,
        seeds = [CREATOR_SEED, wallet.as_ref()],
        bump = creator_entry.bump,
    )]
    pub creator_entry: Account<'info, CreatorEntry>,
}

/// Open under a pause, like every instruction of the authority (spec §10).
///
/// It reads no raffle and writes none: a raffle keeps no reference to its
/// creator's entry, so the ones this wallet created run on (spec E-C6).
pub fn handle_creator_remove(ctx: Context<CreatorRemove>, wallet: Pubkey) -> Result<()> {
    // Closed here and not by a `close` constraint, which Anchor runs once the
    // handler has returned: the event has to come after the last change.
    ctx.accounts
        .creator_entry
        .close(ctx.accounts.authority.to_account_info())?;

    emit_cpi!(CreatorRemoved { wallet });
    Ok(())
}
