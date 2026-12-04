use {
    crate::{
        constants::{CONFIG_SEED, POSITION_SEED, RAFFLE_SEED, RECEIPT_SEED},
        error::RaffleError,
        events::EntriesClaimed,
        state::{Config, EntryPosition, EntryReceipt, Raffle, RuleKind},
    },
    anchor_lang::{
        prelude::*,
        system_program::{self, CreateAccountAllowPrefund},
    },
};

#[event_cpi]
#[derive(Accounts)]
pub struct ClaimEntries<'info> {
    /// Claims the entries: the wallet that holds every NFT of the claim. It
    /// pays the rent of every account the claim creates, its position and a
    /// receipt for each NFT, and is the one address that rent returns to.
    #[account(mut)]
    pub wallet: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// The raffle to enter. Its seeds are its own creator and nonce, so the
    /// account is a raffle at the address its create gave it.
    #[account(
        mut,
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The wallet's position in the raffle: its entries, and the cap's
    /// count. The wallet's first claim in the raffle creates it, and every
    /// later one finds it. Lamports that someone sent to its address are no
    /// obstacle.
    #[account(
        init_if_needed,
        payer = wallet,
        space = EntryPosition::SPACE,
        seeds = [POSITION_SEED, raffle.key().as_ref(), wallet.key().as_ref()],
        bump,
    )]
    pub entry_position: Box<Account<'info, EntryPosition>>,
    pub system_program: Program<'info, System>,
}

/// Blocked while the program is paused (spec §10), and open only while the
/// raffle is live: Active, and before its `end_ts` (spec E-E6). The raffle's
/// creator can't enter it (spec D10, E-E12).
///
/// A claim is a batch of NFTs. `rule_indexes` has one byte per NFT: the place
/// of the membership rule it is claimed under, among the three that the
/// raffle copied from `Config` when it was created (spec D14, D19). The NFTs'
/// own accounts follow the instruction's, in the order of `rule_indexes`
/// (PIG-133 §6). Which accounts an NFT brings depends on the kind of its
/// rule, and its receipt comes last:
///
/// - `TmCreator`: the wallet's token account for the NFT, then the NFT's
///   Token Metadata account, then its receipt. The mint isn't passed: the
///   rule reads nothing of it, and the token account names it.
/// - `CoreCollection`: the asset, which is the NFT, then its receipt. Its
///   collection isn't passed: the asset names it, and nothing of the
///   collection's own account is read.
///
/// Each NFT is checked against its own rule and no other: the claim says
/// which rule, so nothing is searched. An NFT that fails its rule fails the
/// whole claim, and so does a claim whose accounts don't come out even with
/// its NFTs (spec §6).
///
/// The rules are the raffle's own copy, and so is the cap. Nothing of
/// `Config` but the pause flag is read, so a change of the rules or of the
/// cap reaches no raffle that exists (spec E-A2).
///
/// An NFT that passes is entered: it gets its `EntryReceipt`, which is why
/// it enters a raffle once, whoever holds it afterwards (spec E-E3, E-E9),
/// and it is one entry of the wallet's, for as long as the wallet has
/// allowance under the raffle's cap. The entries of a claim are one range of
/// the raffle's indexes, which the wallet's `EntryPosition` gains.
///
/// The claim that completes the Full Gang set adds the raffle's bonus to
/// its range: the claim with which the wallet has entered an NFT of each of
/// the raffle's three rules. It does so once for a wallet, in however many
/// claims the set came together (spec D2, E-E7). The set is what the wallet
/// entered in this raffle, and not what it holds (spec E-E15).
///
/// A claim enters whole or not at all, and nothing of it is cut down to fit
/// (spec E-E1). One with more NFTs than the wallet has left under the cap
/// fails before an NFT is read, unless it is the claim that completes the
/// Full Gang set: every rule index of it names a rule, and each NFT past the
/// allowance is the claim's only one of a collection that the wallet hasn't
/// entered. Such an NFT is proved like the others and gets its receipt, and
/// is no entry of its own, so a wallet at its cap still earns the bonus
/// (spec E-E16). The cap counts what this wallet entered: an NFT that an
/// earlier holder entered is refused for its receipt, and takes nothing off
/// the wallet's allowance (spec E-E2).
///
/// Anchor creates a wallet's position before any check here. Whatever
/// fails, the whole instruction fails with it, and nothing is left behind.
pub fn handle_claim_entries<'info>(
    ctx: Context<'info, ClaimEntries<'info>>,
    rule_indexes: Vec<u8>,
) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    accounts.config.require_not_paused()?;
    let raffle = &mut accounts.raffle;
    require!(
        raffle.is_live(Clock::get()?.unix_timestamp),
        RaffleError::RaffleNotLive
    );
    let (raffle_key, wallet) = (raffle.key(), accounts.wallet.key());
    require_keys_neq!(wallet, raffle.creator, RaffleError::CreatorCannotEnter);
    require!(!rule_indexes.is_empty(), RaffleError::EmptyClaim);

    // A position that this claim opens is the wallet's from here on: the
    // seeds tie the account to the raffle and the wallet.
    let position = &mut accounts.entry_position;
    let opened = position.is_blank();
    if opened {
        position.set_inner(EntryPosition::new(
            ctx.bumps.entry_position,
            raffle_key,
            wallet,
        ));
    }
    // Before an NFT is read: a claim that is past the wallet's allowance,
    // and isn't the one that completes the set by its rule indexes, creates
    // no receipt on its way to failing. What the claim allocates below is
    // bounded by the cap and the three collections.
    require!(
        position.admits(&rule_indexes, raffle.entry_cap),
        RaffleError::EntryCapExceeded
    );

    let payer = accounts.wallet.to_account_info();
    let receipt_rent = Rent::get()?.minimum_balance(EntryReceipt::SPACE);
    let mut nfts = Vec::with_capacity(rule_indexes.len());
    let mut remaining = ctx.remaining_accounts.iter();
    for &rule_index in &rule_indexes {
        let rule = raffle
            .membership_rules
            .get(usize::from(rule_index))
            .ok_or(RaffleError::InvalidRuleIndex)?;
        // The NFT is what its receipt derives from, and what the event
        // names: a token's mint, which its token account names, or the
        // asset's own address.
        let (nft, receipt) = match rule.kind()? {
            RuleKind::TmCreator => {
                let (token, metadata, receipt) = (
                    next_account(&mut remaining)?,
                    next_account(&mut remaining)?,
                    next_account(&mut remaining)?,
                );
                let mint = rule.admits_token(
                    &wallet,
                    (token.owner, &token.try_borrow_data()?),
                    (metadata.owner, &metadata.try_borrow_data()?),
                )?;
                (mint, receipt)
            }
            RuleKind::CoreCollection => {
                let (asset, receipt) =
                    (next_account(&mut remaining)?, next_account(&mut remaining)?);
                rule.admits_asset(&wallet, (asset.owner, &asset.try_borrow_data()?))?;
                (asset.key(), receipt)
            }
        };
        create_receipt(receipt, &payer, &raffle_key, &nft, receipt_rent)?;
        nfts.push(nft);
    }
    require!(
        remaining.next().is_none(),
        RaffleError::ClaimAccountsLeftOver
    );

    // The NFTs are entries while the allowance lasts, the bonus comes on top
    // where the claim completes the set, and together they are the next of
    // the raffle's entries. Every NFT has its receipt, an entry or not.
    let entered = position.enter(
        &rule_indexes,
        raffle.entry_cap,
        raffle.full_gang_bonus,
        raffle.total_entries,
    )?;
    let receipts = u32::try_from(nfts.len()).map_err(|_| RaffleError::RaffleFull)?;
    raffle.count_claim(
        entered.range.count,
        receipts.saturating_add(u32::from(opened)),
    )?;

    let claimed = EntriesClaimed {
        raffle: raffle_key,
        wallet,
        range: entered.range,
        bonus_entries: entered.bonus_entries,
        entries_claimed: position.entries_claimed,
        collections_seen: position.collections_seen,
        bonus_awarded: position.bonus_awarded,
        total_entries: raffle.total_entries,
        nfts,
    };
    emit_cpi!(claimed);
    Ok(())
}

/// Creates the receipt of `nft` in `raffle`: the account that makes an NFT
/// enter a raffle once. `receipt` is the account the claim brought for it,
/// and `wallet` pays its rent, `rent` lamports.
///
/// The receipt is at the address of the raffle and the NFT, with the bump
/// that `find_program_address` gives and no other: a bump from the claim
/// would be a second address, and a second entry for the NFT. So the account
/// existing is the mark, and an NFT that has one is refused, whoever holds
/// it now (spec E-E3, E-E9).
///
/// Lamports that someone sent to the address are no obstacle: the wallet
/// pays what is missing of the rent. A plain create would fail on them, and
/// anyone could keep an NFT out of a raffle that way (PIG-133 §6).
///
/// An account at another address, or one the claim didn't pass as writable,
/// is a malformed instruction, like one of the instruction's own accounts
/// that isn't where its seeds put it. Both get Anchor's error for that,
/// which names the account.
fn create_receipt<'info>(
    receipt: &AccountInfo<'info>,
    wallet: &AccountInfo<'info>,
    raffle: &Pubkey,
    nft: &Pubkey,
    rent: u64,
) -> Result<()> {
    const NAME: &str = "entry_receipt";
    let (address, bump) = EntryReceipt::find_address(raffle, nft);
    if receipt.key() != address {
        return Err(Error::from(ErrorCode::ConstraintSeeds)
            .with_account_name(NAME)
            .with_pubkeys((receipt.key(), address)));
    }
    // Only the program signs for the address, so nothing but a receipt can
    // have become of it.
    require!(
        *receipt.owner == system_program::ID,
        RaffleError::NftAlreadyEntered
    );
    if !receipt.is_writable {
        return Err(Error::from(ErrorCode::ConstraintMut).with_account_name(NAME));
    }

    system_program::create_account_allow_prefund(
        CpiContext::new_with_signer(
            system_program::ID,
            CreateAccountAllowPrefund {
                from: wallet.clone(),
                to: receipt.clone(),
            },
            &[&[RECEIPT_SEED, raffle.as_ref(), nft.as_ref(), &[bump]]],
        ),
        rent.saturating_sub(receipt.lamports()),
        EntryReceipt::SPACE as u64,
        &crate::ID,
    )?;
    EntryReceipt {
        bump,
        raffle: *raffle,
        wallet: wallet.key(),
        nft: *nft,
    }
    .try_serialize(&mut &mut receipt.try_borrow_mut_data()?[..])
}

/// The next of the accounts that a claim's NFTs bring. A claim that runs out
/// of them is short of an account, like an instruction without one of its
/// own, and gets Anchor's error for that.
fn next_account<'a, 'info>(
    accounts: &mut impl Iterator<Item = &'a AccountInfo<'info>>,
) -> Result<&'a AccountInfo<'info>>
where
    'info: 'a,
{
    accounts
        .next()
        .ok_or_else(|| error!(ErrorCode::AccountNotEnoughKeys))
}
