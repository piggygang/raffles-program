use {
    super::is_padded_text,
    crate::error::RaffleError,
    anchor_lang::{prelude::*, solana_program::program_pack::Pack},
    anchor_spl::{
        metadata::mpl_token_metadata::{
            self,
            types::{Key, TokenStandard},
        },
        token::spl_token,
    },
};

byte_enum! {
    /// How a `MembershipRule` recognises a Piggy (holder-proof §4). Byte 2 is
    /// kept for a rule on a certified Token Metadata collection.
    pub enum RuleKind, InvalidRuleKind {
        /// A Token Metadata NFT with the rule's creator verified, and the
        /// rule's update authority and symbol.
        TmCreator = 0,
        /// A Metaplex Core asset whose update authority is the rule's
        /// collection.
        CoreCollection = 1,
    }
}

/// The test that makes an NFT a Piggy of one collection (spec D19).
///
/// A flat record of 75 bytes rather than a Rust enum, whose Borsh size would
/// vary: `Config` and every `Raffle` hold three, and stay fixed-size.
#[derive(
    AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default, PartialEq, Eq, InitSpace,
)]
pub struct MembershipRule {
    /// A [`RuleKind`].
    pub kind: u8,
    /// `TmCreator`: the verified creator. `CoreCollection`: the collection.
    pub address: Pubkey,
    /// `TmCreator`: the metadata update authority. `CoreCollection`: zero.
    pub update_authority: Pubkey,
    /// `TmCreator`: the symbol, padded with zero bytes. `CoreCollection`:
    /// zero.
    pub symbol: [u8; MembershipRule::SYMBOL_LEN],
}

impl MembershipRule {
    /// Token Metadata's longest symbol.
    pub const SYMBOL_LEN: usize = 10;

    pub fn kind(&self) -> Result<RuleKind> {
        RuleKind::try_from(self.kind)
    }

    /// What a rule has to pass before `Config` takes it (holder-proof §5).
    /// The program can't tell whether the addresses are the Piggy
    /// collections: the authority vouches for that.
    ///
    /// - The kind is one the program knows, and the address isn't zero.
    /// - `TmCreator`: an update authority, and a symbol Token Metadata could
    ///   hold, written the one way a claim compares it.
    /// - `CoreCollection`: neither. A field the kind doesn't read stays zero,
    ///   so two rules that admit the same NFTs are the same bytes.
    pub fn validate(&self) -> Result<()> {
        let kind = self.kind()?;
        require!(
            self.address != Pubkey::default(),
            RaffleError::InvalidRuleAddress
        );
        match kind {
            RuleKind::TmCreator => {
                require!(
                    self.update_authority != Pubkey::default(),
                    RaffleError::InvalidRuleUpdateAuthority
                );
                // Token Metadata's symbol is a string, so anything else could
                // never match an NFT.
                require!(is_padded_text(&self.symbol), RaffleError::InvalidRuleSymbol);
            }
            RuleKind::CoreCollection => {
                require!(
                    self.update_authority == Pubkey::default(),
                    RaffleError::InvalidRuleUpdateAuthority
                );
                require!(
                    self.symbol == [0; Self::SYMBOL_LEN],
                    RaffleError::InvalidRuleSymbol
                );
            }
        }
        Ok(())
    }

    /// Whether the rule admits an NFT of Token Metadata's as a Piggy that
    /// `holder` holds, which `claim_entries` requires of each NFT claimed
    /// under a `TmCreator` rule (holder-proof §4). `token` is the account in
    /// the place of the holder's token account and `metadata` the one in the
    /// place of the NFT's metadata: of each, the program that owns it and the
    /// data it holds. Returns the NFT's mint, which the token account names:
    /// a claim isn't passed the mint itself.
    ///
    /// - The holder holds the NFT: `token` is a token account of the classic
    ///   Token program, `holder`'s own, with exactly one token in it.
    /// - And controls it alone: the account isn't frozen, and no delegate can
    ///   move the token. An NFT that is listed or staked that way stays in
    ///   its owner's account, and still doesn't count (spec §6, E-E4).
    /// - The metadata is that mint's: an account of Token Metadata's that it
    ///   keys as a metadata account, and that names the mint. Token Metadata
    ///   creates a mint's metadata at one address and writes the mint into
    ///   it, so those three bind the account to the mint without deriving
    ///   the address.
    /// - The rule holds: the metadata's update authority is the rule's, its
    ///   symbol is the rule's, and one of its creators is the rule's,
    ///   verified.
    /// - The NFT is no print of another.
    ///
    /// Only the verified flag takes the creator's signature. The update
    /// authority and the symbol tell that creator's collections apart: a
    /// look-alike has both for the asking, and fails on the flag.
    ///
    /// A print is the one NFT that has the flag without the signature. Token
    /// Metadata copies an NFT's creators, verified or not, onto every edition
    /// that its holder prints from it, and takes any address as the print's
    /// update authority. So a print of a Piggy would have all that the rule
    /// asks, under a mint of its own. Token Metadata gives every print the
    /// token standard of an edition, which is what refuses it here. Whether
    /// a Piggy can be printed at all is then no question the program has to
    /// ask.
    ///
    /// Nothing else of the metadata is read. No Piggy has a collection, 5,024
    /// of them have no token standard, which is no edition's, and their
    /// accounts come in two sizes (holder-proof §3).
    ///
    /// Only a `TmCreator` rule admits a token. A `CoreCollection` rule names
    /// a collection of Core assets, which have neither a token account nor
    /// Token Metadata.
    pub fn admits_token(
        &self,
        holder: &Pubkey,
        token: (&Pubkey, &[u8]),
        metadata: (&Pubkey, &[u8]),
    ) -> Result<Pubkey> {
        require!(
            self.kind()? == RuleKind::TmCreator,
            RaffleError::MembershipRuleNotMet
        );

        // `unpack` takes exactly a token account's bytes, with a state other
        // than uninitialized: a mint is shorter, and a Token-2022 account
        // another program's.
        let (token_program, token_data) = token;
        let token = (*token_program == spl_token::ID)
            .then(|| spl_token::state::Account::unpack(token_data).ok())
            .flatten()
            .ok_or(RaffleError::InvalidTokenAccount)?;
        require_keys_eq!(token.owner, *holder, RaffleError::NftNotHeld);
        require_eq!(token.amount, 1, RaffleError::NftNotHeld);
        // A delegate without an allowance moves nothing.
        require!(
            !token.is_frozen() && (token.delegate.is_none() || token.delegated_amount == 0),
            RaffleError::NftDelegatedOrFrozen
        );

        let (metadata_program, metadata_data) = metadata;
        let metadata = (*metadata_program == mpl_token_metadata::ID)
            .then(|| MetadataPrefix::read(metadata_data))
            .flatten()
            .filter(|metadata| metadata.mint == token.mint.as_ref())
            .ok_or(RaffleError::InvalidNftMetadata)?;
        require!(
            metadata.update_authority == self.update_authority.as_ref()
                && without_padding(metadata.symbol) == without_padding(&self.symbol)
                && metadata.has_verified_creator(&self.address)
                && !metadata.is_print(),
            RaffleError::MembershipRuleNotMet
        );
        Ok(token.mint)
    }
}

/// What a `TmCreator` rule reads of a Token Metadata account: its fields up
/// to and including `token_standard`, where Borsh has them (holder-proof
/// §4).
///
/// The fields are read where the lengths before them put them, and not at
/// fixed offsets: every Piggy's strings are padded to their longest today,
/// and Token Metadata doesn't promise that a later update keeps the padding.
/// Nothing after `token_standard` is read, so whatever Token Metadata holds
/// there can't matter.
///
/// Each field is a slice of the account's own data. Nothing is copied or
/// allocated, so a length that the data doesn't back is a failed read, and
/// never a request for memory.
struct MetadataPrefix<'a> {
    update_authority: &'a [u8],
    mint: &'a [u8],
    /// As Token Metadata holds it: with or without zero bytes at its end.
    symbol: &'a [u8],
    /// The creators one after the other, `CREATOR_LEN` bytes each.
    creators: &'a [u8],
    /// A `TokenStandard`'s byte. Metadata from before Token Metadata had
    /// token standards has none: zero bytes are where the field came to be.
    token_standard: Option<u8>,
}

impl<'a> MetadataPrefix<'a> {
    /// A creator: its address, its verified flag and its share.
    const CREATOR_LEN: usize = 34;

    /// `data` as a metadata account's. `None` unless it starts with the key
    /// of one and holds every field through `token_standard` whole.
    ///
    /// Token Metadata keeps the metadata account of a burned NFT as a single
    /// byte, and owns accounts of other kinds, each with a key of its own.
    /// None of them reads as metadata.
    fn read(data: &'a [u8]) -> Option<Self> {
        let mut rest = data;
        if take(&mut rest, 1)? != [Key::MetadataV1 as u8] {
            return None;
        }
        let update_authority = take(&mut rest, 32)?;
        let mint = take(&mut rest, 32)?;
        let _name = take_prefixed(&mut rest)?;
        let symbol = take_prefixed(&mut rest)?;
        let _uri = take_prefixed(&mut rest)?;
        let _seller_fee_basis_points = take(&mut rest, 2)?;
        // An option is one byte, 0 for none and 1 for a value. The list is
        // its count, then the creators.
        let creators = match take(&mut rest, 1)? {
            [0] => &[],
            [1] => {
                let count = take_len(&mut rest)?;
                take(&mut rest, count.checked_mul(Self::CREATOR_LEN)?)?
            }
            _ => return None,
        };
        let _primary_sale_happened = take(&mut rest, 1)?;
        let _is_mutable = take(&mut rest, 1)?;
        let _edition_nonce = take_option(&mut rest)?;
        let token_standard = take_option(&mut rest)?;
        Some(Self {
            update_authority,
            mint,
            symbol,
            creators,
            token_standard,
        })
    }

    /// Whether `creator` is among the creators with its verified flag set,
    /// at whatever place. Token Metadata sets the flag only with that
    /// creator's signature.
    fn has_verified_creator(&self, creator: &Pubkey) -> bool {
        self.creators.chunks_exact(Self::CREATOR_LEN).any(|entry| {
            let (address, rest) = entry.split_at(32);
            address == creator.as_ref() && rest.first() == Some(&1)
        })
    }

    /// Whether the NFT is a print: an edition that the holder of another NFT
    /// printed from it. Token Metadata gives a print the token standard of
    /// an edition when it creates one, and has no instruction that takes it
    /// off again.
    fn is_print(&self) -> bool {
        const EDITIONS: [u8; 2] = [
            TokenStandard::NonFungibleEdition as u8,
            TokenStandard::ProgrammableNonFungibleEdition as u8,
        ];
        self.token_standard
            .is_some_and(|standard| EDITIONS.contains(&standard))
    }
}

/// The next `len` bytes of `rest`, which then starts after them. `None` when
/// `rest` is shorter.
fn take<'a>(rest: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (taken, after) = rest.split_at_checked(len)?;
    *rest = after;
    Some(taken)
}

/// The length Borsh puts in front of a string or a list: a `u32`.
fn take_len(rest: &mut &[u8]) -> Option<usize> {
    let bytes = take(rest, 4)?.first_chunk::<4>()?;
    usize::try_from(u32::from_le_bytes(*bytes)).ok()
}

/// A string as Borsh writes it: its length, then that many bytes.
fn take_prefixed<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = take_len(rest)?;
    take(rest, len)
}

/// An optional byte as Borsh writes it: 0 for none, or 1 and then the byte.
/// `None` when `rest` starts with neither.
fn take_option(rest: &mut &[u8]) -> Option<Option<u8>> {
    match take(rest, 1)? {
        [0] => Some(None),
        [1] => take(rest, 1)?.first().copied().map(Some),
        _ => None,
    }
}

/// `bytes` without the zero bytes at their end: a symbol as a rule holds it
/// and as Token Metadata pads it compare as the text they are.
fn without_padding(bytes: &[u8]) -> &[u8] {
    let len = bytes
        .iter()
        .rposition(|&byte| byte != 0)
        .map_or(0, |last| last + 1);
    bytes.get(..len).unwrap_or(bytes)
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::state::testing::{assert_enum, assert_error, assert_record, field, key},
        anchor_lang::solana_program::{program_option::COption, system_program},
        anchor_spl::{
            metadata::mpl_token_metadata::{
                accounts::Metadata,
                types::{Creator, TokenStandard},
            },
            token::spl_token::state::{Account as TokenAccount, AccountState, Mint},
        },
    };

    /// A Token Metadata rule with `symbol`, padded with zero bytes.
    fn tm_rule(symbol: &[u8]) -> MembershipRule {
        let mut padded = [0; MembershipRule::SYMBOL_LEN];
        padded[..symbol.len()].copy_from_slice(symbol);
        MembershipRule {
            kind: RuleKind::TmCreator.into(),
            address: key(1),
            update_authority: key(2),
            symbol: padded,
        }
    }

    fn core_rule() -> MembershipRule {
        MembershipRule {
            kind: RuleKind::CoreCollection.into(),
            address: key(3),
            ..MembershipRule::default()
        }
    }

    #[test]
    fn the_rules_of_the_piggy_collections_are_valid() {
        tm_rule(b"PSG").validate().unwrap();
        tm_rule(b"PGG").validate().unwrap();
        core_rule().validate().unwrap();
    }

    #[test]
    fn a_rule_of_a_kind_the_program_does_not_know_is_refused() {
        // 2 is kept for the certified-collection rule, which isn't built.
        for kind in [2, 3, 255] {
            let rule = MembershipRule {
                kind,
                ..tm_rule(b"PSG")
            };

            assert_error(rule.validate(), RaffleError::InvalidRuleKind);
        }
    }

    #[test]
    fn a_rule_needs_an_address() {
        for rule in [tm_rule(b"PSG"), core_rule()] {
            let rule = MembershipRule {
                address: Pubkey::default(),
                ..rule
            };

            assert_error(rule.validate(), RaffleError::InvalidRuleAddress);
        }
    }

    #[test]
    fn a_token_metadata_rule_needs_an_update_authority() {
        let rule = MembershipRule {
            update_authority: Pubkey::default(),
            ..tm_rule(b"PSG")
        };

        assert_error(rule.validate(), RaffleError::InvalidRuleUpdateAuthority);
    }

    #[test]
    fn a_token_metadata_symbol_is_one_to_ten_bytes() {
        tm_rule(b"P").validate().unwrap();
        // Token Metadata's longest: no padding is left.
        tm_rule(b"PIGGYGANGS").validate().unwrap();
        // Two bytes each in UTF-8.
        tm_rule("ŠČŽ".as_bytes()).validate().unwrap();

        assert_error(tm_rule(b"").validate(), RaffleError::InvalidRuleSymbol);
    }

    /// A claim compares the NFT's symbol, without its trailing zero bytes,
    /// with the rule's. A rule with a zero byte inside its symbol would
    /// compare differently from how it reads.
    #[test]
    fn a_token_metadata_symbol_has_no_zero_byte_before_its_padding() {
        for symbol in [&b"\0PSG"[..], b"P\0G", b"PS\0\0G", b"\0\0\0\0\0\0\0\0\0G"] {
            assert_error(tm_rule(symbol).validate(), RaffleError::InvalidRuleSymbol);
        }
    }

    #[test]
    fn a_token_metadata_symbol_is_utf8() {
        // A lone continuation byte, and a two-byte character cut in half.
        for symbol in [&[0x80][..], &[b'P', 0xc5]] {
            assert_error(tm_rule(symbol).validate(), RaffleError::InvalidRuleSymbol);
        }
    }

    /// Otherwise two Core rules for one collection could differ in bytes the
    /// claim never reads, pass as two rules, and fill two Full Gang bits.
    #[test]
    fn a_core_rule_has_no_update_authority_and_no_symbol() {
        let with_update_authority = MembershipRule {
            update_authority: key(2),
            ..core_rule()
        };
        let with_symbol = MembershipRule {
            symbol: *b"PG\0\0\0\0\0\0\0\0",
            ..core_rule()
        };

        assert_error(
            with_update_authority.validate(),
            RaffleError::InvalidRuleUpdateAuthority,
        );
        assert_error(with_symbol.validate(), RaffleError::InvalidRuleSymbol);
    }

    #[test]
    fn membership_rule_is_the_holder_proof_layout() {
        let rule = MembershipRule {
            kind: RuleKind::TmCreator.into(),
            address: Pubkey::new_from_array([1; 32]),
            update_authority: Pubkey::new_from_array([2; 32]),
            symbol: *b"PSG\0\0\0\0\0\0\0",
        };

        assert_record(
            "MembershipRule",
            &rule,
            &[
                field!(rule.kind: u8),
                field!(rule.address: Pubkey),
                field!(rule.update_authority: Pubkey),
                field!(rule.symbol: [u8; 10]),
            ],
            MembershipRule::INIT_SPACE,
        );
        assert_eq!(MembershipRule::INIT_SPACE, 75);
    }

    #[test]
    fn rule_kind_bytes_are_stable() {
        // 2 is kept for the certified-collection rule, and isn't valid yet.
        assert_enum("RuleKind", RuleKind::ALL, &[0, 1]);
    }

    // What `admits_token` is asked about: one Piggy, the mint `MINT`, in the
    // hands of `HOLDER`. Each test changes what it is about.

    const HOLDER: Pubkey = Pubkey::new_from_array([9; 32]);
    const MINT: Pubkey = Pubkey::new_from_array([8; 32]);
    /// The size of nearly every Piggy's metadata account, and of the rest
    /// (holder-proof §3).
    const METADATA_LEN: usize = 607;
    const LONGER_METADATA_LEN: usize = 679;

    /// `text` with zero bytes up to `len`: how Token Metadata padded a name,
    /// a symbol and a URI when the Piggies were minted.
    fn padded(text: &str, len: usize) -> String {
        let mut padded = text.to_owned();
        padded.extend(std::iter::repeat_n('\0', len - text.len()));
        padded
    }

    fn creator(address: Pubkey, verified: bool, share: u8) -> Creator {
        Creator {
            address,
            verified,
            share,
        }
    }

    /// The metadata of a Piggy of `tm_rule(symbol)`, as mainnet's are
    /// (holder-proof §3): the rule's creator first, verified and without a
    /// share, then the update authority, unverified and with all of it. No
    /// collection, and every string padded.
    fn piggy(symbol: &str) -> Metadata {
        Metadata {
            key: Key::MetadataV1,
            update_authority: key(2),
            mint: MINT,
            name: padded("Piggy Sol Gang #6545", 32),
            symbol: padded(symbol, MembershipRule::SYMBOL_LEN),
            uri: padded("https://cdn.piggygang.com/meta/6545.json", 200),
            seller_fee_basis_points: 500,
            creators: Some(vec![creator(key(1), true, 0), creator(key(2), false, 100)]),
            primary_sale_happened: true,
            is_mutable: true,
            edition_nonce: Some(254),
            token_standard: Some(TokenStandard::NonFungible),
            collection: None,
            uses: None,
            collection_details: None,
            programmable_config: None,
        }
    }

    /// `metadata` as its account holds it: Borsh, then zero bytes up to the
    /// account's `len`.
    fn stored(metadata: &Metadata, len: usize) -> Vec<u8> {
        let mut data = Vec::new();
        metadata.serialize(&mut data).unwrap();
        assert!(data.len() <= len, "{} bytes", data.len());
        data.resize(len, 0);
        data
    }

    /// Where `creators` ends in the account of `metadata`.
    fn creators_end(metadata: &Metadata) -> usize {
        let creators = metadata.creators.as_ref().map_or(0, |creators| {
            4 + creators.len() * MetadataPrefix::CREATOR_LEN
        });
        (1 + 32 + 32)
            + (4 + metadata.name.len())
            + (4 + metadata.symbol.len())
            + (4 + metadata.uri.len())
            + 2
            + (1 + creators)
    }

    /// Where `token_standard` ends in the account of `metadata`: the last
    /// byte a rule reads. After the creators come two flags, then the edition
    /// nonce and the token standard, each one byte and one more for a value.
    fn prefix_len(metadata: &Metadata) -> usize {
        creators_end(metadata)
            + 2
            + (1 + usize::from(metadata.edition_nonce.is_some()))
            + (1 + usize::from(metadata.token_standard.is_some()))
    }

    /// The holder's token account for the Piggy: its one token, and nothing
    /// else about it set.
    fn held() -> TokenAccount {
        TokenAccount {
            mint: MINT,
            owner: HOLDER,
            amount: 1,
            state: AccountState::Initialized,
            ..TokenAccount::default()
        }
    }

    fn packed(account: &TokenAccount) -> Vec<u8> {
        let mut data = vec![0; TokenAccount::LEN];
        account.pack_into_slice(&mut data);
        data
    }

    /// `rule` asked about the Piggy with this token account and this
    /// metadata, each under the program that keeps such an account.
    fn admits(rule: &MembershipRule, token: &TokenAccount, metadata: &Metadata) -> Result<Pubkey> {
        rule.admits_token(
            &HOLDER,
            (&spl_token::ID, &packed(token)),
            (&mpl_token_metadata::ID, &stored(metadata, METADATA_LEN)),
        )
    }

    /// `rule` asked about the held Piggy, with `data` in the place of its
    /// metadata.
    fn admits_metadata(rule: &MembershipRule, data: &[u8]) -> Result<Pubkey> {
        rule.admits_token(
            &HOLDER,
            (&spl_token::ID, &packed(&held())),
            (&mpl_token_metadata::ID, data),
        )
    }

    #[test]
    fn a_rule_admits_a_piggy_of_its_collection_that_the_holder_holds() {
        // The mint comes back: the token account names it.
        assert_eq!(
            admits(&tm_rule(b"PSG"), &held(), &piggy("PSG")).unwrap(),
            MINT
        );
        assert_eq!(
            admits(&tm_rule(b"PGG"), &held(), &piggy("PGG")).unwrap(),
            MINT
        );
    }

    /// SOL Gang and Girl Gang share their creator and their update
    /// authority (holder-proof §5): the symbol is what puts a Piggy under
    /// one rule, and under one bit of the Full Gang set.
    #[test]
    fn the_symbol_tells_the_collections_of_one_creator_apart() {
        assert_error(
            admits(&tm_rule(b"PGG"), &held(), &piggy("PSG")),
            RaffleError::MembershipRuleNotMet,
        );
        assert_error(
            admits(&tm_rule(b"PSG"), &held(), &piggy("PGG")),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// The symbol is compared as text. Token Metadata padded it when the
    /// Piggies were minted, and doesn't promise to keep the padding
    /// (holder-proof §4).
    #[test]
    fn a_symbol_is_the_rules_with_or_without_its_padding() {
        let rule = tm_rule(b"PSG");
        for symbol in ["PSG", "PSG\0", "PSG\0\0\0\0\0\0\0"] {
            let metadata = Metadata {
                symbol: symbol.into(),
                ..piggy("PSG")
            };
            assert_eq!(
                admits(&rule, &held(), &metadata).unwrap(),
                MINT,
                "{symbol:?}"
            );
        }
        // A rule whose symbol fills all ten bytes has no padding of its own.
        let longest = Metadata {
            symbol: "PIGGYGANGS".into(),
            ..piggy("PSG")
        };
        admits(&tm_rule(b"PIGGYGANGS"), &held(), &longest).unwrap();

        // Exact, and case-sensitive: nothing but the zero bytes at the end
        // is left out.
        for symbol in [
            "", "PS", "PSGX", "psg", " PSG", "PSG ", "PSG\0X", "\0PSG", "HPSG",
        ] {
            let metadata = Metadata {
                symbol: symbol.into(),
                ..piggy("PSG")
            };
            assert_error(
                admits(&rule, &held(), &metadata),
                RaffleError::MembershipRuleNotMet,
            );
        }
        assert_error(
            admits(&tm_rule(b"PIGGYGANGS"), &held(), &piggy("PIGGYGANG")),
            RaffleError::MembershipRuleNotMet,
        );
    }

    #[test]
    fn without_padding_drops_only_the_zero_bytes_at_the_end() {
        assert_eq!(without_padding(b"PSG\0\0\0\0\0\0\0"), b"PSG");
        assert_eq!(without_padding(b"PSG"), b"PSG");
        assert_eq!(without_padding(b"P\0G\0"), b"P\0G");
        assert_eq!(without_padding(b"\0PSG"), b"\0PSG");
        assert_eq!(without_padding(b"\0\0"), b"");
        assert_eq!(without_padding(b""), b"");
    }

    /// Anyone can hand an update authority to any address, so it proves
    /// nothing by itself. It keeps the creator's other pieces out, such as
    /// Honorary Piggy 1, which is under the creator's own key (holder-proof
    /// §3).
    #[test]
    fn a_piggy_has_the_rules_update_authority() {
        let rule = tm_rule(b"PSG");
        for update_authority in [key(1), key(7), Pubkey::default()] {
            let metadata = Metadata {
                update_authority,
                ..piggy("PSG")
            };
            assert_error(
                admits(&rule, &held(), &metadata),
                RaffleError::MembershipRuleNotMet,
            );
        }
        // The Honorary: the creator verified, as its own update authority
        // and with a symbol of its own.
        let honorary = Metadata {
            update_authority: key(1),
            creators: Some(vec![creator(key(1), true, 100)]),
            ..piggy("HPSG")
        };
        assert_error(
            admits(&rule, &held(), &honorary),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// The verified flag is the one thing a look-alike can't have: Token
    /// Metadata sets it only with the creator's signature (holder-proof §4).
    #[test]
    fn a_piggy_has_the_rules_creator_verified() {
        let rule = tm_rule(b"PSG");
        let with = |creators| Metadata {
            creators,
            ..piggy("PSG")
        };
        let not_met = [
            // Named and not verified, as mainnet's #293 and #835 name it.
            Some(vec![creator(key(7), true, 100), creator(key(1), false, 0)]),
            Some(vec![creator(key(1), false, 0), creator(key(2), false, 100)]),
            // Another creator verified under the same update authority: Pig
            // Mud.
            Some(vec![creator(key(7), true, 0), creator(key(2), false, 100)]),
            // The update authority, verified as a creator, isn't the rule's
            // creator.
            Some(vec![creator(key(2), true, 100)]),
            Some(Vec::new()),
            None,
        ];
        for creators in not_met {
            assert_error(
                admits(&rule, &held(), &with(creators.clone())),
                RaffleError::MembershipRuleNotMet,
            );
        }
    }

    /// Token Metadata takes up to five creators. The rule's counts wherever
    /// it stands, and whatever its share.
    #[test]
    fn the_rules_creator_counts_at_any_place() {
        let rule = tm_rule(b"PSG");
        for place in 0..5 {
            let mut creators: Vec<Creator> = (0..5)
                .map(|other| creator(key(20 + other), true, 20))
                .collect();
            creators[place] = creator(key(1), true, 20);
            let metadata = Metadata {
                creators: Some(creators),
                ..piggy("PSG")
            };

            assert_eq!(admits(&rule, &held(), &metadata).unwrap(), MINT, "{place}");
        }
        // Its address alone, without the flag, at every place.
        let named = Metadata {
            creators: Some(vec![creator(key(1), false, 20); 5]),
            ..piggy("PSG")
        };
        assert_error(
            admits(&rule, &held(), &named),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// Spec §6: the wallet that claims holds the NFT. A token account of
    /// somebody else's is theirs to claim with, and an NFT that was sold or
    /// moved into an escrow leaves an empty account behind.
    #[test]
    fn the_holder_holds_the_nft_in_a_token_account_of_its_own() {
        let rule = tm_rule(b"PSG");
        let of_another = TokenAccount {
            owner: key(7),
            ..held()
        };
        assert_error(
            admits(&rule, &of_another, &piggy("PSG")),
            RaffleError::NftNotHeld,
        );
        // An NFT is one token. Nothing with another balance is held as one.
        for amount in [0, 2, u64::MAX] {
            let account = TokenAccount { amount, ..held() };
            assert_error(
                admits(&rule, &account, &piggy("PSG")),
                RaffleError::NftNotHeld,
            );
        }
    }

    /// Spec §6 and E-E4: an NFT that is listed, staked or lent without
    /// leaving its owner's account doesn't count. The account is then frozen,
    /// or has a delegate that can move the token.
    #[test]
    fn a_frozen_or_delegated_nft_does_not_count() {
        let rule = tm_rule(b"PSG");
        let delegated = TokenAccount {
            delegate: COption::Some(key(7)),
            delegated_amount: 1,
            ..held()
        };
        let frozen = TokenAccount {
            state: AccountState::Frozen,
            ..held()
        };
        let frozen_and_delegated = TokenAccount {
            state: AccountState::Frozen,
            ..delegated
        };
        for account in [delegated, frozen, frozen_and_delegated] {
            assert_error(
                admits(&rule, &account, &piggy("PSG")),
                RaffleError::NftDelegatedOrFrozen,
            );
        }

        // A delegate without an allowance moves nothing: the Token program
        // keeps one that was approved for zero tokens.
        let without_allowance = TokenAccount {
            delegate: COption::Some(key(7)),
            delegated_amount: 0,
            ..held()
        };
        assert_eq!(
            admits(&rule, &without_allowance, &piggy("PSG")).unwrap(),
            MINT
        );
        // Whoever may close the account can't move what it holds.
        let with_a_close_authority = TokenAccount {
            close_authority: COption::Some(key(7)),
            ..held()
        };
        admits(&rule, &with_a_close_authority, &piggy("PSG")).unwrap();
    }

    /// Holder-proof §4: the token account is one of the classic Token
    /// program's. Nothing else in its place holds an NFT, whatever its bytes
    /// say.
    #[test]
    fn only_a_token_account_of_the_classic_token_program_holds_an_nft() {
        let rule = tm_rule(b"PSG");
        let token = packed(&held());
        let uninitialized = packed(&TokenAccount {
            state: AccountState::Uninitialized,
            ..held()
        });
        let mut mint = vec![0; Mint::LEN];
        Mint {
            supply: 1,
            is_initialized: true,
            ..Mint::default()
        }
        .pack_into_slice(&mut mint);
        let mut too_long = token.clone();
        too_long.push(0);
        let no_token_account = [
            // A token account's bytes under another program: Token-2022 keeps
            // a plain one in the same bytes.
            (anchor_spl::token_2022::ID, token.clone()),
            (mpl_token_metadata::ID, token.clone()),
            (crate::ID, token.clone()),
            // An address with nothing at it, or with lamports alone.
            (system_program::ID, Vec::new()),
            // What the Token program owns that isn't a token account in use.
            (spl_token::ID, Vec::new()),
            (spl_token::ID, uninitialized),
            (spl_token::ID, mint),
            (spl_token::ID, token[..TokenAccount::LEN - 1].to_vec()),
            (spl_token::ID, too_long),
        ];
        let metadata = stored(&piggy("PSG"), METADATA_LEN);

        for (owner, data) in no_token_account {
            assert_error(
                rule.admits_token(
                    &HOLDER,
                    (&owner, &data),
                    (&mpl_token_metadata::ID, &metadata),
                ),
                RaffleError::InvalidTokenAccount,
            );
        }
    }

    /// Holder-proof §4: the metadata is Token Metadata's account for the mint
    /// that the token account names. Three things make it that, and each is
    /// checked: the program that owns it, its key, and the mint it names.
    #[test]
    fn the_metadata_is_token_metadatas_account_for_the_mint() {
        let rule = tm_rule(b"PSG");
        let metadata = stored(&piggy("PSG"), METADATA_LEN);

        // The same bytes under another program: anyone can write them.
        for owner in [crate::ID, spl_token::ID, system_program::ID] {
            assert_error(
                rule.admits_token(
                    &HOLDER,
                    (&spl_token::ID, &packed(&held())),
                    (&owner, &metadata),
                ),
                RaffleError::InvalidNftMetadata,
            );
        }
        // A Piggy's own metadata, next to the token account of another mint.
        let of_another_mint = Metadata {
            mint: key(7),
            ..piggy("PSG")
        };
        assert_error(
            admits(&rule, &held(), &of_another_mint),
            RaffleError::InvalidNftMetadata,
        );
        // An account of Token Metadata's of another kind: each has its own
        // key in its first byte. 4 is a metadata account's.
        for other in (0..=u8::MAX).filter(|&byte| byte != Key::MetadataV1 as u8) {
            let mut data = metadata.clone();
            data[0] = other;
            assert_error(
                admits_metadata(&rule, &data),
                RaffleError::InvalidNftMetadata,
            );
        }
        assert_eq!(Key::MetadataV1 as u8, 4);
        // What Token Metadata leaves of a burned NFT's metadata: one byte.
        for data in [&[0][..], &[Key::MetadataV1 as u8], &[]] {
            assert_error(
                admits_metadata(&rule, data),
                RaffleError::InvalidNftMetadata,
            );
        }
    }

    /// Holder-proof §3: a Piggy's metadata account has one of two sizes, and
    /// 5,024 Piggies have no token standard. Nothing after the token standard
    /// is read, so whatever Token Metadata holds there can't matter, and an
    /// account that ended with it would read the same.
    #[test]
    fn nothing_after_the_token_standard_is_read() {
        let rule = tm_rule(b"PSG");
        let piggy = piggy("PSG");
        let end = prefix_len(&piggy);
        let whole = stored(&piggy, METADATA_LEN);

        assert_eq!(admits_metadata(&rule, &whole).unwrap(), MINT);
        assert_eq!(
            admits_metadata(&rule, &stored(&piggy, LONGER_METADATA_LEN)).unwrap(),
            MINT
        );
        // Girl Gang's, and 24 of SOL Gang's: no token standard. And metadata
        // from before an NFT had an edition nonce: zero bytes are there.
        let without_a_standard = Metadata {
            token_standard: None,
            ..piggy.clone()
        };
        let without_a_nonce = Metadata {
            edition_nonce: None,
            ..without_a_standard.clone()
        };
        for metadata in [without_a_standard, without_a_nonce] {
            assert_eq!(admits(&rule, &held(), &metadata).unwrap(), MINT);
        }
        // Whatever the bytes after the token standard are.
        let mut garbage = whole.clone();
        garbage[end..].fill(0xff);
        assert_eq!(admits_metadata(&rule, &garbage).unwrap(), MINT);
        assert_eq!(admits_metadata(&rule, &whole[..end]).unwrap(), MINT);
    }

    /// A print has what a rule's three fields ask without the creator's
    /// signature: Token Metadata copies the creators of the NFT it is
    /// printed from, their verified flags included, and takes any address as
    /// the print's update authority. Its token standard is an edition's,
    /// which no Piggy has, and which refuses it.
    #[test]
    fn a_print_of_a_piggy_is_no_piggy() {
        let rule = tm_rule(b"PSG");
        let of_standard = |token_standard| Metadata {
            token_standard,
            ..piggy("PSG")
        };

        for edition in [
            TokenStandard::NonFungibleEdition,
            TokenStandard::ProgrammableNonFungibleEdition,
        ] {
            assert_error(
                admits(&rule, &held(), &of_standard(Some(edition))),
                RaffleError::MembershipRuleNotMet,
            );
        }
        // Every other standard is one that Token Metadata gives at a create,
        // which copies no verified flag: the rule's other parts judge those.
        for standard in [
            None,
            Some(TokenStandard::NonFungible),
            Some(TokenStandard::FungibleAsset),
            Some(TokenStandard::Fungible),
            Some(TokenStandard::ProgrammableNonFungible),
        ] {
            assert_eq!(
                admits(&rule, &held(), &of_standard(standard)).unwrap(),
                MINT
            );
        }
        // The six standards Token Metadata has, by the bytes it writes.
        assert_eq!(TokenStandard::NonFungible as u8, 0);
        assert_eq!(TokenStandard::NonFungibleEdition as u8, 3);
        assert_eq!(TokenStandard::ProgrammableNonFungibleEdition as u8, 5);
    }

    /// An account that stops before its token standard ends doesn't read as
    /// metadata, wherever it stops: no field is taken from bytes that aren't
    /// there.
    #[test]
    fn a_metadata_account_that_stops_short_is_no_metadata() {
        let rule = tm_rule(b"PSG");
        let piggy = piggy("PSG");
        let end = prefix_len(&piggy);
        let whole = stored(&piggy, METADATA_LEN);

        for len in 0..end {
            assert_error(
                admits_metadata(&rule, &whole[..len]),
                RaffleError::InvalidNftMetadata,
            );
        }
        // Without creators, a nonce or a standard, each is its one byte.
        let shortest = Metadata {
            creators: None,
            edition_nonce: None,
            token_standard: None,
            ..piggy
        };
        let end = prefix_len(&shortest);
        assert_eq!(end, creators_end(&shortest) + 4);
        let whole = stored(&shortest, METADATA_LEN);
        for len in creators_end(&shortest)..end {
            assert_error(
                admits_metadata(&rule, &whole[..len]),
                RaffleError::InvalidNftMetadata,
            );
        }
        // Whole, it is metadata without the rule's creator.
        assert_error(
            admits_metadata(&rule, &whole[..end]),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// A length is read from the account, and the account has to back it:
    /// one that points past the data is a failed read, and asks for no
    /// memory.
    #[test]
    fn a_length_that_the_data_does_not_back_is_no_metadata() {
        let rule = tm_rule(b"PSG");
        let piggy = piggy("PSG");
        let whole = stored(&piggy, METADATA_LEN);
        // Where the lengths are: of the name, the symbol, the URI and the
        // creators, with the option's byte in front of the last.
        let name = 1 + 32 + 32;
        let symbol = name + 4 + piggy.name.len();
        let uri = symbol + 4 + piggy.symbol.len();
        let option = uri + 4 + piggy.uri.len() + 2;
        let count = option + 1;

        for at in [name, symbol, uri, count] {
            for len in [u32::MAX, u32::try_from(METADATA_LEN).unwrap()] {
                let mut data = whole.clone();
                data[at..at + 4].copy_from_slice(&len.to_le_bytes());
                assert_error(
                    admits_metadata(&rule, &data),
                    RaffleError::InvalidNftMetadata,
                );
            }
        }
        // An option is none or one value: any other byte is no metadata.
        // The creators are one, and so are the edition nonce and the token
        // standard after them.
        let nonce = creators_end(&piggy) + 2;
        let standard = nonce + 2;
        assert_eq!(whole[nonce..standard + 2], [1, 254, 1, 0]);
        for at in [option, nonce, standard] {
            for tag in [2, u8::MAX] {
                let mut data = whole.clone();
                data[at] = tag;
                assert_error(
                    admits_metadata(&rule, &data),
                    RaffleError::InvalidNftMetadata,
                );
            }
        }
        // A verified flag is one: another byte there verifies nobody.
        let flag = count + 4 + 32;
        assert_eq!(whole[flag], 1);
        let mut data = whole.clone();
        data[flag] = 2;
        assert_error(
            admits_metadata(&rule, &data),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// The rule reads the account's start itself. What it reads is what
    /// Token Metadata's own type reads there, from the padded accounts of
    /// 2021 and from one without padding.
    #[test]
    fn the_rule_reads_what_token_metadatas_own_type_reads() {
        let unpadded = Metadata {
            name: "Piggy Sol Gang #6545".into(),
            symbol: "PSG".into(),
            uri: "https://cdn.piggygang.com/meta/6545.json".into(),
            ..piggy("PSG")
        };
        let five_creators = Metadata {
            creators: Some(
                (0..5)
                    .map(|place| creator(key(30 + place), place % 2 == 0, 20))
                    .collect(),
            ),
            ..piggy("PGG")
        };
        let without_creators = Metadata {
            creators: None,
            token_standard: None,
            ..piggy("PGG")
        };
        let print = Metadata {
            edition_nonce: None,
            token_standard: Some(TokenStandard::NonFungibleEdition),
            ..piggy("PSG")
        };

        for metadata in [
            piggy("PSG"),
            unpadded,
            five_creators,
            without_creators,
            print,
        ] {
            for len in [METADATA_LEN, LONGER_METADATA_LEN] {
                let data = stored(&metadata, len);
                let theirs = Metadata::safe_deserialize(&data).unwrap();
                let ours = MetadataPrefix::read(&data).unwrap();

                assert_eq!(theirs, metadata);
                assert_eq!(ours.update_authority, theirs.update_authority.as_ref());
                assert_eq!(ours.mint, theirs.mint.as_ref());
                assert_eq!(ours.symbol, theirs.symbol.as_bytes());
                assert_eq!(
                    ours.token_standard,
                    theirs.token_standard.map(|standard| standard as u8)
                );
                let creators = theirs.creators.unwrap_or_default();
                assert_eq!(
                    ours.creators.len(),
                    creators.len() * MetadataPrefix::CREATOR_LEN
                );
                for creator in &creators {
                    assert_eq!(
                        ours.has_verified_creator(&creator.address),
                        creator.verified,
                        "{creator:?}"
                    );
                }
                assert!(!ours.has_verified_creator(&key(99)));
            }
        }
    }

    /// A Core rule names a collection of Core assets, which have no token
    /// account and no Token Metadata. It admits no token, not even one whose
    /// metadata has what the rule's unused fields hold: no update authority,
    /// no symbol, and the collection's address as a verified creator.
    #[test]
    fn a_core_rule_admits_no_token() {
        let rule = core_rule();
        let shaped_like_the_rule = Metadata {
            update_authority: rule.update_authority,
            symbol: String::new(),
            creators: Some(vec![creator(rule.address, true, 100)]),
            ..piggy("PSG")
        };

        for metadata in [piggy("PSG"), shaped_like_the_rule] {
            assert_error(
                admits(&rule, &held(), &metadata),
                RaffleError::MembershipRuleNotMet,
            );
        }
        // A rule of a kind the program doesn't know admits nothing either.
        let unknown = MembershipRule {
            kind: 2,
            ..tm_rule(b"PSG")
        };
        assert_error(
            admits(&unknown, &held(), &piggy("PSG")),
            RaffleError::InvalidRuleKind,
        );
    }

    /// With everything wrong, the first check that fails says so: the token
    /// account, who holds it, who controls it, the metadata, then the rule.
    #[test]
    fn the_checks_come_in_their_order() {
        let rule = tm_rule(b"PSG");
        let token = TokenAccount {
            owner: key(7),
            amount: 0,
            state: AccountState::Frozen,
            ..held()
        };
        let metadata = Metadata {
            mint: key(7),
            ..piggy("HPSG")
        };
        let asked = |token_program: Pubkey, token: &TokenAccount, metadata: &Metadata| {
            rule.admits_token(
                &HOLDER,
                (&token_program, &packed(token)),
                (&mpl_token_metadata::ID, &stored(metadata, METADATA_LEN)),
            )
        };

        assert_error(
            asked(anchor_spl::token_2022::ID, &token, &metadata),
            RaffleError::InvalidTokenAccount,
        );
        assert_error(
            asked(spl_token::ID, &token, &metadata),
            RaffleError::NftNotHeld,
        );
        let token = TokenAccount {
            owner: HOLDER,
            amount: 1,
            ..token
        };
        assert_error(
            asked(spl_token::ID, &token, &metadata),
            RaffleError::NftDelegatedOrFrozen,
        );
        assert_error(
            asked(spl_token::ID, &held(), &metadata),
            RaffleError::InvalidNftMetadata,
        );
        let metadata = Metadata {
            mint: MINT,
            ..metadata
        };
        assert_error(
            asked(spl_token::ID, &held(), &metadata),
            RaffleError::MembershipRuleNotMet,
        );
        assert_eq!(asked(spl_token::ID, &held(), &piggy("PSG")).unwrap(), MINT);
    }
}
