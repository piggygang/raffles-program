use {
    crate::{
        constants::RAFFLE_SEED,
        events::PrizeClaimed,
        state::{EscrowKind, Raffle},
    },
    anchor_lang::prelude::*,
    anchor_spl::{
        associated_token::AssociatedToken,
        token::{self, Mint, SyncNative, Token, TokenAccount, TransferChecked},
    },
};

#[event_cpi]
#[derive(Accounts)]
pub struct ClaimPrize<'info> {
    /// The raffle's winner, which claims its prize. It pays the rent of its
    /// token account for the prize where it has none.
    #[account(mut)]
    pub winner: Signer<'info>,
    /// The raffle whose prize is claimed. Its seeds are its own creator and
    /// nonce, so the account is a raffle at the address its create gave it.
    #[account(
        mut,
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The prize: the mint the raffle names.
    #[account(address = raffle.prize_mint)]
    pub prize_mint: Account<'info, Mint>,
    /// The escrow: the Raffle's associated token account for the prize.
    #[account(
        mut,
        associated_token::mint = prize_mint,
        associated_token::authority = raffle,
    )]
    pub escrow: Account<'info, TokenAccount>,
    /// The winner's associated token account for the prize, where the prize
    /// goes, and nowhere else. Created here, unless it exists.
    #[account(
        init_if_needed,
        payer = winner,
        associated_token::mint = prize_mint,
        associated_token::authority = winner,
    )]
    pub winner_token: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

/// Open while the program is paused: funds-out is never gated (spec §10,
/// D13).
///
/// The winner of a raffle that is Drawn claims its prize, a token, within the
/// claim window: `CLAIM_WINDOW_SECS` after the draw (spec D5, E-S1). The
/// raffle is Settled, and its prize out of escrow. `Raffle::claim_prize`
/// checks the escrow, the state, the winner and the window.
///
/// The prize goes to the winner's associated token account and to no other
/// account (spec E-S5): the winner moves it on from there, if it wants it
/// elsewhere. The winner pays that account's rent where it has none, and the
/// rent stays its own: the account is the winner's, with the prize in it.
///
/// Everything in the escrow goes: the prize, and what anyone else sent to the
/// escrow on top, lamports sent to a wrapped SOL escrow included. The escrow
/// stays, empty, for `close_raffle`.
///
/// Anchor creates the winner's token account before any check here. Whatever
/// fails, the whole instruction fails with it, and nothing is left behind.
pub fn handle_claim_prize(ctx: Context<ClaimPrize>) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    let raffle_key = accounts.raffle.key();
    accounts.raffle.claim_prize(
        EscrowKind::Token,
        &accounts.winner.key(),
        Clock::get()?.unix_timestamp,
    )?;

    let amount = pay_out_tokens(
        &accounts.raffle,
        &accounts.token_program,
        &mut accounts.escrow,
        &accounts.prize_mint,
        &accounts.winner_token,
    )?;

    let raffle = &accounts.raffle;
    let claimed = PrizeClaimed {
        raffle: raffle_key,
        winner: raffle.winner,
        prize_mint: raffle.prize_mint,
        amount,
    };
    emit_cpi!(claimed);
    Ok(())
}

// What `claim_prize` shares with `reclaim_prize`, which moves the same
// escrow's prize to the creator: the payout, and the Raffle's signature for
// it.

/// Moves everything that `escrow` holds to `to`, signed for as the Raffle:
/// the prize, and whatever anyone sent the escrow on top. The amount, in base
/// units.
///
/// A wrapped SOL escrow is synced first. Its tokens are the lamports it holds
/// on top of its rent, and lamports that someone sent it past the Token
/// program count only once the Token program syncs them: anyone can, and the
/// payout does, so that they leave with the prize and don't stay behind.
///
/// Only the program signs for a Raffle, with its seeds and the bump its
/// create found, so nothing but the claim and the reclaim moves what the
/// escrow holds. The Token program checks the rest: the escrow and `to` are
/// of `mint`, and neither is frozen.
pub(super) fn pay_out_tokens<'info>(
    raffle: &Account<'info, Raffle>,
    token_program: &Program<'info, Token>,
    escrow: &mut Account<'info, TokenAccount>,
    mint: &Account<'info, Mint>,
    to: &Account<'info, TokenAccount>,
) -> Result<u64> {
    if escrow.is_native() {
        token::sync_native(CpiContext::new(
            token_program.key(),
            SyncNative {
                account: escrow.to_account_info(),
            },
        ))?;
        escrow.reload()?;
    }
    let amount = escrow.amount;
    let nonce = raffle.nonce.to_le_bytes();
    let seeds: &[&[u8]] = &[RAFFLE_SEED, raffle.creator.as_ref(), &nonce, &[raffle.bump]];
    token::transfer_checked(
        CpiContext::new_with_signer(
            token_program.key(),
            TransferChecked {
                from: escrow.to_account_info(),
                mint: mint.to_account_info(),
                to: to.to_account_info(),
                authority: raffle.to_account_info(),
            },
            &[seeds],
        ),
        amount,
        mint.decimals,
    )?;
    Ok(amount)
}
