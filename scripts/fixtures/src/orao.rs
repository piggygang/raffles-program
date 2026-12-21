//! ORAO VRF, which a raffle's draw asks for its randomness (PIG-114): its
//! network state, which names its treasury and its fulfillment authorities,
//! and a request's account, which holds the randomness once a quorum of
//! those authorities has answered.
//!
//! On devnet ORAO's own authorities answer. A local validator runs ORAO's
//! devnet program with keys of the localnet seed in their place, as the
//! raffles program's tests do in LiteSVM: `write_localnet_accounts` writes the
//! accounts that `localnet.sh --raffle` loads, and `answer_on_localnet` sends
//! what those authorities would.

use {
    crate::{chain::Chain, keys::Keys, repo},
    anyhow::{bail, Context, Result},
    base64::{engine::general_purpose::STANDARD as BASE64, Engine},
    orao_solana_vrf::state::{NetworkState, RandomnessV2, RequestAccount},
    raffles_client::{
        anchor_lang::{AccountDeserialize, AccountSerialize, InstructionData, ToAccountMetas},
        pda,
    },
    serde_json::Value,
    solana_commitment_config::CommitmentConfig,
    solana_instruction::Instruction,
    solana_keypair::Keypair,
    solana_pubkey::Pubkey,
    solana_signer::Signer,
    std::{path::Path, time::Duration},
};

/// ORAO's devnet accounts, as the program's tests load them.
const FIXTURES: &str = "programs/raffles/tests/fixtures/orao";
/// The instructions sysvar, where ORAO's fulfillment finds the precompile's
/// instruction.
const INSTRUCTIONS_SYSVAR: Pubkey =
    Pubkey::from_str_const("Sysvar1nstructions1111111111111111111111111");
/// What a localnet authority is given for its fees, once.
const AUTHORITY_FUNDING: u64 = 1_000_000_000;

/// How far ORAO's authorities have answered a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// None of them has.
    None,
    /// This many have, short of a quorum.
    Partly(usize),
    /// A quorum has: the request holds its randomness.
    Fully([u8; 64]),
}

/// ORAO's network state on the cluster: its fee, its treasury and its
/// fulfillment authorities.
pub async fn network_state(chain: &Chain) -> Result<NetworkState> {
    let address = pda::vrf_network_state().0;
    let account = chain
        .rpc
        .get_account(&address)
        .await
        .with_context(|| format!("reading ORAO's network state {address}"))?;
    if account.owner != orao_solana_vrf::ID {
        bail!("{address} isn't ORAO's network state: ORAO VRF isn't on this cluster");
    }
    Ok(NetworkState::try_deserialize(&mut account.data.as_slice())?)
}

/// How far the request for `seed` is answered, or `None` while ORAO has no
/// account for it.
pub async fn answer(chain: &Chain, seed: &[u8; 32]) -> Result<Option<Answer>> {
    let address = pda::vrf_request(seed).0;
    let Some(account) = chain.accounts(&[address]).await?.remove(&address) else {
        return Ok(None);
    };
    if account.owner != orao_solana_vrf::ID {
        bail!("{address} isn't ORAO's request account");
    }
    let request = RandomnessV2::try_deserialize(&mut account.data.as_slice())?;
    Ok(Some(answer_of(request.request)))
}

fn answer_of(request: RequestAccount) -> Answer {
    match request {
        RequestAccount::Fulfilled(fulfilled) => Answer::Fully(fulfilled.randomness),
        RequestAccount::Pending(pending) if pending.responses.is_empty() => Answer::None,
        RequestAccount::Pending(pending) => Answer::Partly(pending.responses.len()),
    }
}

/// How many of `state`'s authorities make a quorum: more than two thirds.
pub fn quorum(state: &NetworkState) -> usize {
    orao_solana_vrf::majority(state.config.fulfillment_authorities.len())
}

/// The key that stands in for ORAO's `index`-th fulfillment authority on a
/// local validator.
fn localnet_authority(keys: &Keys, index: usize) -> Keypair {
    keys.keypair(&format!("orao/authority/{index}"))
}

/// Writes ORAO's network state and its treasury into `dir`, in the
/// `solana account --output json` format that `solana-test-validator
/// --account-dir` loads: devnet's, from the raffles program's fixtures, with
/// keys of `keys` as the fulfillment authorities, as many as devnet has. So
/// the quorum is devnet's, and the run answers its own requests.
pub fn write_localnet_accounts(dir: &Path, keys: &Keys) -> Result<()> {
    let fixtures = repo().join(FIXTURES);
    std::fs::create_dir_all(dir)?;
    std::fs::copy(fixtures.join("treasury.json"), dir.join("treasury.json"))
        .with_context(|| format!("copying {}/treasury.json", fixtures.display()))?;
    let path = fixtures.join("network_state.json");
    let mut dumped: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?,
    )?;
    let encoded = dumped["account"]["data"][0]
        .as_str()
        .with_context(|| format!("{} has no base64 data", path.display()))?;
    let mut data = BASE64.decode(encoded)?;
    let mut state = NetworkState::try_deserialize(&mut data.as_slice())?;
    state.config.fulfillment_authorities = (0..state.config.fulfillment_authorities.len())
        .map(|index| localnet_authority(keys, index).pubkey())
        .collect();
    let mut written = Vec::new();
    state.try_serialize(&mut written)?;
    // Into the account as it is: ORAO allocated it for the most authorities
    // it takes, and the number of them hasn't changed.
    data.get_mut(..written.len())
        .context("ORAO's network state grew")?
        .copy_from_slice(&written);
    dumped["account"]["data"][0] = Value::from(BASE64.encode(&data));
    std::fs::write(dir.join("network_state.json"), format!("{:#}\n", dumped))?;
    Ok(())
}

/// Answers the request for `seed` as ORAO's authorities do, on a local
/// validator whose network state `write_localnet_accounts` wrote: each in
/// turn signs the seed, which the Ed25519 precompile checks in the same
/// transaction, and sends ORAO's `fulfill_v2` and pays for it, until a
/// quorum has answered. The validator's faucet funds them.
pub async fn answer_on_localnet(chain: &Chain, keys: &Keys, seed: &[u8; 32]) -> Result<()> {
    let state = network_state(chain).await?;
    let request = pda::vrf_request(seed).0;
    for (index, expected) in state.config.fulfillment_authorities.iter().enumerate() {
        let account = chain
            .accounts(&[request])
            .await?
            .remove(&request)
            .with_context(|| format!("ORAO has no request {request} to answer"))?;
        let pending = match RandomnessV2::try_deserialize(&mut account.data.as_slice())?.request {
            RequestAccount::Fulfilled(_) => return Ok(()),
            RequestAccount::Pending(pending) => pending,
        };
        let authority = localnet_authority(keys, index);
        if authority.pubkey() != *expected {
            bail!(
                "ORAO's authorities on this validator aren't the localnet seed's: start it with \
                 scripts/fixtures/localnet.sh --raffle"
            );
        }
        if pending
            .responses
            .iter()
            .any(|response| response.pubkey == authority.pubkey())
        {
            continue;
        }
        fund(chain, &authority.pubkey()).await?;
        let fulfill = Instruction::new_with_bytes(
            orao_solana_vrf::ID,
            &orao_solana_vrf::instruction::FulfillV2 {}.data(),
            orao_solana_vrf::accounts::FulfillV2 {
                payer: authority.pubkey(),
                instruction_acc: INSTRUCTIONS_SYSVAR,
                network_state: pda::vrf_network_state().0,
                request,
                client: pending.client,
                system_program: solana_system_interface::program::ID,
            }
            .to_account_metas(None),
        );
        chain
            .paid_by(&authority)
            .send(&[ed25519_instruction(&authority, seed), fulfill], &[])
            .await
            .with_context(|| format!("ORAO's authority {index} answering"))?;
    }
    match answer(chain, seed).await? {
        Some(Answer::Fully(_)) => Ok(()),
        _ => bail!("every localnet authority answered, and the request isn't fulfilled"),
    }
}

/// Airdrops SOL from the validator's faucet to `address`, unless it has
/// some.
async fn fund(chain: &Chain, address: &Pubkey) -> Result<()> {
    if chain.rpc.get_balance(address).await? >= AUTHORITY_FUNDING / 2 {
        return Ok(());
    }
    let signature = chain
        .rpc
        .request_airdrop(address, AUTHORITY_FUNDING)
        .await
        .context("an airdrop from the validator's faucet")?;
    for _ in 0..100 {
        if chain
            .rpc
            .confirm_transaction_with_commitment(&signature, CommitmentConfig::confirmed())
            .await?
            .value
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    bail!("the airdrop to {address} didn't land")
}

/// The precompile instruction that ORAO's fulfillment checks: one
/// signature, with every offset pointing into this instruction.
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

#[cfg(test)]
mod tests {
    use {
        super::*,
        orao_solana_vrf::state::{FulfilledRequest, PendingRequest, RandomnessResponse},
    };

    #[test]
    fn an_answer_is_a_quorums_randomness_and_nothing_short_of_it() {
        let pending = |answers: u8| {
            RequestAccount::Pending(PendingRequest {
                client: Pubkey::new_from_array([1; 32]),
                seed: [2; 32],
                responses: (0..answers)
                    .map(|answer| RandomnessResponse {
                        pubkey: Pubkey::new_from_array([answer; 32]),
                        randomness: [answer; 64],
                    })
                    .collect(),
            })
        };
        assert_eq!(answer_of(pending(0)), Answer::None);
        assert_eq!(answer_of(pending(2)), Answer::Partly(2));
        let fulfilled = RequestAccount::Fulfilled(FulfilledRequest {
            client: Pubkey::new_from_array([1; 32]),
            seed: [2; 32],
            randomness: [7; 64],
        });
        assert_eq!(answer_of(fulfilled), Answer::Fully([7; 64]));
    }

    /// The localnet network state is devnet's, but for its authorities:
    /// the localnet seed's keys, as many as devnet has.
    #[test]
    fn the_localnet_network_state_is_devnets_with_the_localnet_authorities() {
        let dir = std::env::temp_dir().join(format!("fixtures-orao-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let keys = Keys::localnet();
        write_localnet_accounts(&dir, &keys).unwrap();

        let read = |path: &Path| -> (Value, Vec<u8>) {
            let json: Value =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            let data = BASE64
                .decode(json["account"]["data"][0].as_str().unwrap())
                .unwrap();
            (json, data)
        };
        let fixtures = repo().join(FIXTURES);
        let (devnet_json, devnet_data) = read(&fixtures.join("network_state.json"));
        let (localnet_json, localnet_data) = read(&dir.join("network_state.json"));
        assert_eq!(localnet_json["pubkey"], devnet_json["pubkey"]);
        assert_eq!(localnet_data.len(), devnet_data.len());
        let devnet = NetworkState::try_deserialize(&mut devnet_data.as_slice()).unwrap();
        let localnet = NetworkState::try_deserialize(&mut localnet_data.as_slice()).unwrap();
        let authorities: Vec<Pubkey> = (0..devnet.config.fulfillment_authorities.len())
            .map(|index| localnet_authority(&keys, index).pubkey())
            .collect();
        assert_eq!(localnet.config.fulfillment_authorities, authorities);
        assert_ne!(
            localnet.config.fulfillment_authorities,
            devnet.config.fulfillment_authorities
        );
        assert_eq!(localnet.config.treasury, devnet.config.treasury);
        assert_eq!(localnet.config.request_fee, devnet.config.request_fee);
        assert_eq!(localnet.num_received, devnet.num_received);
        assert_eq!(
            std::fs::read(dir.join("treasury.json")).unwrap(),
            std::fs::read(fixtures.join("treasury.json")).unwrap()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
