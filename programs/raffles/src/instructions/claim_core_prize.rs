use {
    super::create_core_raffle::MplCore,
    crate::{
        constants::RAFFLE_SEED,
        events::PrizeClaimed,
        state::{EscrowKind, Raffle},
    },
    anchor_lang::prelude::*,
    mpl_core::instructions::TransferV1CpiBuilder,
};

#[event_cpi]
#[derive(Accounts)]
pub struct ClaimCorePrize<'info> {
    /// The raffle's winner, which claims its prize and comes to own it. It
    /// signs mpl-core's transfer as its payer.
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
    /// The prize: the Core asset that the raffle names, which the Raffle
    /// owns.
    /// CHECK: The raffle's own `prize_mint`, which mpl-core then moves or fails.
    #[account(mut, address = raffle.prize_mint)]
    pub prize_asset: UncheckedAccount<'info>,
    /// The collection that the asset names now, if it names one.
    /// CHECK: mpl-core checks it against the asset.
    pub prize_collection: Option<UncheckedAccount<'info>>,
    pub mpl_core_program: Program<'info, MplCore>,
    pub system_program: Program<'info, System>,
}

/// `claim_prize` for a prize that is a Metaplex Core asset (spec D22). Open
/// while the program is paused, like it.
///
/// The winner of a raffle that is Drawn claims its prize within the claim
/// window, and the raffle is Settled with its prize out. `Raffle::claim_prize`
/// checks it all, as for a token. The winner comes to own the asset: mpl-core
/// makes it the asset's owner, and nobody else (spec E-S5).
///
/// The collection is the one that the asset names when the claim runs, or
/// none. Its update authority can have moved the asset since the create, and
/// mpl-core checks it (prize escrow §4). Any accounts after the instruction's
/// own go to mpl-core with its transfer: an oracle that the update authority
/// put on the asset, or on its collection, has its say there only with its
/// account (`pay_out_asset`).
pub fn handle_claim_core_prize<'info>(ctx: Context<'info, ClaimCorePrize<'info>>) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    let raffle_key = accounts.raffle.key();
    accounts.raffle.claim_prize(
        EscrowKind::Core,
        &accounts.winner.key(),
        Clock::get()?.unix_timestamp,
    )?;

    pay_out_asset(
        &accounts.raffle,
        AssetTransfer {
            mpl_core_program: &accounts.mpl_core_program,
            asset: &accounts.prize_asset,
            collection: accounts.prize_collection.as_ref(),
            payer: &accounts.winner,
            system_program: &accounts.system_program,
        },
        &accounts.winner,
        ctx.remaining_accounts,
    )?;

    let raffle = &accounts.raffle;
    let claimed = PrizeClaimed {
        raffle: raffle_key,
        winner: raffle.winner,
        prize_mint: raffle.prize_mint,
        // An asset is one of a kind.
        amount: 1,
    };
    emit_cpi!(claimed);
    Ok(())
}

// What `claim_core_prize` shares with `reclaim_core_prize`, which moves the
// same asset to the creator: the transfer, and the Raffle's signature for it.

/// The accounts of mpl-core's transfer of a Core prize, besides the Raffle
/// and the asset's new owner.
pub(super) struct AssetTransfer<'a, 'info> {
    pub mpl_core_program: &'a Program<'info, MplCore>,
    /// The prize, at the raffle's `prize_mint`.
    pub asset: &'a UncheckedAccount<'info>,
    /// The collection that the asset names, if it names one.
    pub collection: Option<&'a UncheckedAccount<'info>>,
    /// Signs mpl-core's transfer as its payer: the instruction's signer.
    pub payer: &'a Signer<'info>,
    pub system_program: &'a Program<'info, System>,
}

/// Has mpl-core make `new_owner` the owner of the raffle's asset, signed for
/// as the Raffle, which owns it.
///
/// Only the program signs for a Raffle, so nothing but the claim and the
/// reclaim moves the asset (prize escrow §4). mpl-core checks the rest: the
/// Raffle owns the asset, the collection is the one the asset names, and none
/// of their plugins refuses the transfer.
///
/// `remaining` are the accounts after the instruction's own, which go to
/// mpl-core as they came, and never as signers. mpl-core asks an oracle on
/// the asset or its collection about every transfer, and refuses one whose
/// oracle's account it isn't given (prize escrow §5, spec E-S10). The caller
/// passes it, and so an oracle that lets the asset go doesn't keep it.
pub(super) fn pay_out_asset<'info>(
    raffle: &Account<'info, Raffle>,
    transfer: AssetTransfer<'_, 'info>,
    new_owner: &AccountInfo<'info>,
    remaining: &'info [AccountInfo<'info>],
) -> Result<()> {
    let nonce = raffle.nonce.to_le_bytes();
    let seeds: &[&[u8]] = &[RAFFLE_SEED, raffle.creator.as_ref(), &nonce, &[raffle.bump]];
    let owner = raffle.to_account_info();
    let mut cpi = TransferV1CpiBuilder::new(transfer.mpl_core_program);
    cpi.asset(transfer.asset)
        .collection(transfer.collection.map(|collection| &**collection))
        .payer(transfer.payer)
        .authority(Some(&owner))
        .new_owner(new_owner)
        .system_program(Some(transfer.system_program));
    for account in remaining {
        cpi.add_remaining_account(account, account.is_writable, false);
    }
    cpi.invoke_signed(&[seeds])?;
    Ok(())
}
