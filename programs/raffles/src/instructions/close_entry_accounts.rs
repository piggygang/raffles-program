use {
    crate::{
        constants::RAFFLE_SEED,
        error::RaffleError,
        events::EntryAccountsClosed,
        state::{EntryPosition, EntryReceipt, Raffle},
    },
    anchor_lang::{prelude::*, system_program},
};

#[event_cpi]
#[derive(Accounts)]
pub struct CloseEntryAccounts<'info> {
    /// The raffle whose entry accounts close. Its seeds are its own creator
    /// and nonce, so the account is a raffle at the address its create gave
    /// it. Its count of the entry accounts that are open comes down.
    #[account(
        mut,
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
}

/// Open to anyone, also while the program is paused: rent refunds are never
/// gated (spec §10, D13). No account signs, and whoever sends it pays its
/// transaction's fee and nothing else. The crank sweeps the closes, and a
/// wallet can send its own (spec E-S7).
///
/// It closes a batch of the raffle's entry accounts, positions and receipts
/// in any mix, and returns each one's rent to the wallet that paid it: the
/// one the account names, and no other (spec §9, E-S6). Each entry account
/// follows the instruction's own, with that wallet right after it, writable.
/// The IDL lists none of them.
///
/// `Raffle::require_closable` is the gate, before any account is read: a
/// raffle that is Settled or Cancelled, or still Drawn from its backstop on
/// (spec R2, E-S8). An early close fails whole, and so does a redirected
/// one: a wallet that isn't the one the account names. An account that isn't
/// an open entry account of this raffle fails as Anchor fails an account of
/// the wrong type, owner or address. Such a close leaves nothing behind.
///
/// Each account is closed whole, as Anchor's `close` closes one: every
/// lamport to its wallet, the data cleared, and the system program its
/// owner. So nothing of it survives the transaction, even where something
/// sends it lamports again (docs/account-model.md, section 9).
/// `Raffle::close_entry_accounts` takes them off the raffle's count, and the
/// event names what closed.
pub fn handle_close_entry_accounts<'info>(
    ctx: Context<'info, CloseEntryAccounts<'info>>,
) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    let raffle_key = accounts.raffle.key();
    let now = Clock::get()?.unix_timestamp;
    accounts.raffle.require_closable(now)?;
    require!(!ctx.remaining_accounts.is_empty(), RaffleError::EmptyClose);

    // Each entry account comes with its wallet: no more positions, and no
    // more receipts, than there are pairs.
    let pairs = ctx.remaining_accounts.len() / 2;
    let (mut wallets, mut nfts) = (Vec::with_capacity(pairs), Vec::with_capacity(pairs));
    let mut remaining = ctx.remaining_accounts.iter();
    while let Some(entry) = remaining.next() {
        // A close that runs out of accounts is short of one, like an
        // instruction without one of its own, and gets Anchor's error for
        // that.
        let wallet = remaining
            .next()
            .ok_or_else(|| error!(ErrorCode::AccountNotEnoughKeys))?;
        match close_entry_account(entry, wallet, &raffle_key)? {
            EntryAccount::Position => wallets.push(wallet.key()),
            EntryAccount::Receipt { nft } => nfts.push(nft),
        }
    }
    // No more than a transaction has accounts: far below `u32::MAX`.
    let closed = u32::try_from(wallets.len().saturating_add(nfts.len())).unwrap_or(u32::MAX);
    let raffle = &mut accounts.raffle;
    raffle.close_entry_accounts(closed, now)?;

    let closed = EntryAccountsClosed {
        raffle: raffle_key,
        open_entry_accounts: raffle.open_entry_accounts,
        wallets,
        nfts,
    };
    emit_cpi!(closed);
    Ok(())
}

/// What an entry account is, by its discriminator: a wallet's position, or
/// an NFT's receipt.
enum EntryAccount {
    Position,
    Receipt { nft: Pubkey },
}

/// The errors of an entry account name it this way, and those of its wallet
/// the other: one of Anchor's errors could otherwise be about either.
const ENTRY_ACCOUNT: &str = "entry_account";
const WALLET: &str = "wallet";

/// Closes `entry`, an entry account of the raffle at `raffle`, and pays
/// every lamport it holds to `wallet`, the wallet that it names: the one that
/// signed the claim that created it and paid its rent. Lamports that someone
/// else sent to the account go with them.
///
/// `entry` is the program's, a position or a receipt, and names `raffle`:
/// the program creates either at the address of its raffle, and of its
/// wallet or its NFT, and nowhere else. It is checked as Anchor checks an
/// account of the instruction's own, and fails with Anchor's error for one
/// that isn't there, isn't the program's, is of another type, is at another
/// raffle's address or isn't writable. `wallet` fails with Anchor's error for
/// an account at another address, or one that isn't writable.
///
/// An entry account never names itself as its wallet: its address is the
/// program's, which signs no claim. So `entry` and `wallet` are two accounts.
fn close_entry_account<'info>(
    entry: &AccountInfo<'info>,
    wallet: &AccountInfo<'info>,
    raffle: &Pubkey,
) -> Result<EntryAccount> {
    let (kind, named_raffle, named_wallet) =
        read_entry_account(entry).map_err(|error| error.with_account_name(ENTRY_ACCOUNT))?;
    if named_raffle != *raffle {
        // Where this raffle's account for the same wallet or NFT would be.
        let (expected, _) = match kind {
            EntryAccount::Position => EntryPosition::find_address(raffle, &named_wallet),
            EntryAccount::Receipt { nft } => EntryReceipt::find_address(raffle, &nft),
        };
        return Err(Error::from(ErrorCode::ConstraintSeeds)
            .with_account_name(ENTRY_ACCOUNT)
            .with_pubkeys((entry.key(), expected)));
    }
    if !entry.is_writable {
        return Err(Error::from(ErrorCode::ConstraintMut).with_account_name(ENTRY_ACCOUNT));
    }
    if wallet.key() != named_wallet {
        return Err(Error::from(ErrorCode::ConstraintAddress)
            .with_account_name(WALLET)
            .with_pubkeys((wallet.key(), named_wallet)));
    }
    if !wallet.is_writable {
        return Err(Error::from(ErrorCode::ConstraintMut).with_account_name(WALLET));
    }

    // Closed whole, as Anchor's `close` does: an account that only lost its
    // lamports would still be the program's until the transaction ends, and
    // an instruction after this one could fund it again.
    let lamports = entry.lamports();
    wallet.add_lamports(lamports)?;
    entry.sub_lamports(lamports)?;
    entry.assign(&system_program::ID);
    entry.resize(0)?;
    Ok(kind)
}

/// What `entry` is, and the raffle and the wallet that it names, read as
/// Anchor reads an account of the program's: nothing at the address, then
/// the owner, then the discriminator, of a position or of a receipt. Both
/// start with their bump, their raffle and their wallet.
fn read_entry_account(entry: &AccountInfo) -> Result<(EntryAccount, Pubkey, Pubkey)> {
    if *entry.owner == system_program::ID && entry.lamports() == 0 {
        return Err(ErrorCode::AccountNotInitialized.into());
    }
    if *entry.owner != crate::ID {
        return Err(Error::from(ErrorCode::AccountOwnedByWrongProgram)
            .with_pubkeys((*entry.owner, crate::ID)));
    }
    let data = entry.try_borrow_data()?;
    let mut bytes: &[u8] = &data;
    if bytes.starts_with(EntryPosition::DISCRIMINATOR) {
        let position = EntryPosition::try_deserialize(&mut bytes)?;
        return Ok((EntryAccount::Position, position.raffle, position.wallet));
    }
    if bytes.starts_with(EntryReceipt::DISCRIMINATOR) {
        let receipt = EntryReceipt::try_deserialize(&mut bytes)?;
        let nft = receipt.nft;
        return Ok((
            EntryAccount::Receipt { nft },
            receipt.raffle,
            receipt.wallet,
        ));
    }
    // An account of another of the program's types, or too short for one.
    let error = if bytes.len() < EntryReceipt::DISCRIMINATOR.len() {
        ErrorCode::AccountDiscriminatorNotFound
    } else {
        ErrorCode::AccountDiscriminatorMismatch
    };
    Err(error.into())
}
