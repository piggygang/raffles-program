use {
    crate::{
        constants::{RAFFLE_SEED, VAULT_SEED},
        events::RaffleClosed,
        state::{EscrowKind, Raffle},
    },
    anchor_lang::{
        prelude::*,
        system_program::{self, Transfer},
    },
    anchor_spl::token::{self, Burn, CloseAccount, Mint, Token, TokenAccount},
};

#[event_cpi]
#[derive(Accounts)]
pub struct CloseRaffle<'info> {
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
    /// The prize: the mint the raffle names. What the escrow still holds of
    /// it is burned.
    #[account(mut, address = raffle.prize_mint)]
    pub prize_mint: Account<'info, Mint>,
    /// The escrow: the Raffle's associated token account for the prize,
    /// closed here.
    #[account(
        mut,
        associated_token::mint = prize_mint,
        associated_token::authority = raffle,
    )]
    pub escrow: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

/// Open to anyone, also while the program is paused: rent refunds are never
/// gated (spec §10, D13). No account signs, and whoever sends it pays its
/// transaction's fee and nothing else. The crank closes every raffle that is
/// over, once it has closed the raffle's entry accounts (prize escrow §2).
///
/// It closes a raffle whose prize is a token, with its escrow and its vault,
/// and pays every lamport the three hold to the raffle's creator, and to no
/// other account (spec §9, E-S9): their rent, what the draw left of the fee,
/// and what anyone sent them. `Raffle::close_raffle` checks that the raffle
/// is over, Settled or Cancelled, with its prize out and every entry account
/// closed.
///
/// The claim and the reclaim leave the escrow empty, and anyone can send it
/// tokens after that. The Token program closes no token account that holds
/// some, so what the escrow holds is burned first, signed for as the Raffle:
/// otherwise one base unit would hold the close back for good. A wrapped SOL
/// escrow's tokens are lamports, which its close pays to the creator with its
/// rent, and nothing is burned.
///
/// The Raffle is closed whole, before the event, as Anchor's `close` closes
/// an account: every lamport to the creator, the data cleared, and the system
/// program its owner. Its address is free again, for a raffle of the same
/// creator and nonce.
pub fn handle_close_raffle(ctx: Context<CloseRaffle>) -> Result<()> {
    let accounts = &*ctx.accounts;
    let raffle_key = accounts.raffle.key();
    let raffle = &accounts.raffle;
    raffle.close_raffle(EscrowKind::Token)?;

    let nonce = raffle.nonce.to_le_bytes();
    let seeds: &[&[u8]] = &[RAFFLE_SEED, raffle.creator.as_ref(), &nonce, &[raffle.bump]];
    let escrow = &accounts.escrow;
    if !escrow.is_native() && escrow.amount > 0 {
        token::burn(
            CpiContext::new_with_signer(
                accounts.token_program.key(),
                Burn {
                    mint: accounts.prize_mint.to_account_info(),
                    from: escrow.to_account_info(),
                    authority: raffle.to_account_info(),
                },
                &[seeds],
            ),
            escrow.amount,
        )?;
    }
    token::close_account(CpiContext::new_with_signer(
        accounts.token_program.key(),
        CloseAccount {
            account: escrow.to_account_info(),
            destination: accounts.creator.to_account_info(),
            authority: raffle.to_account_info(),
        },
        &[seeds],
    ))?;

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

// What `close_raffle` shares with `close_core_raffle`, which closes a raffle
// of the other escrow: the vault, the Raffle, and where their lamports go.

/// Pays everything that the raffle's vault holds to `creator`, signed for as
/// the vault, then closes the Raffle whole, its lamports to `creator` too.
///
/// The vault holds what the draw left of the fee: the rent that answered
/// requests returned, and what anyone sent it. All of it goes, and the vault
/// is gone with the transaction. A vault that holds nothing, which paid its
/// last lamport to a request, has nothing to pay.
///
/// An answer that the VRF provider gives after the close returns its rent to
/// the vault's address, which nothing empties then (docs/instructions.md,
/// section 8).
pub(super) fn close_vault_and_raffle<'info>(
    raffle: &Account<'info, Raffle>,
    vault: &SystemAccount<'info>,
    creator: &UncheckedAccount<'info>,
    system: &Program<'info, System>,
) -> Result<()> {
    let lamports = vault.lamports();
    if lamports > 0 {
        let raffle_key = raffle.key();
        let seeds: &[&[u8]] = &[VAULT_SEED, raffle_key.as_ref(), &[raffle.vault_bump]];
        system_program::transfer(
            CpiContext::new_with_signer(
                system.key(),
                Transfer {
                    from: vault.to_account_info(),
                    to: creator.to_account_info(),
                },
                &[seeds],
            ),
            lamports,
        )?;
    }
    // Closed here and not by a `close` constraint, which Anchor runs once the
    // handler has returned: the event has to come after the last change.
    raffle.close(creator.to_account_info())
}
