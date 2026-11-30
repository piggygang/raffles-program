use {
    crate::{constants::PRIZE_SEED, error::RaffleError},
    anchor_lang::{prelude::*, solana_program::program_pack::Pack},
    anchor_spl::{metadata::mpl_token_metadata::types::Collection, token::spl_token},
    mpl_core::types::Key,
};

byte_enum! {
    /// What a `PrizeEntry` admits as a prize (registries §3). Byte 3 is kept
    /// for a single Core asset.
    pub enum PrizeKind, InvalidPrizeKind {
        /// A Metaplex Certified Collection, named by its collection mint: any
        /// NFT whose Token Metadata collection is that mint, verified.
        Collection = 0,
        /// One classic SPL Token mint: a single NFT or a fungible token.
        Mint = 1,
        /// A Metaplex Core collection: any asset whose update authority is
        /// that collection (spec D22).
        CoreCollection = 2,
    }
}

impl PrizeKind {
    /// Whether the account at an entry's address is what this kind names:
    /// `owner` is the program that owns it, and `data` what it holds.
    /// `allowlist_add` checks it, so that a pasted wallet, a token account or
    /// a Token-2022 mint never becomes an entry (registries §4).
    ///
    /// - `Collection` and `Mint`: a mint of the classic SPL Token program,
    ///   initialized. A collection's mint is an NFT's, so it has no decimals.
    /// - `CoreCollection`: an account of mpl-core that it keys as a
    ///   collection.
    ///
    /// That is all the program can tell. Whether a `Collection`'s mint is a
    /// Metaplex Certified Collection, and whether any of them is worth giving
    /// away, the authority vouches for.
    pub fn fits(self, owner: &Pubkey, data: &[u8]) -> bool {
        // `unpack` takes exactly a mint's bytes, with its initialized flag
        // set: a token account is longer.
        let mint = || {
            (*owner == spl_token::ID)
                .then(|| spl_token::state::Mint::unpack(data).ok())
                .flatten()
        };
        match self {
            Self::Collection => mint().is_some_and(|mint| mint.decimals == 0),
            Self::Mint => mint().is_some(),
            Self::CoreCollection => {
                *owner == mpl_core::ID && data.first() == Some(&(Key::CollectionV1 as u8))
            }
        }
    }
}

/// An asset, or a collection of them, that may be a raffle's prize. The Prize
/// Allowlist is the set of these accounts (registries §3): an entry existing
/// is the permission, so `allowlist_add` creates one and `allowlist_remove`
/// closes it.
///
/// Only `create_raffle` reads an entry, and a raffle keeps no reference to
/// one, so delisting a prize never touches a raffle that already holds it.
#[account]
#[derive(Debug, PartialEq, Eq, InitSpace)]
pub struct PrizeEntry {
    pub bump: u8,
    /// A [`PrizeKind`]. It is a seed too, so an address can have one entry
    /// per kind and each says what it admits.
    pub kind: u8,
    /// What the entry admits, read according to `kind`. Also a seed.
    pub address: Pubkey,
    /// Cluster time of `allowlist_add`.
    pub added_at: i64,
    /// Zero. Room for a per-prize policy.
    pub _reserved: [u8; 32],
}

impl PrizeEntry {
    pub const SPACE: usize = 8 + Self::INIT_SPACE;

    pub fn kind(&self) -> Result<PrizeKind> {
        PrizeKind::try_from(self.kind)
    }

    pub fn find_address(kind: PrizeKind, address: &Pubkey) -> (Pubkey, u8) {
        Pubkey::find_program_address(&[PRIZE_SEED, &[kind.into()], address.as_ref()], &crate::ID)
    }

    /// The entry `allowlist_add` writes. The caller has checked that the
    /// account at `address` fits `kind`.
    pub fn new(bump: u8, kind: PrizeKind, address: Pubkey, added_at: i64) -> Self {
        Self {
            bump,
            kind: kind.into(),
            address,
            added_at,
            _reserved: [0; 32],
        }
    }

    /// Whether the entry admits a token as a prize, which `create_raffle`
    /// requires of the entry it is given (registries §5). The token is
    /// `mint`, with the `decimals` and the `supply` the Token program has for
    /// it. `collection` is what the mint's Token Metadata names as its
    /// collection, with that collection's verification, and `None` when it
    /// names none. Only a `Collection` entry reads it.
    ///
    /// - `Mint`: that mint, and no other. Whether it is an NFT or a fungible
    ///   token is the authority's call when it lists the mint.
    /// - `Collection`: an NFT of that collection. Its metadata names the
    ///   collection with the verified flag set, and the mint is an NFT's:
    ///   one token, no decimals.
    /// - `CoreCollection`: no token. It admits Core assets, which have no
    ///   mint (PIG-142).
    ///
    /// A key that anyone can write into their own metadata is no membership,
    /// so an unverified collection has its own error: it tells a look-alike
    /// from a prize of another collection.
    ///
    /// The flag is Token Metadata's word, and the whole of what is asked.
    /// It sets the flag when the collection's authority verifies an NFT, and
    /// copies it onto each edition printed from one. So a print of a verified
    /// NFT is admitted like the NFT itself.
    pub fn admits_token(
        &self,
        mint: &Pubkey,
        decimals: u8,
        supply: u64,
        collection: Option<&Collection>,
    ) -> Result<()> {
        match self.kind()? {
            PrizeKind::Mint => {
                require_keys_eq!(self.address, *mint, RaffleError::PrizeNotAllowlisted);
            }
            PrizeKind::Collection => {
                let collection = collection.ok_or(RaffleError::PrizeNotAllowlisted)?;
                require_keys_eq!(
                    self.address,
                    collection.key,
                    RaffleError::PrizeNotAllowlisted
                );
                require!(collection.verified, RaffleError::PrizeCollectionUnverified);
                require!(decimals == 0 && supply == 1, RaffleError::PrizeNotNft);
            }
            PrizeKind::CoreCollection => return err!(RaffleError::PrizeNotAllowlisted),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::state::testing::{assert_enum, assert_error, assert_layout, field, key},
        anchor_lang::solana_program::{program_option::COption, system_program},
    };

    const NOW: i64 = 1_794_000_000;

    /// The entry of `kind` for the address `key(1)`.
    fn entry(kind: PrizeKind) -> PrizeEntry {
        PrizeEntry::new(252, kind, key(1), NOW)
    }

    /// What a mint's metadata names as its collection.
    fn collection(key: Pubkey, verified: bool) -> Collection {
        Collection { verified, key }
    }

    /// A mint's account data, as the Token program packs it.
    fn mint(decimals: u8, is_initialized: bool) -> Vec<u8> {
        let mut data = vec![0; spl_token::state::Mint::LEN];
        spl_token::state::Mint {
            mint_authority: COption::Some(key(1)),
            supply: 1,
            decimals,
            is_initialized,
            freeze_authority: COption::None,
        }
        .pack_into_slice(&mut data);
        data
    }

    /// A token account's data: the token program's too, and no mint.
    fn token_account() -> Vec<u8> {
        let mut data = vec![0; spl_token::state::Account::LEN];
        spl_token::state::Account {
            mint: key(1),
            owner: key(2),
            amount: 1,
            state: spl_token::state::AccountState::Initialized,
            ..spl_token::state::Account::default()
        }
        .pack_into_slice(&mut data);
        data
    }

    /// The start of an mpl-core account: its key, then what the key heads.
    fn core(key: Key) -> Vec<u8> {
        let mut data = vec![key as u8];
        data.extend([7; 64]);
        data
    }

    /// What neither `Collection` nor `Mint` names: a wallet, an address with
    /// nothing at it, what the token program owns that isn't an initialized
    /// mint, and a mint's bytes under any other program.
    fn fits_no_token_kind() -> Vec<(Pubkey, Vec<u8>)> {
        let mut too_long = mint(0, true);
        too_long.push(0);
        vec![
            (system_program::ID, Vec::new()),
            (spl_token::ID, Vec::new()),
            (spl_token::ID, mint(0, false)),
            (spl_token::ID, token_account()),
            (spl_token::ID, mint(0, true)[..81].to_vec()),
            (spl_token::ID, too_long),
            // Token-2022 keeps a plain mint in the same bytes (registries
            // RD10).
            (anchor_spl::token_2022::ID, mint(0, true)),
            (mpl_core::ID, mint(0, true)),
            (mpl_core::ID, core(Key::CollectionV1)),
        ]
    }

    #[test]
    fn prize_entry_serializes_to_the_registries_layout() {
        let entry = PrizeEntry {
            bump: 252,
            kind: PrizeKind::CoreCollection.into(),
            address: Pubkey::new_from_array([1; 32]),
            added_at: 1_794_000_000,
            _reserved: [0; 32],
        };

        assert_layout(
            "PrizeEntry",
            &entry,
            &[
                field!(entry.bump: u8),
                field!(entry.kind: u8),
                field!(entry.address: Pubkey),
                field!(entry.added_at: i64),
                field!(entry._reserved: [u8; 32]),
            ],
            PrizeEntry::SPACE,
        );
        // The size the registries design fixes.
        assert_eq!(PrizeEntry::SPACE, 82);
        assert_eq!(entry.kind().unwrap(), PrizeKind::CoreCollection);
    }

    #[test]
    fn prize_kind_bytes_are_stable() {
        // 3 is kept for a single Core asset, and isn't valid yet.
        assert_enum("PrizeKind", PrizeKind::ALL, &[0, 1, 2]);
    }

    #[test]
    fn prize_entry_address_derives_from_the_kind_and_the_address() {
        let address = Pubkey::new_from_array([7; 32]);
        let (collection, _) = PrizeEntry::find_address(PrizeKind::Collection, &address);
        let (mint, _) = PrizeEntry::find_address(PrizeKind::Mint, &address);

        assert_eq!(
            collection,
            Pubkey::find_program_address(&[b"prize", &[0], address.as_ref()], &crate::ID).0
        );
        assert_eq!(
            mint,
            Pubkey::find_program_address(&[b"prize", &[1], address.as_ref()], &crate::ID).0
        );
        assert_ne!(collection, mint);
    }

    #[test]
    fn a_new_entry_holds_what_it_is_given_and_nothing_reserved() {
        for &kind in PrizeKind::ALL {
            let entry = PrizeEntry::new(252, kind, key(1), 1_794_000_000);

            assert_eq!(
                entry,
                PrizeEntry {
                    bump: 252,
                    kind: kind.into(),
                    address: key(1),
                    added_at: 1_794_000_000,
                    _reserved: [0; 32],
                }
            );
            assert_eq!(entry.kind().unwrap(), kind);
        }
    }

    /// A single NFT, or a fungible token: SOL prizes are wSOL, with nine
    /// decimals.
    #[test]
    fn a_mint_entry_names_any_initialized_mint_of_the_token_program() {
        for decimals in [0, 6, 9, u8::MAX] {
            assert!(
                PrizeKind::Mint.fits(&spl_token::ID, &mint(decimals, true)),
                "{decimals}"
            );
        }
        for (owner, data) in fits_no_token_kind() {
            assert!(!PrizeKind::Mint.fits(&owner, &data), "{owner} {data:?}");
        }
    }

    /// A collection is named by its collection NFT's mint, and an NFT's mint
    /// has no decimals.
    #[test]
    fn a_collection_entry_names_a_mint_without_decimals() {
        assert!(PrizeKind::Collection.fits(&spl_token::ID, &mint(0, true)));

        for decimals in [1, 6, 9, u8::MAX] {
            assert!(
                !PrizeKind::Collection.fits(&spl_token::ID, &mint(decimals, true)),
                "{decimals}"
            );
        }
        for (owner, data) in fits_no_token_kind() {
            assert!(
                !PrizeKind::Collection.fits(&owner, &data),
                "{owner} {data:?}"
            );
        }
    }

    #[test]
    fn a_core_collection_entry_names_a_collection_of_mpl_core() {
        assert!(PrizeKind::CoreCollection.fits(&mpl_core::ID, &core(Key::CollectionV1)));

        // An asset of the collection isn't the collection, nor is any other
        // account mpl-core keeps.
        for other in [
            Key::Uninitialized,
            Key::AssetV1,
            Key::HashedAssetV1,
            Key::PluginHeaderV1,
            Key::PluginRegistryV1,
            Key::GroupV1,
        ] {
            assert!(
                !PrizeKind::CoreCollection.fits(&mpl_core::ID, &core(other)),
                "{other:?}"
            );
        }
        // A collection's bytes under another program, an account without
        // data, and a mint.
        for (owner, data) in [
            (spl_token::ID, core(Key::CollectionV1)),
            (system_program::ID, core(Key::CollectionV1)),
            (mpl_core::ID, Vec::new()),
            (system_program::ID, Vec::new()),
            (spl_token::ID, mint(0, true)),
        ] {
            assert!(
                !PrizeKind::CoreCollection.fits(&owner, &data),
                "{owner} {data:?}"
            );
        }
    }

    /// A `Mint` entry is for one mint: a 1/1, or a token of any decimals and
    /// supply, in any amount. What its metadata says doesn't matter.
    #[test]
    fn a_mint_entry_admits_its_mint_and_no_other() {
        let entry = entry(PrizeKind::Mint);

        for (decimals, supply) in [(0, 1), (0, 5_000), (6, 1_000_000_000), (9, u64::MAX)] {
            for collection in [None, Some(collection(key(2), true))] {
                entry
                    .admits_token(&key(1), decimals, supply, collection.as_ref())
                    .unwrap();
            }
        }
        // Another mint, even one whose verified collection is the entry's
        // address: a `Mint` entry isn't a collection's.
        for collection in [None, Some(collection(key(1), true))] {
            assert_error(
                entry.admits_token(&key(3), 0, 1, collection.as_ref()),
                RaffleError::PrizeNotAllowlisted,
            );
        }
    }

    #[test]
    fn a_collection_entry_admits_a_verified_nft_of_its_collection() {
        let entry = entry(PrizeKind::Collection);

        // Any mint, as long as its metadata names the collection, verified.
        for mint in [key(2), key(3)] {
            entry
                .admits_token(&mint, 0, 1, Some(&collection(key(1), true)))
                .unwrap();
        }
    }

    #[test]
    fn a_collection_entry_refuses_what_is_not_of_its_collection() {
        let entry = entry(PrizeKind::Collection);

        // No collection, and another one's NFT, verified or not.
        for collection in [
            None,
            Some(collection(key(4), true)),
            Some(collection(key(4), false)),
        ] {
            assert_error(
                entry.admits_token(&key(2), 0, 1, collection.as_ref()),
                RaffleError::PrizeNotAllowlisted,
            );
        }
        // The collection's own NFT is named by the entry, and is in no
        // collection itself: the entry admits the members, not the mint.
        assert_error(
            entry.admits_token(&key(1), 0, 1, None),
            RaffleError::PrizeNotAllowlisted,
        );
    }

    /// Anyone can write a collection's key into the metadata of a mint of
    /// their own. Token Metadata sets the flag, and not on a holder's word.
    #[test]
    fn a_collection_entry_refuses_a_look_alike_that_the_collection_has_not_verified() {
        let entry = entry(PrizeKind::Collection);

        assert_error(
            entry.admits_token(&key(2), 0, 1, Some(&collection(key(1), false))),
            RaffleError::PrizeCollectionUnverified,
        );
    }

    /// A collection can verify a fungible asset too. An NFT's mint has one
    /// token and no decimals.
    #[test]
    fn a_collection_entry_admits_only_an_nft() {
        let entry = entry(PrizeKind::Collection);
        let verified = collection(key(1), true);

        for (decimals, supply) in [(0, 0), (0, 2), (0, 5_000), (6, 1), (9, 1_000_000_000)] {
            assert_error(
                entry.admits_token(&key(2), decimals, supply, Some(&verified)),
                RaffleError::PrizeNotNft,
            );
        }
        // The membership comes first: what isn't of the collection is
        // refused as that, whatever its mint is.
        assert_error(
            entry.admits_token(&key(2), 6, 5_000, None),
            RaffleError::PrizeNotAllowlisted,
        );
        assert_error(
            entry.admits_token(&key(2), 6, 5_000, Some(&collection(key(1), false))),
            RaffleError::PrizeCollectionUnverified,
        );
    }

    /// A Core collection's assets have no mint, so its entry admits no
    /// token: not even one that names it in every way a token can.
    #[test]
    fn a_core_collection_entry_admits_no_token() {
        let entry = entry(PrizeKind::CoreCollection);

        for collection in [None, Some(collection(key(1), true))] {
            for mint in [key(1), key(2)] {
                assert_error(
                    entry.admits_token(&mint, 0, 1, collection.as_ref()),
                    RaffleError::PrizeNotAllowlisted,
                );
            }
        }
    }

    /// An entry holds a kind the program knows: `allowlist_add` writes no
    /// other. One that didn't would admit nothing.
    #[test]
    fn an_entry_of_an_unknown_kind_admits_nothing() {
        let entry = PrizeEntry {
            kind: 3,
            ..entry(PrizeKind::Mint)
        };

        assert_error(
            entry.admits_token(&key(1), 0, 1, Some(&collection(key(1), true))),
            RaffleError::InvalidPrizeKind,
        );
    }

    /// mpl-core writes an account's key as its first byte: Borsh's index of
    /// the variant, which is what the check compares.
    #[test]
    fn mpl_core_keys_a_collection_as_five() {
        assert_eq!(Key::CollectionV1 as u8, 5);
        assert_eq!(Key::AssetV1 as u8, 1);
    }
}
