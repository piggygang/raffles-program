//! The program's errors. An error's number is 6000 plus its place here, and
//! clients match on the number: add new ones at the end, never reorder or
//! remove one. docs/instructions.md lists them with what returns each; the
//! tests here fail when it and the code disagree.

use anchor_lang::prelude::*;

#[error_code]
pub enum RaffleError {
    #[msg("not a membership rule kind the program knows")]
    InvalidRuleKind,
    #[msg("not a prize kind the program knows")]
    InvalidPrizeKind,
    #[msg("not an escrow kind the program knows")]
    InvalidEscrowKind,
    #[msg("not a raffle state the program knows")]
    InvalidRaffleState,
    #[msg("not a cancel reason the program knows")]
    InvalidCancelReason,
    #[msg("the raffle can't move to that state from the one it is in")]
    InvalidTransition,
    #[msg("the signer isn't the authority this instruction takes")]
    Unauthorized,
    #[msg("the signer isn't the program's upgrade authority")]
    InvalidInitializer,
    #[msg("no authority transfer is pending")]
    NoPendingAuthority,
    #[msg("the program is paused")]
    Paused,
    #[msg("the entry cap isn't between 1 and the highest the program allows")]
    InvalidEntryCap,
    #[msg("the entry cap and the Full Gang bonus don't fit one entry range")]
    InvalidFullGangBonus,
    #[msg("the shortest duration is zero, or longer than the longest")]
    InvalidDurationBounds,
    #[msg("a membership rule's address is zero")]
    InvalidRuleAddress,
    #[msg("a membership rule's update authority doesn't fit its kind")]
    InvalidRuleUpdateAuthority,
    #[msg("a membership rule's symbol doesn't fit its kind")]
    InvalidRuleSymbol,
    #[msg("two membership rules are the same")]
    DuplicateMembershipRule,
    #[msg("a creator's wallet is the zero address")]
    InvalidCreator,
    #[msg("a creator's label is empty, or isn't UTF-8 padded with zero bytes")]
    InvalidLabel,
    #[msg("the account at a prize entry's address doesn't fit the entry's kind")]
    InvalidPrizeAddress,
    #[msg("the creator is neither the authority nor in the Creator Registry")]
    CreatorNotApproved,
    #[msg("the prize entry doesn't admit the prize")]
    PrizeNotAllowlisted,
    #[msg("the prize names the entry's collection, but isn't verified as part of it")]
    PrizeCollectionUnverified,
    #[msg("a collection entry admits an NFT only: one token, no decimals")]
    PrizeNotNft,
    #[msg("the prize amount is zero")]
    InvalidPrizeAmount,
    #[msg("the raffle's end isn't between the shortest and the longest duration from now")]
    InvalidDuration,
    #[msg("the raffle's entry cap isn't between 1 and the config's")]
    InvalidRaffleCap,
    #[msg("the Full Gang bonus isn't the config's")]
    FullGangBonusMismatch,
    #[msg("the rules hash is all zero")]
    InvalidRulesHash,
    #[msg("the rules URI is empty, or longer than the program allows")]
    InvalidRulesUri,
    #[msg("the title is empty, or longer than the program allows")]
    InvalidTitle,
    #[msg("the description is longer than the program allows")]
    InvalidDescription,
    #[msg("the Core prize or its collection has a plugin the program doesn't know")]
    PrizeUnknownPlugin,
    #[msg("the Core prize or its collection has a permanent transfer, burn or freeze delegate")]
    PrizePermanentDelegate,
    #[msg("the Core prize or its collection has an external plugin")]
    PrizeExternalPlugin,
    #[msg("the raffle isn't taking entries: it has ended, or it isn't active")]
    RaffleNotLive,
    #[msg("the claim names no NFT")]
    EmptyClaim,
    #[msg("an NFT's rule index names no membership rule of the raffle")]
    InvalidRuleIndex,
    #[msg("an NFT's token account isn't a token account of the classic Token program")]
    InvalidTokenAccount,
    #[msg("the signer doesn't hold the NFT: its token account isn't the signer's or doesn't hold exactly one token, or its Core asset has another owner")]
    NftNotHeld,
    #[msg("the NFT is frozen, or a delegate can move it")]
    NftDelegatedOrFrozen,
    #[msg("an NFT's metadata account isn't Token Metadata's account for its mint")]
    InvalidNftMetadata,
    #[msg("the NFT doesn't meet its membership rule")]
    MembershipRuleNotMet,
    #[msg("accounts are left over after the claim's last NFT")]
    ClaimAccountsLeftOver,
    #[msg("an NFT's asset account isn't an asset of Metaplex Core")]
    InvalidCoreAsset,
    #[msg("the NFT's Core asset has a plugin the program doesn't know")]
    NftUnknownPlugin,
    #[msg("a raffle's creator can't enter its own raffle")]
    CreatorCannotEnter,
    #[msg("the claim has more NFTs than the wallet can still enter under the raffle's entry cap")]
    EntryCapExceeded,
    #[msg("the NFT has already entered this raffle")]
    NftAlreadyEntered,
    #[msg("the raffle can't count another entry or entry account")]
    RaffleFull,
    #[msg("the raffle hasn't ended: its entries are still open")]
    RaffleNotEnded,
    #[msg("the raffle has no entry to draw a winner from")]
    RaffleHasNoEntries,
    #[msg("the slot named for the draw's seed isn't one of the most recent slots with a hash")]
    SeedSlotNotRecent,
    #[msg("the VRF request account for the draw's seed exists already")]
    VrfRequestExists,
    #[msg("the VRF request for the draw's latest seed isn't answered yet")]
    VrfRequestNotFulfilled,
    #[msg("the entry position doesn't hold the winning entry")]
    NotWinningPosition,
    #[msg("the draw's latest VRF request was made less than the retry timeout ago")]
    VrfRequestTooRecent,
    #[msg("the VRF request for the draw's latest seed is answered already")]
    VrfRequestFulfilled,
    #[msg("the raffle's draw was requested less than the break-glass delay ago")]
    DrawNotStuck,
    #[msg("the cancel reason isn't one for the raffle's state")]
    CancelReasonMismatch,
    #[msg("the raffle escrows its prize another way than this instruction moves one")]
    EscrowKindMismatch,
    #[msg("the signer isn't the raffle's winner")]
    NotWinner,
    #[msg("the winner's claim window has closed")]
    ClaimWindowClosed,
    #[msg("the prize has left escrow already")]
    PrizeOut,
    #[msg("the raffle has entries, and its prize is for the winner of its draw")]
    RaffleHasEntries,
    #[msg("the winner's claim window hasn't closed yet")]
    ClaimWindowOpen,
    #[msg("the raffle's entry accounts can't close before it is settled, cancelled, or drawn past its backstop")]
    CloseTooEarly,
    #[msg("the close names no entry account")]
    EmptyClose,
    #[msg("the raffle can't close before it is settled or cancelled")]
    RaffleNotOver,
    #[msg("the prize hasn't left escrow yet")]
    PrizeInEscrow,
    #[msg("the raffle has entry accounts that aren't closed yet")]
    EntryAccountsOpen,
    #[msg("the VRF request for the draw's latest seed is partly answered already")]
    VrfRequestPartlyAnswered,
}

#[cfg(test)]
mod tests {
    use {super::*, crate::state::testing::INSTRUCTIONS};

    /// Each error with its message, in the order of the enum. The compiler
    /// checks the names; the numbers are checked against the place in this
    /// list, so an error that moved, or one added anywhere but at the end,
    /// fails here.
    const ERRORS: &[RaffleError] = &[
        RaffleError::InvalidRuleKind,
        RaffleError::InvalidPrizeKind,
        RaffleError::InvalidEscrowKind,
        RaffleError::InvalidRaffleState,
        RaffleError::InvalidCancelReason,
        RaffleError::InvalidTransition,
        RaffleError::Unauthorized,
        RaffleError::InvalidInitializer,
        RaffleError::NoPendingAuthority,
        RaffleError::Paused,
        RaffleError::InvalidEntryCap,
        RaffleError::InvalidFullGangBonus,
        RaffleError::InvalidDurationBounds,
        RaffleError::InvalidRuleAddress,
        RaffleError::InvalidRuleUpdateAuthority,
        RaffleError::InvalidRuleSymbol,
        RaffleError::DuplicateMembershipRule,
        RaffleError::InvalidCreator,
        RaffleError::InvalidLabel,
        RaffleError::InvalidPrizeAddress,
        RaffleError::CreatorNotApproved,
        RaffleError::PrizeNotAllowlisted,
        RaffleError::PrizeCollectionUnverified,
        RaffleError::PrizeNotNft,
        RaffleError::InvalidPrizeAmount,
        RaffleError::InvalidDuration,
        RaffleError::InvalidRaffleCap,
        RaffleError::FullGangBonusMismatch,
        RaffleError::InvalidRulesHash,
        RaffleError::InvalidRulesUri,
        RaffleError::InvalidTitle,
        RaffleError::InvalidDescription,
        RaffleError::PrizeUnknownPlugin,
        RaffleError::PrizePermanentDelegate,
        RaffleError::PrizeExternalPlugin,
        RaffleError::RaffleNotLive,
        RaffleError::EmptyClaim,
        RaffleError::InvalidRuleIndex,
        RaffleError::InvalidTokenAccount,
        RaffleError::NftNotHeld,
        RaffleError::NftDelegatedOrFrozen,
        RaffleError::InvalidNftMetadata,
        RaffleError::MembershipRuleNotMet,
        RaffleError::ClaimAccountsLeftOver,
        RaffleError::InvalidCoreAsset,
        RaffleError::NftUnknownPlugin,
        RaffleError::CreatorCannotEnter,
        RaffleError::EntryCapExceeded,
        RaffleError::NftAlreadyEntered,
        RaffleError::RaffleFull,
        RaffleError::RaffleNotEnded,
        RaffleError::RaffleHasNoEntries,
        RaffleError::SeedSlotNotRecent,
        RaffleError::VrfRequestExists,
        RaffleError::VrfRequestNotFulfilled,
        RaffleError::NotWinningPosition,
        RaffleError::VrfRequestTooRecent,
        RaffleError::VrfRequestFulfilled,
        RaffleError::DrawNotStuck,
        RaffleError::CancelReasonMismatch,
        RaffleError::EscrowKindMismatch,
        RaffleError::NotWinner,
        RaffleError::ClaimWindowClosed,
        RaffleError::PrizeOut,
        RaffleError::RaffleHasEntries,
        RaffleError::ClaimWindowOpen,
        RaffleError::CloseTooEarly,
        RaffleError::EmptyClose,
        RaffleError::RaffleNotOver,
        RaffleError::PrizeInEscrow,
        RaffleError::EntryAccountsOpen,
        RaffleError::VrfRequestPartlyAnswered,
    ];

    #[test]
    fn the_document_lists_every_error_with_its_number_and_message() {
        let rows: Vec<String> = ERRORS
            .iter()
            .enumerate()
            .map(|(place, &error)| {
                let number = u32::from(error);
                assert_eq!(
                    number,
                    anchor_lang::error::ERROR_CODE_OFFSET + u32::try_from(place).unwrap(),
                    "{error:?}"
                );
                format!("| {number} | `{error:?}` | {error} |")
            })
            .collect();

        INSTRUCTIONS.assert_table("## 6. Errors", "", &rows);
    }

    /// The numbers the errors had when each issue landed them: a client that
    /// matched on one keeps matching.
    #[test]
    fn the_first_errors_keep_their_numbers() {
        assert_eq!(u32::from(RaffleError::InvalidRuleKind), 6000);
        assert_eq!(u32::from(RaffleError::InvalidPrizeKind), 6001);
        assert_eq!(u32::from(RaffleError::InvalidTransition), 6005);
        assert_eq!(u32::from(RaffleError::Unauthorized), 6006);
        assert_eq!(u32::from(RaffleError::DuplicateMembershipRule), 6016);
        assert_eq!(u32::from(RaffleError::InvalidPrizeAddress), 6019);
        assert_eq!(u32::from(RaffleError::CreatorNotApproved), 6020);
        assert_eq!(u32::from(RaffleError::InvalidPrizeAmount), 6024);
        assert_eq!(u32::from(RaffleError::InvalidDuration), 6025);
        assert_eq!(u32::from(RaffleError::InvalidDescription), 6031);
        assert_eq!(u32::from(RaffleError::PrizeUnknownPlugin), 6032);
        assert_eq!(u32::from(RaffleError::PrizeExternalPlugin), 6034);
        assert_eq!(u32::from(RaffleError::RaffleNotLive), 6035);
        assert_eq!(u32::from(RaffleError::ClaimAccountsLeftOver), 6043);
        assert_eq!(u32::from(RaffleError::InvalidCoreAsset), 6044);
        assert_eq!(u32::from(RaffleError::NftUnknownPlugin), 6045);
        assert_eq!(u32::from(RaffleError::CreatorCannotEnter), 6046);
        assert_eq!(u32::from(RaffleError::RaffleFull), 6049);
        assert_eq!(u32::from(RaffleError::RaffleNotEnded), 6050);
        assert_eq!(u32::from(RaffleError::VrfRequestExists), 6053);
        assert_eq!(u32::from(RaffleError::VrfRequestNotFulfilled), 6054);
        assert_eq!(u32::from(RaffleError::NotWinningPosition), 6055);
        assert_eq!(u32::from(RaffleError::VrfRequestTooRecent), 6056);
        assert_eq!(u32::from(RaffleError::CancelReasonMismatch), 6059);
        assert_eq!(u32::from(RaffleError::EscrowKindMismatch), 6060);
        assert_eq!(u32::from(RaffleError::ClaimWindowOpen), 6065);
        assert_eq!(u32::from(RaffleError::CloseTooEarly), 6066);
        assert_eq!(u32::from(RaffleError::EmptyClose), 6067);
        assert_eq!(u32::from(RaffleError::RaffleNotOver), 6068);
        assert_eq!(u32::from(RaffleError::EntryAccountsOpen), 6070);
        assert_eq!(u32::from(RaffleError::VrfRequestPartlyAnswered), 6071);
    }
}
