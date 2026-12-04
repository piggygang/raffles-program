//! ORAO VRF in a test's VM: the program that devnet runs, from
//! `tests/fixtures/orao`, with its network state and its treasury as devnet
//! has them. So what it takes and refuses here, it takes and refuses there.
//!
//! The one change is who answers a request. The network state names ORAO's
//! fulfillment authorities, and a test holds none of their keys, so `load`
//! puts keys of its own in their place: as many as devnet has, so the quorum
//! is devnet's. ORAO's own `fulfill_v2` then runs as it does on a cluster,
//! the Ed25519 precompile included.

use {
    crate::harness::{dumped_account, Test, FIXTURES, LAMPORTS_PER_SOL},
    anchor_lang::{
        prelude::{Instructions, Pubkey},
        solana_program::{instruction::Instruction, system_program, sysvar::SysvarId},
        AccountDeserialize, AccountSerialize, InstructionData, ToAccountMetas,
    },
    orao_solana_vrf::state::{NetworkState, OraoTokenFeeConfig, RandomnessV2},
    raffles::vrf,
    solana_keypair::Keypair,
    solana_signer::Signer,
};

/// ORAO's `UnknownTreasuryGiven`: the treasury isn't its network state's.
pub const UNKNOWN_TREASURY_GIVEN: u32 = 6009;

/// ORAO in a test's VM, with the keys that answer its requests.
pub struct Orao {
    /// Where a request's fee goes: the treasury that the network state
    /// names.
    pub treasury: Pubkey,
    /// The fulfillment authorities, each funded for its transactions' fees.
    pub authorities: Vec<Keypair>,
}

impl Orao {
    /// Loads the program and the two accounts, and makes keys of the test's
    /// the fulfillment authorities.
    pub fn load(test: &mut Test) -> Self {
        test.svm
            .add_program_from_file(orao_solana_vrf::ID, format!("{FIXTURES}/orao/orao_vrf.so"))
            .unwrap_or_else(|err| panic!("loading fixture orao/orao_vrf.so: {err}"));
        let mut addresses = ["treasury", "network_state"].map(|name| {
            let (address, account) = dumped_account(&format!("{FIXTURES}/orao/{name}.json"));
            test.svm.set_account(address, account).unwrap();
            address
        });
        let [treasury, network_state] = &mut addresses;
        assert_eq!(*network_state, vrf::NETWORK_STATE);

        let mut state = Self::network_state(test);
        assert_eq!(
            state.config.treasury, *treasury,
            "the fixtures disagree; rerun scripts/dump-orao-fixtures.sh"
        );
        // No token fee on devnet: a request pays lamports, and nothing else.
        assert!(state.config.token_fee_config.is_none());
        let authorities: Vec<Keypair> = state
            .config
            .fulfillment_authorities
            .iter()
            .map(|_| Keypair::new())
            .collect();
        state.config.fulfillment_authorities = authorities.iter().map(Keypair::pubkey).collect();
        Self::set_network_state(test, &state);
        for authority in &authorities {
            test.svm
                .airdrop(&authority.pubkey(), LAMPORTS_PER_SOL)
                .unwrap();
        }
        Self {
            treasury: *treasury,
            authorities,
        }
    }

    /// ORAO's settings, and how many requests it has taken.
    pub fn network_state(test: &Test) -> NetworkState {
        let account = test.svm.get_account(&vrf::NETWORK_STATE).unwrap();
        assert_eq!(account.owner, orao_solana_vrf::ID);
        NetworkState::try_deserialize(&mut account.data.as_slice()).unwrap()
    }

    /// Writes `state` over the network state, in the account as it is: ORAO
    /// allocated it for the most authorities it takes.
    fn set_network_state(test: &mut Test, state: &NetworkState) {
        let mut account = test.svm.get_account(&vrf::NETWORK_STATE).unwrap();
        let mut data = Vec::new();
        state.try_serialize(&mut data).unwrap();
        account.data[..data.len()].copy_from_slice(&data);
        test.svm.set_account(vrf::NETWORK_STATE, account).unwrap();
    }

    /// What ORAO charges for a request, which is its to set: 300,000
    /// lamports on devnet when the fixtures were read.
    pub fn fee(test: &Test) -> u64 {
        Self::network_state(test).config.request_fee
    }

    /// Makes ORAO charge `fee` for a request, as its authority can at any
    /// time: mainnet's fee, or one that rose after a raffle's create.
    pub fn set_fee(test: &mut Test, fee: u64) {
        let mut state = Self::network_state(test);
        state.config.request_fee = fee;
        Self::set_network_state(test, &state);
    }

    /// Makes ORAO take its fee in a token as well, as its authority can:
    /// `fee` of `mint`, into the token account `treasury`. The fee in
    /// lamports and its treasury stay as they are.
    pub fn set_token_fee(test: &mut Test, mint: Pubkey, treasury: Pubkey, fee: u64) {
        let mut state = Self::network_state(test);
        state.config.token_fee_config = Some(OraoTokenFeeConfig {
            mint,
            treasury,
            fee,
        });
        Self::set_network_state(test, &state);
    }

    /// How many of the authorities have to answer a request: more than two
    /// thirds of them.
    pub fn quorum(&self) -> usize {
        orao_solana_vrf::majority(self.authorities.len())
    }

    /// ORAO's request account for `seed`, or `None` while there is none.
    pub fn request(test: &Test, seed: &[u8; 32]) -> Option<RandomnessV2> {
        let (address, _) = vrf::find_request_address(seed);
        let account = test.svm.get_account(&address)?;
        (account.owner == orao_solana_vrf::ID)
            .then(|| RandomnessV2::try_deserialize(&mut account.data.as_slice()).unwrap())
    }

    /// ORAO's own `request_v2` for `seed`, as anyone can send it without the
    /// raffles program: `payer` signs, pays the fee and the rent, and is the
    /// request's client.
    pub fn request_instruction(&self, payer: Pubkey, seed: [u8; 32]) -> Instruction {
        Instruction::new_with_bytes(
            orao_solana_vrf::ID,
            &orao_solana_vrf::instruction::RequestV2 { seed }.data(),
            orao_solana_vrf::accounts::RequestV2 {
                payer,
                network_state: vrf::NETWORK_STATE,
                treasury: self.treasury,
                request: vrf::find_request_address(&seed).0,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        )
    }

    /// One authority answers the request for `seed`, the way ORAO's do: an
    /// Ed25519 signature of the seed, which the precompile checks in the same
    /// transaction, and ORAO's `fulfill_v2`. Once a quorum has answered, the
    /// request holds its randomness.
    pub fn fulfill(&self, test: &mut Test, seed: &[u8; 32], authority: usize) {
        let authority = self.authorities[authority].insecure_clone();
        let client = *Self::request(test, seed)
            .expect("no request for the seed")
            .client();
        let fulfill = Instruction::new_with_bytes(
            orao_solana_vrf::ID,
            &orao_solana_vrf::instruction::FulfillV2 {}.data(),
            orao_solana_vrf::accounts::FulfillV2 {
                payer: authority.pubkey(),
                instruction_acc: Instructions::id(),
                network_state: vrf::NETWORK_STATE,
                request: vrf::find_request_address(seed).0,
                client,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        );
        test.send(
            &[ed25519_instruction(&authority, seed), fulfill],
            &[&authority],
        );
    }

    /// A quorum of the authorities answers the request for `seed`, the first
    /// of them in their order, and the randomness it then holds: the XOR of
    /// their signatures of the seed.
    pub fn fulfill_by_quorum(&self, test: &mut Test, seed: &[u8; 32]) -> [u8; 64] {
        for authority in 0..self.quorum() {
            self.fulfill(test, seed, authority);
        }
        Self::request(test, seed)
            .unwrap()
            .fulfilled()
            .expect("a quorum answered, and the request isn't fulfilled")
            .randomness
    }

    /// Makes the answer that a quorum gives `seed` one that `wanted` takes,
    /// and returns it: keys of the test's stand in for the first authority
    /// until the quorum's answer is one, and the network state names them
    /// from then on. Call it before any authority has answered the seed.
    ///
    /// It is how a test draws the entry it needs, with ORAO's own
    /// fulfillment. The answer is the XOR of the quorum's signatures, so the
    /// first authority's key alone decides it: about `n` keys find one of
    /// `n` answers. An authority that wanted a given result could do the
    /// same, and nothing tells its answer from another (PIG-114 §2.5).
    pub fn steer(
        &mut self,
        test: &mut Test,
        seed: &[u8; 32],
        wanted: impl Fn(&[u8; 64]) -> bool,
    ) -> [u8; 64] {
        let mut others = [0; 64];
        for authority in &self.authorities[1..self.quorum()] {
            orao_solana_vrf::xor_array(&mut others, authority.sign_message(seed).as_array());
        }
        loop {
            let mut randomness = others;
            let signature = self.authorities[0].sign_message(seed);
            orao_solana_vrf::xor_array(&mut randomness, signature.as_array());
            if wanted(&randomness) {
                break;
            }
            self.authorities[0] = Keypair::new();
        }
        let mut state = Self::network_state(test);
        state.config.fulfillment_authorities =
            self.authorities.iter().map(Keypair::pubkey).collect();
        Self::set_network_state(test, &state);
        test.svm
            .airdrop(&self.authorities[0].pubkey(), LAMPORTS_PER_SOL)
            .unwrap();
        self.randomness(seed)
    }

    /// What a quorum's answer to `seed` comes to, from the authorities' keys
    /// alone: the XOR of the first quorum's signatures of the seed.
    pub fn randomness(&self, seed: &[u8; 32]) -> [u8; 64] {
        let mut randomness = [0; 64];
        for authority in &self.authorities[..self.quorum()] {
            let signature = authority.sign_message(seed);
            orao_solana_vrf::xor_array(&mut randomness, signature.as_array());
        }
        randomness
    }
}

/// The precompile instruction that ORAO's fulfillment checks: one signature,
/// with every offset pointing into this instruction.
fn ed25519_instruction(signer: &Keypair, message: &[u8; 32]) -> Instruction {
    const PUBKEY: u16 = 16;
    const SIGNATURE: u16 = PUBKEY + 32;
    const MESSAGE: u16 = SIGNATURE + 64;
    let mut data = vec![1, 0];
    for value in [SIGNATURE, u16::MAX, PUBKEY, u16::MAX, MESSAGE, 32, u16::MAX] {
        data.extend_from_slice(&value.to_le_bytes());
    }
    data.extend_from_slice(signer.pubkey().as_ref());
    data.extend_from_slice(signer.sign_message(message).as_ref());
    data.extend_from_slice(message);
    Instruction::new_with_bytes(orao_solana_vrf::ED25519_PROGRAM_ID, &data, vec![])
}
