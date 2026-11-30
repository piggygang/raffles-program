use {
    crate::{
        constants::{CONFIG_SEED, CREATOR_SEED},
        error::RaffleError,
        events::CreatorAdded,
        state::{Config, CreatorEntry},
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
#[instruction(wallet: Pubkey)]
pub struct CreatorAdd<'info> {
    /// `Config.authority`. It pays the entry's rent, which `creator_remove`
    /// returns to whoever is the authority then.
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = authority @ RaffleError::Unauthorized,
    )]
    pub config: Account<'info, Config>,
    /// The wallet's entry, created here: adding a wallet that has one fails.
    #[account(
        init,
        payer = authority,
        space = CreatorEntry::SPACE,
        seeds = [CREATOR_SEED, wallet.as_ref()],
        bump,
    )]
    pub creator_entry: Account<'info, CreatorEntry>,
    pub system_program: Program<'info, System>,
}

/// Open under a pause, like every instruction of the authority (spec §10).
///
/// Anchor creates the entry before it checks the signer against `Config`, so
/// a stranger's call pays for an account first. The whole transaction fails,
/// and nothing of it stays.
pub fn handle_creator_add(
    ctx: Context<CreatorAdd>,
    wallet: Pubkey,
    label: [u8; CreatorEntry::LABEL_LEN],
) -> Result<()> {
    CreatorEntry::validate(&wallet, &label)?;

    let added_at = Clock::get()?.unix_timestamp;
    ctx.accounts.creator_entry.set_inner(CreatorEntry::new(
        ctx.bumps.creator_entry,
        wallet,
        label,
        added_at,
    ));

    emit_cpi!(CreatorAdded { wallet, label });
    Ok(())
}
