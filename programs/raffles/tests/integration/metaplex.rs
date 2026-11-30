//! The mainnet fixtures load and execute under LiteSVM's mainnet feature set.
//! The builders here make what the other tests need from them, the way the
//! fixture set does (scripts/fixtures): a collection's NFT, a token, a Core
//! collection and a Core asset. The payer holds what they mint.

use {
    crate::harness::Test,
    anchor_lang::{
        prelude::Pubkey,
        solana_program::{instruction::Instruction, program_pack::Pack},
    },
    anchor_spl::{
        associated_token::{self, get_associated_token_address},
        metadata::mpl_token_metadata::{
            self,
            accounts::{MasterEdition, Metadata},
            instructions::{CreateV1Builder, MintV1Builder},
            types::{CollectionDetails, PrintSupply, TokenStandard},
        },
        token::spl_token,
    },
    mpl_core::{
        accounts::{BaseAssetV1, BaseCollectionV1},
        instructions::{CreateCollectionV2Builder, CreateV2Builder},
        types::{Creator, Key, Plugin, PluginAuthorityPair, Royalties, RuleSet},
    },
    solana_keypair::Keypair,
    solana_signer::Signer,
};

const URI: &str = "https://example.com/nft.json";

/// Token Metadata's `CreateV1` for `mint`, a new mint under the payer's
/// authority. It creates the mint's account as well.
fn create_v1(test: &Test, mint: &Keypair, name: &str) -> CreateV1Builder {
    let payer = test.payer.pubkey();
    let mut create = CreateV1Builder::new();
    create
        .metadata(Metadata::find_pda(&mint.pubkey()).0)
        .mint(mint.pubkey(), true)
        .authority(payer)
        .payer(payer)
        .update_authority(payer, true)
        .spl_token_program(Some(anchor_spl::token::ID))
        .name(name.into())
        .uri(URI.into())
        .seller_fee_basis_points(0);
    create
}

/// Token Metadata's `MintV1`: `amount` of `mint` to the payer's associated
/// token account, which it creates. An NFT's one token goes through its
/// master edition.
fn mint_v1(test: &Test, mint: Pubkey, master_edition: Option<Pubkey>, amount: u64) -> Instruction {
    let payer = test.payer.pubkey();
    MintV1Builder::new()
        .token(get_associated_token_address(&payer, &mint))
        .token_owner(Some(payer))
        .metadata(Metadata::find_pda(&mint).0)
        .master_edition(master_edition)
        .mint(mint)
        .authority(payer)
        .payer(payer)
        .spl_token_program(anchor_spl::token::ID)
        .spl_ata_program(associated_token::ID)
        .amount(amount)
        .instruction()
}

/// The NFT of a Metaplex Certified Collection, minted to the payer: what a
/// `Collection` prize entry names by its mint. Returns the mint.
pub fn collection_nft(test: &mut Test) -> Pubkey {
    let mint = Keypair::new();
    let master_edition = MasterEdition::find_pda(&mint.pubkey()).0;
    let create = create_v1(test, &mint, "Test GM Prizes")
        .master_edition(Some(master_edition))
        .token_standard(TokenStandard::NonFungible)
        .print_supply(PrintSupply::Zero)
        .collection_details(CollectionDetails::V1 { size: 0 })
        .instruction();
    let mint_to = mint_v1(test, mint.pubkey(), Some(master_edition), 1);
    test.send(&[create, mint_to], &[&mint]);
    mint.pubkey()
}

/// What `token` mints to the payer, in base units.
const TOKEN_SUPPLY: u64 = 1_000_000_000;

/// A fungible token with `decimals` and Token Metadata, like the fixture
/// set's prize token, with `TOKEN_SUPPLY` minted to the payer. Returns the
/// mint.
pub fn token(test: &mut Test, decimals: u8) -> Pubkey {
    let mint = Keypair::new();
    let create = create_v1(test, &mint, "Test Prize Token")
        .symbol("TPRZ".into())
        .token_standard(TokenStandard::Fungible)
        .decimals(decimals)
        .instruction();
    let mint_to = mint_v1(test, mint.pubkey(), None, TOKEN_SUPPLY);
    test.send(&[create, mint_to], &[&mint]);
    mint.pubkey()
}

/// A Core collection with Piggy Gang's one plugin: Royalties without a rule
/// set (prize escrow §3).
pub fn core_collection(test: &mut Test) -> Pubkey {
    let payer = test.payer.pubkey();
    let collection = Keypair::new();
    let royalties = Plugin::Royalties(Royalties {
        basis_points: 500,
        creators: vec![Creator {
            address: payer,
            percentage: 100,
        }],
        rule_set: RuleSet::None,
    });
    let instruction = CreateCollectionV2Builder::new()
        .collection(collection.pubkey())
        .payer(payer)
        .name("Test Core Prizes".into())
        .uri(URI.into())
        .plugins(vec![PluginAuthorityPair {
            plugin: royalties,
            authority: None,
        }])
        .instruction();
    test.send(&[instruction], &[&collection]);
    collection.pubkey()
}

/// A Core asset that the payer owns, in no collection.
pub fn core_asset(test: &mut Test) -> Pubkey {
    let asset = Keypair::new();
    let instruction = CreateV2Builder::new()
        .asset(asset.pubkey())
        .payer(test.payer.pubkey())
        .name("Test asset".into())
        .uri(URI.into())
        .instruction();
    test.send(&[instruction], &[&asset]);
    asset.pubkey()
}

/// The mint that `CreateV1` made, as the Token program holds it.
fn mint(test: &Test, address: &Pubkey) -> spl_token::state::Mint {
    let account = test.svm.get_account(address).unwrap();
    assert_eq!(account.owner, spl_token::ID);
    spl_token::state::Mint::unpack(&account.data).unwrap()
}

/// What the payer holds of `mint`, in its associated token account.
fn held(test: &Test, mint: &Pubkey) -> u64 {
    let address = get_associated_token_address(&test.payer.pubkey(), mint);
    let account = test.svm.get_account(&address).unwrap();
    assert_eq!(account.owner, spl_token::ID);
    spl_token::state::Account::unpack(&account.data)
        .unwrap()
        .amount
}

#[test]
fn token_metadata_creates_an_nft() {
    let mut test = Test::new();

    let nft = collection_nft(&mut test);

    let account = test.svm.get_account(&Metadata::find_pda(&nft).0).unwrap();
    assert_eq!(account.owner, mpl_token_metadata::ID);
    let metadata = Metadata::from_bytes(&account.data).unwrap();
    assert_eq!(metadata.mint, nft);
    assert!(metadata.collection_details.is_some());
    // One token, which the payer holds, and no more to come: the master
    // edition is the mint's authority.
    let mint = mint(&test, &nft);
    assert_eq!((mint.decimals, mint.supply), (0, 1));
    assert_eq!(
        mint.mint_authority,
        Some(MasterEdition::find_pda(&nft).0).into()
    );
    assert_eq!(held(&test, &nft), 1);
}

#[test]
fn token_metadata_creates_a_token() {
    let mut test = Test::new();

    let token = token(&mut test, 6);

    let account = test.svm.get_account(&Metadata::find_pda(&token).0).unwrap();
    assert_eq!(account.owner, mpl_token_metadata::ID);
    let mint = mint(&test, &token);
    assert_eq!((mint.decimals, mint.supply), (6, TOKEN_SUPPLY));
    assert_eq!(held(&test, &token), TOKEN_SUPPLY);
}

#[test]
fn mpl_core_creates_a_collection() {
    let mut test = Test::new();

    let collection = core_collection(&mut test);

    let account = test.svm.get_account(&collection).unwrap();
    assert_eq!(account.owner, mpl_core::ID);
    let base = BaseCollectionV1::from_bytes(&account.data).unwrap();
    assert_eq!(base.key, Key::CollectionV1);
    assert_eq!(base.update_authority, test.payer.pubkey());
}

#[test]
fn mpl_core_creates_an_asset() {
    let mut test = Test::new();

    let asset = core_asset(&mut test);

    let account = test.svm.get_account(&asset).unwrap();
    assert_eq!(account.owner, mpl_core::ID);
    assert_eq!(
        BaseAssetV1::from_bytes(&account.data).unwrap().owner,
        test.payer.pubkey()
    );
}
