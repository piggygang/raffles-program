use {
    super::is_padded_text,
    crate::{constants::CREATOR_SEED, error::RaffleError},
    anchor_lang::prelude::*,
};

/// A wallet that may create raffles. The Creator Registry is the set of these
/// accounts (registries §3): an entry existing is the membership, so
/// `creator_add` creates one and `creator_remove` closes it.
///
/// Only `create_raffle` reads an entry, and a raffle keeps no reference to
/// one, so removing a creator never touches a raffle that already exists.
#[account]
#[derive(Debug, PartialEq, Eq, InitSpace)]
pub struct CreatorEntry {
    pub bump: u8,
    /// The approved creator, also the seed. It may be off-curve: a partner's
    /// own Squads vault can create raffles.
    pub wallet: Pubkey,
    /// Cluster time of `creator_add`.
    pub added_at: i64,
    /// Who the wallet belongs to: UTF-8 padded with zero bytes, never empty.
    /// A project's name, never personal data.
    pub label: [u8; CreatorEntry::LABEL_LEN],
    /// Zero. Room for a per-creator policy.
    pub _reserved: [u8; 32],
}

impl CreatorEntry {
    pub const LABEL_LEN: usize = 32;
    pub const SPACE: usize = 8 + Self::INIT_SPACE;

    pub fn find_address(wallet: &Pubkey) -> (Pubkey, u8) {
        Pubkey::find_program_address(&[CREATOR_SEED, wallet.as_ref()], &crate::ID)
    }

    /// The entry `creator_add` writes. The caller has validated `wallet` and
    /// `label`.
    pub fn new(bump: u8, wallet: Pubkey, label: [u8; Self::LABEL_LEN], added_at: i64) -> Self {
        Self {
            bump,
            wallet,
            added_at,
            label,
            _reserved: [0; 32],
        }
    }

    /// What `creator_add` takes (registries §4). The program can't tell whose
    /// a wallet is: the authority vouches for that, and the label says who it
    /// vouched for.
    ///
    /// - The wallet isn't zero. Any other address will do, one off the curve
    ///   too.
    /// - The label is 1 to `LABEL_LEN` bytes of UTF-8 without a zero byte,
    ///   then only zero bytes.
    pub fn validate(wallet: &Pubkey, label: &[u8; Self::LABEL_LEN]) -> Result<()> {
        require!(*wallet != Pubkey::default(), RaffleError::InvalidCreator);
        require!(is_padded_text(label), RaffleError::InvalidLabel);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::state::testing::{assert_error, assert_layout, field, key},
    };

    /// `text`, padded with zero bytes.
    fn label(text: &[u8]) -> [u8; CreatorEntry::LABEL_LEN] {
        let mut label = [0; CreatorEntry::LABEL_LEN];
        label[..text.len()].copy_from_slice(text);
        label
    }

    #[test]
    fn creator_entry_serializes_to_the_registries_layout() {
        let entry = CreatorEntry {
            bump: 253,
            wallet: Pubkey::new_from_array([1; 32]),
            added_at: 1_794_000_000,
            label: label(b"GM bot"),
            _reserved: [0; 32],
        };

        assert_layout(
            "CreatorEntry",
            &entry,
            &[
                field!(entry.bump: u8),
                field!(entry.wallet: Pubkey),
                field!(entry.added_at: i64),
                field!(entry.label: [u8; 32]),
                field!(entry._reserved: [u8; 32]),
            ],
            CreatorEntry::SPACE,
        );
        // The size the registries design fixes.
        assert_eq!(CreatorEntry::SPACE, 113);
    }

    #[test]
    fn creator_entry_address_derives_from_the_wallet() {
        let wallet = Pubkey::new_from_array([7; 32]);

        assert_eq!(
            CreatorEntry::find_address(&wallet),
            Pubkey::find_program_address(&[b"creator", wallet.as_ref()], &crate::ID)
        );
    }

    #[test]
    fn a_new_entry_holds_what_it_is_given_and_nothing_reserved() {
        let entry = CreatorEntry::new(253, key(1), label(b"GM bot"), 1_794_000_000);

        assert_eq!(
            entry,
            CreatorEntry {
                bump: 253,
                wallet: key(1),
                added_at: 1_794_000_000,
                label: label(b"GM bot"),
                _reserved: [0; 32],
            }
        );
    }

    #[test]
    fn a_creator_is_any_wallet_but_the_zero_address() {
        CreatorEntry::validate(&key(1), &label(b"GM bot")).unwrap();
        // Off the curve: a partner's own Squads vault.
        let (vault, _) = Pubkey::find_program_address(&[b"vault"], &key(2));
        CreatorEntry::validate(&vault, &label(b"Partner X")).unwrap();

        assert_error(
            CreatorEntry::validate(&Pubkey::default(), &label(b"GM bot")),
            RaffleError::InvalidCreator,
        );
    }

    #[test]
    fn a_label_is_one_to_32_bytes_of_text() {
        CreatorEntry::validate(&key(1), &label(b"G")).unwrap();
        // The longest: no padding is left.
        CreatorEntry::validate(&key(1), &[b'x'; CreatorEntry::LABEL_LEN]).unwrap();
        // Two bytes each in UTF-8.
        CreatorEntry::validate(&key(1), &label("Prašičja tolpa".as_bytes())).unwrap();

        assert_error(
            CreatorEntry::validate(&key(1), &label(b"")),
            RaffleError::InvalidLabel,
        );
    }

    /// A reader that stops at the first zero byte and one that drops the
    /// trailing ones have to read the same name.
    #[test]
    fn a_label_has_no_zero_byte_before_its_padding() {
        for text in [&b"\0GM bot"[..], b"GM\0bot", b"GM bot\0\0!"] {
            assert_error(
                CreatorEntry::validate(&key(1), &label(text)),
                RaffleError::InvalidLabel,
            );
        }
    }

    #[test]
    fn a_label_is_utf8() {
        // A lone continuation byte, and a two-byte character that the label
        // ends in the middle of.
        let mut cut_in_half = [b'x'; CreatorEntry::LABEL_LEN];
        cut_in_half[CreatorEntry::LABEL_LEN - 1] = 0xc5;
        for label in [label(&[0x80]), cut_in_half] {
            assert_error(
                CreatorEntry::validate(&key(1), &label),
                RaffleError::InvalidLabel,
            );
        }
    }
}
