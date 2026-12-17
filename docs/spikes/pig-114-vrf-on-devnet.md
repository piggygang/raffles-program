# Spike: VRF on devnet

|  |  |
| --- | --- |
| Scope | The Switchboard On-Demand half. The compute and account budget moved to the [claim spike](pig-133-claim-entries-budget.md). |
| Date | 2026-11-08 |
| Switchboard On-Demand | **No-go.** The service shut down in September 2026. |
| ORAO VRF | **Go for devnet and the E2E milestone.** Mainnet needs the team to accept ORAO's trust model (section 2.5). The [security checklist](../security.md) accepts it as RISK-3. |
| Still to run | Nothing here. The spike was removed once `fulfill_draw` landed, before its active measurement on devnet ran: a draw of the raffles program on devnet takes its place (section 6). |

## Summary

- Switchboard On-Demand no longer works. Switchboard announced its shutdown on 18–19 September 2026, and support ended on 25 September. Every oracle on the devnet and mainnet randomness queues stopped heartbeating in early October. That is the VRF decision's revisit trigger ("the on-demand service is deprecated"), so the draw moves to ORAO, its named fallback (spec D3), behind the provider seam.
- ORAO is healthy on devnet. All 247 requests in an 11-hour sample were fulfilled, at a median of 7 slots (about 3 s) after the request landed. The slowest took 131 slots (section 2.2).
- A request costs 0.00165 SOL on devnet and 0.00185 SOL on mainnet: ORAO's fee plus the rent the fulfilled request account keeps for good. The crank adds two transaction fees.
- The flow is simpler than commit–reveal. A request creates an account from a seed, ORAO's authorities fulfill it on their own, and anyone can read the result. There is no reveal step and no reveal window to miss.
- The catch is trust. ORAO's randomness is the XOR of its authorities' Ed25519 signatures of the seed, and on mainnet ORAO holds all three authority keys. An authority that wanted a particular result could produce a different valid signature, and the program can't tell.

## 1. Switchboard On-Demand: no-go

What we found on 2026-11-08:

- **The announcement.** Switchboard Technology Labs said it was shutting down, deprecated every implementation with immediate effect, ended support on 25 September 2026 and pointed price-feed users to Pyth and RedStone ([Solana Compass](https://solanacompass.com/news/switchboard-oracle-protocol-shuts-down-giving-solana-defi-six-days-to-migrate), [Crypto Briefing](https://cryptobriefing.com/switchboard-oracle-shuts-down-migration/), [KuCoin](https://www.kucoin.com/news/flash/oracle-protocol-switchboard-announces-shutdown-services-to-end-on-september-25)).
- **The chain.** We read the accounts directly.
  - The devnet randomness queue (`EYiAmGSdsQTuCw413V5BzaruWuCCSDgTPtBGvLkXHbe7`) lists 9 oracles. The most recent heartbeat among them was about 30 days old, around 9 October, and every oracle's enclave quote had expired.
  - The mainnet queue (`A43DyUGA7s8eXPxqEjJY6EBu1KKbNgfxF8h17VAHn13w`) looks the same: 12 oracles, the newest heartbeat about 33 days old.
  - The latest SDK (`@switchboard-xyz/on-demand` 3.10.6) commits only to an oracle with a fresh heartbeat and a valid quote, so it would find none.
- **The infrastructure.** `crossbar.switchboard.xyz` and `docs.switchboard.xyz` no longer resolve.

Two things we learned on the way matter only if another commit–reveal provider comes up:

- Switchboard's reveal needs the randomness account's authority to sign. To keep reveals permissionless, the authority has to be a PDA of our program, with reveal done by CPI.
- The oracle's reveal endpoint takes the caller's RPC URL, so a keyed URL must never go there.

## 2. ORAO VRF

### 2.1 How it works

ORAO VRF is the program `VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y`, at the same address on devnet and mainnet. We use its Rust crate `orao-solana-vrf` 0.8.1 with only the `cpi` feature, which supports Anchor 1.2 on the Solana 3 crates.

1. **Request.** `request_v2(seed)` creates the request account, a PDA of the seed, and charges ORAO's fee. Whoever pays becomes the request's *client*. A zero seed or a seed already used fails.
2. **Fulfill.** ORAO's fulfillment authorities each send a transaction with an Ed25519 signature of the seed, which the Ed25519 precompile checks. Once a quorum of them has signed, the request holds the XOR of their signatures as its 64-byte randomness. The quorum is a strict two-thirds majority:

   | Cluster | Authorities | Quorum |
   | --- | --- | --- |
   | devnet | 4 | 3 |
   | mainnet | 3 | 3 |

   Fulfilling shrinks the account to its final size and refunds the difference to the client.
3. **Consume.** Our program reads the request account, checks that the address derives from its seed and that ORAO owns it, and uses the randomness. Nothing else has to be sent.

The LiteSVM tests run the real devnet ORAO binary, with test keys installed as fulfillment authorities. They confirm the whole path: the quorum, the XOR, the refund to the client, and that a late fulfillment of a superseded request settles nothing.

### 2.2 Health on devnet

`vrf-driver observe`, the spike's driver, read ORAO's recent devnet transactions, anyone's, and matched each request to its fulfillments. It sent nothing. It counted latency from the slot the request landed in to the slot of the fulfillment that completed the quorum.

| Sample | Requests | Fulfilled | Request → quorum, slots |
| --- | --- | --- | --- |
| 1,000 transactions, about 11 h, 2026-11-08 | 247 | 247 | p50 7, p90 9, p99 113, max 131 |
| 400 transactions, about 9.5 h, 2026-11-08 | 96 | 96 | min 4, p50 7, p90 29, p99 131, max 131 |

Every request completed with exactly three successful fulfillments, one per responding authority.

### 2.3 Cost

These figures use today's rent of 5,080 lamports per byte, including the 128-byte account overhead.

| Per request | devnet | mainnet |
| --- | --- | --- |
| ORAO fee | 300,000 | 500,000 |
| Rent the fulfilled request keeps (137 bytes, no instruction closes it) | 1,346,200 | 1,346,200 |
| **Total** | **1,646,200 (0.00165 SOL)** | **1,846,200 (0.00185 SOL)** |
| Also needed up front, refunded at fulfillment: rent of the pending request (749 bytes) beyond the kept 137 | 3,108,960 | 3,108,960 |

The crank pays two transaction fees per draw (request and fulfill), 5,000 lamports each at the base fee, plus any priority fee. The VRF decision estimated ORAO at "~0.001 SOL base + request-account rent". Today the base is half that on mainnet, and the rent dominates.

### 2.4 Compute

Measured on LiteSVM (Agave 4.2 runtime) for the spike's instructions. The real ones do more: `request_draw` uses about 32,900 compute units and `fulfill_draw` about 15,100, each with the two instructions of a priority fee ([instructions](../instructions.md), section 3).

| Instruction | Compute units |
| --- | --- |
| `request`: hash the seed, CPI `request_v2` paid by the vault | 22,669 |
| `request` adopting a request someone else made for the seed | 9,534 |
| `consume`: read the fulfilled request, pick the winner | 7,043 |

### 2.5 Failure modes and trust

- **Authority outage.** A request waits until a quorum of authorities answers. On mainnet that means all three, so one authority offline stalls every draw until it comes back. Re-requesting doesn't help, because a new request needs the same authorities. That is what spec E-D5's break-glass is for.
- **Bias.** Ed25519 doesn't force a signer to use deterministic nonces, so an authority can produce many valid signatures of the same seed, and the program can't tell which is canonical.
  - The authority that completes the quorum can see the earlier responses on chain. It could pick a signature that makes the XOR land on the winner it wants.
  - On mainnet, ORAO runs all three authorities, so a draw is fair only if ORAO and its keys are honest.
  - This is sharper than the VRF decision's "trusting a smaller operator set". The team should accept it explicitly in that decision's revision, or look for a source no operator can steer. A threshold beacon such as drand is one option; whether Solana can verify its signatures on-chain at a reasonable cost hasn't been checked.
- **Precomputation.** If the seed is known before entries close, ORAO's authorities could compute the outcome while entries are still open. Section 3 covers the mitigation.
- **Seed squatting.** If the seed is predictable, anyone can create the request account for it first. Without handling, our request would then fail, again and again. The spike adopts such a request instead: its randomness depends only on the seed, so the squatter gains nothing and only pays the fee.
- **Late fulfillment.** After a re-request, ORAO may still fulfill the old request. `consume` only reads the draw's latest seed, so the old result is ignored.

## 3. What this means for the program

The spike program, `programs/vrf-spike`, had the shape of the two draw instructions.

**What `request_draw` made of these notes (2026-12-04).** It landed in the raffles program on them, with two changes ([instructions](../instructions.md), sections 3 and 8):

- **The slot.** The seed mixes in the hash of a slot that the caller names, one of the 152 newest, and not the hash of the newest one. No client knows the newest hash of the slot its transaction lands in, so point 2 under "Entropy from after the close" can't be driven as it stands.
- **A request that exists.** The program refuses it, where the notes adopt it. With a slot's hash in the seed, a seed that somebody asked ORAO for first is replaced by the next slot's. Adopting it would let whoever sends `request_draw` look at ORAO's answer before the raffle is bound to it. The second and third assumption of point 3 fall away with that.

The rest stands: who pays, the draw fee, the seed's other parts, `fulfill_draw` and the re-request, which landed later (below).

**What `fulfill_draw` made of them (2026-12-04).** It landed with the notes' winning entry, and two changes ([instructions](../instructions.md), sections 3 and 8):

- **The request account is untyped.** The instruction takes it as an account of no type, checks its address itself, as `request_draw` does, and reads it with ORAO's type in the program. Anchor's `Account<RandomnessV2>` would bring ORAO's types into the IDL, and the clients with it.
- **It takes the winner's position too.** The spec's finalize is the same instruction: it reads ORAO's answer and takes the position whose ranges hold the winning entry, so the winner, `drawn_at` and Drawn land together.

**What asking again made of them (2026-12-04).** The re-request landed as the notes have it below, and the break-glass cancel follows the same rule ([instructions](../instructions.md), sections 3 and 8):

- **The retry timeout is 750 slots,** about five minutes, from the slot the latest request ran in: "a few minutes", for an answer that came within 131 slots at the slowest.
- **A re-request reads the latest request's account,** and asks again only while it is unanswered. The spike skipped that check.
- **The break-glass cancel reads it too.** Seven days after the first request the authority cancels a raffle whose latest request is unanswered, and no other: a result that is already public stands there as well.

- **Who pays.** Each raffle gets a vault: a PDA without data, funded with the creator's draw fee at `create_raffle`. The program signs for the vault in the `request_v2` CPI, so `request_draw` is permissionless and the crank pays only its transaction fee, as spec §8 wants. Fulfillment refunds come back to the vault, and `close_raffle` returns what is left.
- **The draw fee.** Budget for the worst case, every attempt pending at once. A re-request happens because the previous request hasn't been fulfilled, so that request still holds its full pending rent.
  - Per attempt: ORAO's fee plus 4,455,160 lamports of pending rent.
  - Once: the vault's own rent-exempt minimum, 650,240 lamports today.

  At most three attempts on mainnet need 3 × (500,000 + 4,455,160) + 650,240 = 15,515,720 lamports (0.0155 SOL). Each fulfilled request refunds 3,108,960 to the vault, and `close_raffle` returns what is left. Rent per byte has already dropped once, from 6,960 to 5,080, so compute the fee from the Rent sysvar at create time.
- **The seed.** It has to be unique per raffle and attempt, and never zero. It also must not repeat for a later raffle at the same address, or that raffle would adopt the old one's fulfilled request. The spike uses `sha256("vrf-spike" ‖ draw ‖ attempt)` and never closes a draw, so the attempt count never restarts.
- **Entropy from after the close.** This is guidance for `request_draw`; the spike's seed has no slot hash. Mix in something that doesn't exist before entries close, so nobody can compute the outcome while entries are open. `request_draw` takes it and requests in the same instruction, so there is no window in which a known seed can lapse:
  1. It runs only once `now ≥ end_ts`, and it mixes the newest SlotHashes entry into the seed: the hash of the slot right before its own. That hash exists only once that slot ends. Entries in the executing slot read the same clock and are rejected, so no entry can land after the hash is known.
  2. The crank passes the slot it expects to be newest, and the request account derived from it. If the transaction lands later, the newest entry has moved on, so the check fails and the crank retries with the new newest slot. Each landing slot has exactly one valid hash, so the crank can't choose between hashes. Nothing expires, so a known result can't be discarded by letting it lapse; once the request exists, the re-request rule below protects it.
  3. The crank still chooses which slot to land in, so the draw is only as fair as three assumptions, which the VRF decision's revision should state:
     - **ORAO helps nobody choose.** Anyone holding a quorum of its authority keys, or given quorum signatures early, could compute each slot's outcome as soon as its hash exists, and send `request_draw` only in a slot they like. ORAO could steer the result through its signatures anyway (section 2.5), so this is part of the same trust in ORAO.
     - **ORAO never fulfills a request within the slot it lands in.** Otherwise anyone could request the newest seed themselves, see the result, and still land `request_draw` while that hash is the newest. The fastest fulfillment in section 2.2's 400-transaction sample took 4 slots, but a sample isn't a bound.
     - **An honest crank lands early.** Sending `request_draw` as soon as `end_ts` passes (section 4) narrows the window, but nothing guarantees the honest crank wins the race.
- **Adopting a squatted request.** If the request account already exists, check its address and owner and adopt it. The spike does this, and a test covers it.
- **`fulfill_draw`.**
  - Read the request as Anchor's `Account<RandomnessV2>` with `seeds::program` set to ORAO. That checks the owner, discriminator and address, so the program only has to require `fulfilled()`.
  - Then `winner_index = u64::from_le_bytes(randomness[..8]) % total_entries`, as spec §8 already says. The randomness is now 64 bytes, of which the first 8 are used.
- **Re-request (E-D4).** After the retry timeout, `request_draw` moves to the next attempt's seed, but only while the current request is still unfulfilled. Once it is fulfilled, the draw has to settle with that result, or a crank could discard a winner it doesn't like by re-requesting. `fulfill_draw` accepts only the latest seed. The slowest observed fulfillment took 131 slots, under a minute, so a retry timeout of a few minutes leaves ample margin. The spike skips the fulfillment check and re-requests whenever asked.
- **Compute limits.** About 23k CU for the spike's request and 7k for consume, before the real instructions' own work. Set the limits from measurements of `request_draw`.
- **Dependencies.** `programs/raffles` still depends on `switchboard-on-demand`. Replace it with `orao-solana-vrf` (`default-features = false, features = ["cpi"]`). That also removes the `getrandom` workaround, which only Switchboard needed. `request_draw` did both.

## 4. What this means for the crank

- **The loop.** There's nothing to commit or reveal:
  1. As soon as `end_ts` passes, send `request_draw`, naming the newest slot it sees (section 3), and again every slot until one lands. Waiting for the next tick would leave more slots to choose from for anyone who can learn outcomes early. Retrying every slot narrows that window, but it can't guarantee the honest crank lands first.
  2. Wait for the request account to show fulfilled. Poll it, or subscribe to ORAO's `Fulfill` event.
  3. Send `fulfill_draw`.

  On devnet, step 2 took a median of 7 slots.
- **The missed reveal window is gone**, a risk of the system design's and a step of its crank's draw. In its place:
  - an authority outage, which needs a timeout and an alert
  - re-requests, which spend part of the draw fee each time
- **Cost to the crank.** Two transaction fees per draw, plus one for each `request_draw` that lands late. ORAO's fee and the rent come from the raffle's vault.
- **`spikes/vrf-driver` was the seed** of the VRF driver. It sized the compute budget by simulating, re-signed when a blockhash expired, and treated a request someone else made as success, which `request_draw` refuses now. It went with the spike, and the repository's history has it.

## 5. Docs and issues to update

These belong to the design documents and the issues, so they're proposals, not edits:

- **The VRF decision** flips to ORAO. Its table needs today's numbers: cost 0.00185 SOL per request on mainnet, model Ed25519 multi-authority with a 3-of-3 quorum, trust in ORAO's three keys.
- **Spec D3, §8 and R14:** provider, randomness size and draw-fee sizing.
- **The crank's draw, and the risk of a missed reveal:** no reveal window. **The risk that Switchboard is unproven on devnet:** resolved, with Switchboard unavailable and ORAO healthy on devnet.
- **The `request_draw` issue:** "request_draw + Switchboard commit" becomes the ORAO request, with section 3 as the design notes.
- **The crank's driver:** the Switchboard commit/reveal driver becomes the ORAO request/fulfill driver (section 4).
- **`claim_entries` and the eligible-entries story:** their numbers come from the [claim spike](pig-133-claim-entries-budget.md), not from this spike.

## 6. Rerun it

The spike was removed once `request_draw` and `fulfill_draw` were whole in the raffles program. The tables above are the spike's own, as it measured them on 2026-11-08. The repository's history has `programs/vrf-spike` with its tests, and `spikes/vrf-driver`, which observed ORAO on devnet (section 2.2) and was to run the active measurement.

The active measurement never ran. A draw of the raffles program on devnet takes its place, from create to winner, with ORAO's own authorities. The raffles program's `draw` tests run ORAO's devnet program in LiteSVM, with keys of the tests' as its authorities, and measure the real instructions ([instructions](../instructions.md), sections 3 and 10):

```sh
anchor build --ignore-keys
cargo test -p raffles --test integration draw::a_request_fits -- --nocapture
cargo test -p raffles --test integration draw::fulfill_draw_fits -- --nocapture
```

They run against `programs/raffles/tests/fixtures/orao`, the devnet ORAO program and its network state, which `scripts/dump-orao-fixtures.sh` refreshes.
