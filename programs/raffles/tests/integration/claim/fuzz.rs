//! Fuzzing a claim's batch (docs/security.md, section 9). A generator makes
//! up claims from a pool of NFTs, some of which no claim can enter, with
//! rule indexes that name the wrong rule or none, and accounts left out,
//! added, swapped or passed read-only. Each runs through `claim_entries`,
//! and through a model of how a claim reads its batch, written from the
//! documents and not from the handler: which accounts a rule's kind takes,
//! what makes an NFT pass, where its receipt has to be, and what the cap and
//! the bonus let in. After each claim the two agree on whether it went
//! through, and on every account that it could have changed.

use {
    super::{raffle_by, Claims, LookAlike},
    crate::{
        create::allowlist,
        harness::{
            failed_program, fuzz_config, terms, Nft, GIRL_GANG, LAMPORTS_PER_SOL, PIGGY_GANG,
            SOL_GANG,
        },
        metaplex::{give, token},
    },
    anchor_lang::{
        prelude::Pubkey,
        solana_program::{
            instruction::{AccountMeta, Instruction},
            system_program,
        },
        InstructionData, ToAccountMetas,
    },
    proptest::{
        prelude::{any, prop, Just, Strategy},
        prop_assert, prop_assert_eq, prop_oneof, proptest,
        sample::Index,
        test_runner::TestCaseError,
    },
    raffles::state::{EntryRange, EntryReceipt, PrizeKind, RaffleTerms},
    raffles_client::pda,
    solana_signer::Signer,
    std::{
        cell::RefCell,
        collections::{BTreeSet, HashMap, HashSet},
    },
};

/// The Full Gang bonus of the harness's config, which every raffle here
/// states.
const BONUS: u8 = 3;

/// What an account of the pool is to a claim's proof.
#[derive(Clone, Copy, Debug)]
enum Role {
    /// A token account of the classic Token program, for `mint`, of
    /// `holder`'s.
    Token { mint: Pubkey, holder: Pubkey },
    /// Token Metadata's account for `mint`.
    Metadata { mint: Pubkey },
    /// A Core asset of `owner`'s, of the third rule's collection or not.
    Asset { owner: Pubkey, piggy: bool },
}

/// An NFT of the pool, as its holder claims with it, and the rule it meets,
/// if any.
struct PoolNft {
    nft: Nft,
    meets: Option<u8>,
}

/// One NFT of a claim: which of the pool's, and the rule index that the
/// claim names for it, where that isn't its own rule's.
#[derive(Clone, Debug)]
struct Pick {
    nft: Index,
    rule: Option<u8>,
}

/// What a claim's batch gets wrong, on top of what its NFTs do.
#[derive(Clone, Debug)]
enum Defect {
    /// An account of the batch left out.
    Drop(Index),
    /// An account of the pool's, or of the raffle's, put in at a place.
    Insert(Index, Index),
    /// Two accounts next to each other change places.
    Swap(Index),
    /// An account passed read-only.
    ReadOnly(Index),
    /// A rule index left out of the data.
    DropIndex(Index),
    /// A rule index more in the data, at a place.
    ExtraIndex(Index, u8),
}

#[derive(Clone, Debug)]
struct ClaimCase {
    picks: Vec<Pick>,
    defects: Vec<Defect>,
}

/// A raffle with the entry cap `cap`, and the wallet's claims in it.
#[derive(Clone, Debug)]
struct Case {
    cap: u8,
    claims: Vec<ClaimCase>,
}

fn any_case() -> impl Strategy<Value = Case> {
    let pick = (any::<Index>(), prop::option::weighted(0.1, 0_u8..=3))
        .prop_map(|(nft, rule)| Pick { nft, rule });
    let defect = prop_oneof![
        any::<Index>().prop_map(Defect::Drop),
        (any::<Index>(), any::<Index>()).prop_map(|(at, address)| Defect::Insert(at, address)),
        any::<Index>().prop_map(Defect::Swap),
        any::<Index>().prop_map(Defect::ReadOnly),
        any::<Index>().prop_map(Defect::DropIndex),
        (any::<Index>(), 0_u8..=3).prop_map(|(at, rule)| Defect::ExtraIndex(at, rule))
    ];
    // Four NFTs at the most, so that a claim of Token Metadata NFTs and a
    // defect still fits a transaction.
    let claim = (
        prop::collection::vec(pick, 1..=4),
        prop_oneof![
            3 => Just(Vec::new()),
            1 => prop::collection::vec(defect, 1..=2)
        ],
    )
        .prop_map(|(picks, defects)| ClaimCase { picks, defects });
    (
        prop::sample::select(vec![1_u8, 2, 3, 10]),
        prop::collection::vec(claim, 1..=3),
    )
        .prop_map(|(cap, claims)| Case { cap, claims })
}

/// The wallet's position as the model has it.
#[derive(Clone, Debug, Default, PartialEq)]
struct ModelPosition {
    entries_claimed: u8,
    collections_seen: u8,
    bonus_awarded: bool,
    ranges: Vec<EntryRange>,
}

/// A raffle as the model has it, with the wallet's position in it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Model {
    /// The wallet's position, once a claim of its went through.
    position: Option<ModelPosition>,
    /// The NFTs that have their receipt in the raffle.
    receipts: BTreeSet<Pubkey>,
    total_entries: u32,
    open_entry_accounts: u32,
}

/// What the cap and the bonus let a claim of `rule_indexes` add to
/// `position`, as the spec words them (spec E-E1, E-E7, E-E16): its entries
/// and its bonus, the collections it brings, and whether it completes the
/// Full Gang set. `None` for a claim that they refuse.
///
/// Each NFT is an entry while the wallet's allowance lasts. A claim with
/// more NFTs than that has to complete the set, and each NFT past the
/// allowance has to be the claim's only one of a collection that the wallet
/// hasn't entered. An index that names no rule fails the claim either way.
fn cap_and_bonus(
    position: &ModelPosition,
    rule_indexes: &[u8],
    cap: u8,
) -> Option<(u8, u8, u8, bool)> {
    if rule_indexes.iter().any(|&rule| rule > PIGGY_GANG) {
        return None;
    }
    let allowance = cap - position.entries_claimed;
    let entries = rule_indexes.len().min(usize::from(allowance));
    let past = rule_indexes.len() - entries;
    let nfts_of = |rule: u8| rule_indexes.iter().filter(|&&of| of == rule).count();
    let collections = rule_indexes
        .iter()
        .fold(0_u8, |bits, &rule| bits | 1 << rule);
    let completes = !position.bonus_awarded && position.collections_seen | collections == 0b111;
    let new_singles = (0..=PIGGY_GANG)
        .filter(|&rule| nfts_of(rule) == 1 && position.collections_seen & 1 << rule == 0)
        .count();
    if past > 0 && !(completes && past <= new_singles) {
        return None;
    }
    let bonus = if completes { BONUS } else { 0 };
    Some((
        u8::try_from(entries).unwrap(),
        bonus,
        collections,
        completes,
    ))
}

/// The raffle's rules, the pool of NFTs and the wallet that claims with
/// them, in one VM for every case.
struct World {
    claims: Claims,
    pool: Vec<PoolNft>,
    roles: HashMap<Pubkey, Role>,
    /// A token that the allowlist lists, which each case's raffle escrows.
    prize: Pubkey,
    /// The nonce of the next raffle.
    nonce: u64,
    /// The claims that went through, and those that failed, over all the
    /// cases: both have to happen.
    entered: usize,
    refused: usize,
}

impl World {
    /// The wallet holds two Piggies of each Token Metadata rule, three pigs
    /// of the Core rule and a look-alike, and another wallet a Piggy and a
    /// pig.
    fn new() -> Self {
        let mut claims = Claims::new();
        let wallet = claims.wallet.pubkey();
        let other = claims.holder().pubkey();

        let mut pool = Vec::new();
        for rule in [SOL_GANG, SOL_GANG, GIRL_GANG, GIRL_GANG] {
            let nft = claims.piggy(rule);
            pool.push(PoolNft {
                nft,
                meets: Some(rule),
            });
        }
        for _ in 0..3 {
            let nft = claims.pig();
            pool.push(PoolNft {
                nft,
                meets: Some(PIGGY_GANG),
            });
        }
        let look_alike = claims.look_alike(LookAlike {
            unverified: true,
            ..LookAlike::default()
        });
        pool.push(PoolNft {
            nft: look_alike,
            meets: None,
        });
        let others = [claims.piggy_of(SOL_GANG, &other), claims.pig_of(&other)];

        let mut roles = HashMap::new();
        for pooled in &pool {
            let piggy = pooled.meets == Some(PIGGY_GANG);
            add_roles(&mut roles, &pooled.nft, wallet, piggy);
        }
        for (nft, rule) in others.into_iter().zip([SOL_GANG, PIGGY_GANG]) {
            add_roles(&mut roles, &nft, other, rule == PIGGY_GANG);
            pool.push(PoolNft {
                nft,
                meets: Some(rule),
            });
        }

        let deployer = claims.deployer.insecure_clone();
        let prize = token(&mut claims.test, 6);
        // A raffle escrows 100 of it: enough for a million of them.
        give(&mut claims.test, prize, deployer.pubkey(), 100_000_000);
        allowlist(&mut claims.test, &deployer, PrizeKind::Mint, prize);
        Self {
            claims,
            pool,
            roles,
            prize,
            nonce: 1_000,
            entered: 0,
            refused: 0,
        }
    }

    /// A new raffle of the deployer's with the entry cap `cap`. The deployer
    /// and the wallet have their SOL topped up first: a long run creates a
    /// raffle, and pays rent, more times than one airdrop pays for.
    fn raffle(&mut self, cap: u8) -> Pubkey {
        self.nonce += 1;
        let deployer = self.claims.deployer.insecure_clone();
        for payer in [deployer.pubkey(), self.claims.wallet.pubkey()] {
            if self.claims.test.lamports(&payer) < 10 * LAMPORTS_PER_SOL {
                self.claims
                    .test
                    .svm
                    .airdrop(&payer, 100 * LAMPORTS_PER_SOL)
                    .unwrap();
            }
        }
        let terms = RaffleTerms {
            entry_cap: cap,
            ..terms(self.claims.test.now())
        };
        raffle_by(
            &mut self.claims.test,
            &deployer,
            self.nonce,
            self.prize,
            &terms,
        )
    }

    /// The addresses that `Defect::Insert` puts in: every account of the
    /// pool's NFTs, their receipts in `raffle`, and some of the raffle's own.
    fn addresses(&self, raffle: Pubkey) -> Vec<Pubkey> {
        let mut addresses: Vec<Pubkey> = self
            .pool
            .iter()
            .flat_map(|pooled| {
                let receipt = pda::entry_receipt(&raffle, &pooled.nft.mint).0;
                pooled.nft.accounts.iter().copied().chain([receipt])
            })
            .collect();
        addresses.extend([
            raffle,
            self.claims.wallet.pubkey(),
            pda::config().0,
            system_program::ID,
        ]);
        addresses
    }

    /// The rule indexes and the accounts of `claim` in `raffle`: each NFT's
    /// own accounts and its receipt, as a client places them, then the
    /// claim's defects.
    fn batch(&self, raffle: Pubkey, claim: &ClaimCase) -> (Vec<u8>, Vec<AccountMeta>) {
        let (mut rule_indexes, mut accounts) = (Vec::new(), Vec::new());
        for pick in &claim.picks {
            let pooled = &self.pool[pick.nft.index(self.pool.len())];
            rule_indexes.push(pick.rule.unwrap_or(pooled.nft.rule_index));
            accounts.extend(
                pooled
                    .nft
                    .accounts
                    .iter()
                    .map(|&address| AccountMeta::new_readonly(address, false)),
            );
            let receipt = pda::entry_receipt(&raffle, &pooled.nft.mint).0;
            accounts.push(AccountMeta::new(receipt, false));
        }
        for defect in &claim.defects {
            match defect {
                Defect::Drop(at) if !accounts.is_empty() => {
                    accounts.remove(at.index(accounts.len()));
                }
                Defect::Insert(at, address) => {
                    let addresses = self.addresses(raffle);
                    let address = addresses[address.index(addresses.len())];
                    let at = at.index(accounts.len() + 1);
                    accounts.insert(at, AccountMeta::new_readonly(address, false));
                }
                Defect::Swap(at) if accounts.len() >= 2 => {
                    let at = at.index(accounts.len() - 1);
                    accounts.swap(at, at + 1);
                }
                Defect::ReadOnly(at) if !accounts.is_empty() => {
                    let at = at.index(accounts.len());
                    accounts[at].is_writable = false;
                }
                Defect::DropIndex(at) if !rule_indexes.is_empty() => {
                    rule_indexes.remove(at.index(rule_indexes.len()));
                }
                Defect::ExtraIndex(at, rule) => {
                    rule_indexes.insert(at.index(rule_indexes.len() + 1), *rule);
                }
                _ => {}
            }
        }
        (rule_indexes, accounts)
    }

    /// The model's proof of a Token Metadata NFT under the rule at `rule`:
    /// the wallet's token account for a mint, that mint's metadata, and a
    /// mint that meets the rule. The mint, which the receipt derives from.
    fn token_proof(&self, rule: u8, token: Pubkey, metadata: Pubkey) -> Option<Pubkey> {
        let Some(Role::Token { mint, holder }) = self.roles.get(&token).copied() else {
            return None;
        };
        let Some(Role::Metadata { mint: of }) = self.roles.get(&metadata).copied() else {
            return None;
        };
        let meets = self
            .pool
            .iter()
            .find(|pooled| pooled.nft.mint == mint)
            .and_then(|pooled| pooled.meets);
        (holder == self.claims.wallet.pubkey() && of == mint && meets == Some(rule)).then_some(mint)
    }

    /// The model's proof of a Core asset under the third rule: one of the
    /// wallet's, of the rule's collection. The asset itself.
    fn asset_proof(&self, asset: Pubkey) -> Option<Pubkey> {
        let Some(Role::Asset { owner, piggy }) = self.roles.get(&asset).copied() else {
            return None;
        };
        (owner == self.claims.wallet.pubkey() && piggy).then_some(asset)
    }

    /// What the model makes of a claim with `rule_indexes` and `accounts` in
    /// `raffle`, whose cap is `cap`, from `model`: the raffle after it, or
    /// `None` for a claim that fails whole. `instruction` is the claim's, for
    /// which accounts are writable: an account that the instruction lists
    /// twice is writable if either place says so.
    fn model_claim(
        &self,
        model: &Model,
        raffle: Pubkey,
        cap: u8,
        rule_indexes: &[u8],
        accounts: &[AccountMeta],
        instruction: &Instruction,
    ) -> Option<Model> {
        if rule_indexes.is_empty() {
            return None;
        }
        let position = model.position.clone().unwrap_or_default();
        let (entries, bonus, collections, completes) = cap_and_bonus(&position, rule_indexes, cap)?;
        let writable: HashSet<Pubkey> = instruction
            .accounts
            .iter()
            .filter(|meta| meta.is_writable)
            .map(|meta| meta.pubkey)
            .collect();

        // Each NFT brings the accounts of its rule's kind, then its receipt.
        let mut next = accounts.iter().map(|meta| meta.pubkey);
        let mut entered = BTreeSet::new();
        for &rule in rule_indexes {
            let nft = if rule == PIGGY_GANG {
                self.asset_proof(next.next()?)?
            } else {
                let (token, metadata) = (next.next()?, next.next()?);
                self.token_proof(rule, token, metadata)?
            };
            let receipt = next.next()?;
            let new = !model.receipts.contains(&nft) && entered.insert(nft);
            if receipt != pda::entry_receipt(&raffle, &nft).0
                || !writable.contains(&receipt)
                || !new
            {
                return None;
            }
        }
        if next.next().is_some() {
            return None;
        }

        let count = entries + bonus;
        let mut after = model.clone();
        let mut position = position;
        if count > 0 {
            position.ranges.push(EntryRange {
                start: model.total_entries,
                count,
            });
        }
        position.entries_claimed += entries;
        position.collections_seen |= collections;
        position.bonus_awarded |= completes;
        after.open_entry_accounts += u32::try_from(entered.len()).unwrap();
        after.open_entry_accounts += u32::from(model.position.is_none());
        after.total_entries += u32::from(count);
        after.receipts.extend(entered);
        after.position = Some(position);
        Some(after)
    }

    /// The raffle, the wallet's position and the pool's receipts as the
    /// program stores them are as `model` has them.
    fn agree(&self, raffle: Pubkey, model: &Model) -> Result<(), TestCaseError> {
        let test = &self.claims.test;
        let wallet = self.claims.wallet.pubkey();
        let stored = test.raffle(&raffle).unwrap();
        prop_assert_eq!(stored.total_entries, model.total_entries);
        prop_assert_eq!(stored.open_entry_accounts, model.open_entry_accounts);
        let position = test
            .entry_position(&raffle, &wallet)
            .map(|position| ModelPosition {
                entries_claimed: position.entries_claimed,
                collections_seen: position.collections_seen,
                bonus_awarded: position.bonus_awarded,
                ranges: position.ranges().to_vec(),
            });
        prop_assert_eq!(&position, &model.position);
        for pooled in &self.pool {
            let mint = pooled.nft.mint;
            // docs/account-model.md: the bump of the receipt's address, the
            // raffle, the wallet that entered the NFT, and the NFT.
            let receipt = model.receipts.contains(&mint).then(|| EntryReceipt {
                bump: pda::entry_receipt(&raffle, &mint).1,
                raffle,
                wallet,
                nft: mint,
            });
            prop_assert_eq!(
                test.entry_receipt(&raffle, &mint),
                receipt,
                "the receipt of {}",
                mint
            );
        }
        Ok(())
    }

    /// The case's claims, each through the program and the model, in a
    /// raffle of its own.
    fn run(&mut self, case: &Case) -> Result<(), TestCaseError> {
        let raffle = self.raffle(case.cap);
        let wallet = self.claims.wallet.insecure_clone();
        let mut model = Model::default();
        for claim in &case.claims {
            let (rule_indexes, accounts) = self.batch(raffle, claim);
            let mut instruction = Instruction::new_with_bytes(
                raffles::ID,
                &raffles::instruction::ClaimEntries {
                    rule_indexes: rule_indexes.clone(),
                }
                .data(),
                raffles::accounts::ClaimEntries {
                    wallet: wallet.pubkey(),
                    config: pda::config().0,
                    raffle,
                    entry_position: pda::entry_position(&raffle, &wallet.pubkey()).0,
                    system_program: system_program::ID,
                    event_authority: pda::event_authority().0,
                    program: raffles::ID,
                }
                .to_account_metas(None),
            );
            instruction.accounts.extend(accounts.iter().cloned());
            let expected = self.model_claim(
                &model,
                raffle,
                case.cap,
                &rule_indexes,
                &accounts,
                &instruction,
            );

            match (
                self.claims.test.try_send(&[instruction], &[&wallet]),
                expected,
            ) {
                (Ok(_), Some(after)) => {
                    model = after;
                    self.entered += 1;
                }
                (Err(failed), None) => {
                    // The program refused it, and nothing else failed.
                    prop_assert_eq!(
                        failed_program(&failed),
                        raffles::ID,
                        "{}",
                        failed.meta.pretty_logs()
                    );
                    self.refused += 1;
                }
                (Ok(sent), None) => prop_assert!(
                    false,
                    "the claim went through, and the model refuses it:\n{}",
                    sent.meta.pretty_logs()
                ),
                (Err(failed), Some(_)) => prop_assert!(
                    false,
                    "the claim failed, and the model takes it:\n{}",
                    failed.meta.pretty_logs()
                ),
            }
            self.agree(raffle, &model)?;
        }
        Ok(())
    }
}

/// The roles of `nft`'s accounts, in `holder`'s hands: a Token Metadata
/// NFT's token account and metadata, or a Core asset, which is a pig of the
/// rule's collection when `piggy` says so.
fn add_roles(roles: &mut HashMap<Pubkey, Role>, nft: &Nft, holder: Pubkey, piggy: bool) {
    match nft.accounts.as_slice() {
        [token, metadata] => {
            roles.insert(
                *token,
                Role::Token {
                    mint: nft.mint,
                    holder,
                },
            );
            roles.insert(*metadata, Role::Metadata { mint: nft.mint });
        }
        [asset] => {
            roles.insert(
                *asset,
                Role::Asset {
                    owner: holder,
                    piggy,
                },
            );
        }
        other => panic!("{other:?} are no NFT's accounts"),
    }
}

/// Spec §6, E-E1, E-E3, E-E4, E-E5, E-E7 and E-E16: claims made up at
/// random, of NFTs that pass and NFTs that don't, with rule indexes that
/// name the wrong rule or none, and accounts left out, added, swapped or
/// passed read-only. The program takes a claim exactly when the model of the
/// documents does, and after each, the raffle, the wallet's position and
/// every receipt are what the model says. Claims go through and fail.
#[test]
fn any_batch_enters_exactly_as_the_documents_read_it() {
    let world = RefCell::new(World::new());
    proptest!(fuzz_config(48), |(case in any_case())| {
        world.borrow_mut().run(&case)?;
    });
    let world = world.into_inner();
    assert!(
        world.entered > 0 && world.refused > 0,
        "{} entered, {} refused",
        world.entered,
        world.refused
    );
}
