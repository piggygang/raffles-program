use {
    super::close_raffle::close_vault_and_raffle,
    crate::{
        constants::{RAFFLE_SEED, VAULT_SEED},
        events::RaffleClosed,
        state::{EscrowKind, Raffle},
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
pub struct CloseCoreRaffle<'info> {
    /// The raffle to close, closed here. Its seeds are its own creator and
    /// nonce, so the account is a raffle at the address its create gave it.
    #[account(
        mut,
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The raffle's creator, where every lamport of the close goes.
    /// CHECK: The raffle's own `creator`, which only receives lamports.
    #[account(mut, address = raffle.creator)]
    pub creator: UncheckedAccount<'info>,
    /// The raffle's draw-fee vault, emptied here.
    #[account(mut, seeds = [VAULT_SEED, raffle.key().as_ref()], bump = raffle.vault_bump)]
    pub vault: SystemAccount<'info>,
    pub system_program: Program<'info, System>,
}

/// `close_raffle` for a raffle whose prize is a Metaplex Core asset (spec
/// D22). Open to anyone, also while the program is paused, like it.
///
/// A Core asset has no escrow account: the Raffle owned it. So the close
/// closes the Raffle and its vault, and pays every lamport the two hold to
/// the raffle's creator, and to no other account. `Raffle::close_raffle`
/// checks it all, as for a token: that the raffle is over, with its prize out
/// and every entry account closed.
///
/// The prize has to be out, which matters most here. Only the Raffle signs
/// the asset out, so a Raffle closed while it owned the asset would lose it
/// for good (prize escrow §6). Another asset that the Raffle owns, which
/// anyone could have sent it, stays at the Raffle's address, as it did before
/// the close: the program signs the prize out and nothing else.
pub fn handle_close_core_raffle(ctx: Context<CloseCoreRaffle>) -> Result<()> {
    let accounts = &*ctx.accounts;
    let raffle_key = accounts.raffle.key();
    let raffle = &accounts.raffle;
    raffle.close_raffle(EscrowKind::Core)?;

    let creator = raffle.creator;
    close_vault_and_raffle(
        raffle,
        &accounts.vault,
        &accounts.creator,
        &accounts.system_program,
    )?;

    emit_cpi!(RaffleClosed {
        raffle: raffle_key,
        creator,
    });
    Ok(())
}
