# @piggygang/raffles-client

The TypeScript client of the [PiggyGang Raffles program](https://github.com/piggygang/raffles-program) at one release. [Codama](https://github.com/codama-idl/codama) generates it from the program's IDL, so it can't describe an interface other than its release's.

```ts
import {
  RAFFLES_PROGRAM_ADDRESS,
  VERSION,
  getEventData,
  identifyRafflesEvent,
  parseRaffleCreatedEvent,
  RafflesEvent,
} from "@piggygang/raffles-client";
import idl from "@piggygang/raffles-client/idl.json" with { type: "json" };
```

An instruction takes its signer and its arguments, and derives the rest:

```ts
import { getUpdateConfigInstructionAsync } from "@piggygang/raffles-client";

// A pause: the one setting it names. `null` leaves a setting as it is.
const pause = await getUpdateConfigInstructionAsync({
  authority, // a TransactionSigner: `Config.authority`
  update: {
    paused: true,
    membershipRules: null,
    entryCap: null,
    fullGangBonus: null,
    minDuration: null,
    maxDuration: null,
  },
});
```

- **What it has:** an instruction builder and parser for each instruction, a codec for each account, event and type, the errors with their messages, and the constants.
- **An instruction's arguments are the IDL's:** `update_config` takes `update`, a `ConfigUpdate`, and `create_raffle` its `terms`, a `RaffleTerms`. The `…Async` builders place `Config`, a registry entry, the event authority and the program themselves, and `allowlist_add`'s `prize` at its `address` argument.
- **`create_raffle` takes four accounts from its caller:** the creator, the prize's mint, the `PrizeEntry` that admits it, and the token account it comes from. The `…Async` builder places the raffle, its draw-fee vault, the creator's entry, the prize's metadata and the escrow. A string in `terms` is limited in bytes of UTF-8, not in characters: check the lengths before building the instruction.
- **`claim_entries` takes the wallet and the raffle,** and `ruleIndexes`: one byte for each NFT. The `…Async` builder places the wallet's position in the raffle. The caller appends each NFT's accounts to the instruction's `accounts`, in that order: for a Token Metadata NFT, the wallet's token account and the mint's metadata account, and for a Core asset the asset itself, all read-only. After them comes the NFT's receipt, writable: `findEntryReceiptPda({ raffle, nft })`, where `nft` is the mint or the asset. The IDL lists an instruction's own accounts, and none of these.
- **`request_draw` takes the raffle, ORAO's treasury and the request account,** and `slot`: a recent slot whose hash the request's seed mixes in. Nothing signs. The caller reads the newest slot and its hash from the SlotHashes sysvar, and the treasury from ORAO's network state. `getDrawSeed({ raffle, request: 1, slotHash })` makes the seed, and `findVrfRequestPda({ seed })` the request account's address. The `…Async` builder places the raffle's vault and the accounts that the IDL fixes.
- **A later request asks again** once `VRF_RETRY_TIMEOUT_SLOTS` have passed since the raffle's `vrfRequestedSlot`, while none of ORAO's authorities has answered. Its number is the raffle's `vrfRequests` plus 1, and it takes `vrfPreviousRequest` too: `findVrfRequestPda({ seed: raffle.vrfSeed })`. A first request leaves `vrfPreviousRequest` out, and the builder puts the program's address there.
- **`cancel_raffle` takes the authority, which signs, and the raffle,** and `reason`: a `CancelReason`'s byte. The break-glass cancel of a raffle that is Drawing takes `vrfRequest` too, ORAO's request account for the raffle's `vrfSeed`, and the reason 4, `DrawStuck`.
- **`close_entry_accounts` takes the raffle,** and nothing signs. The caller appends each entry account it closes to the instruction's `accounts`, writable, with the wallet that the account names right after it, writable too: `findEntryPositionPda({ raffle, wallet })` or `findEntryReceiptPda({ raffle, nft })`. Each account's rent goes to that wallet. The IDL lists none of them.
- **`close_raffle` takes the raffle, its `creator` and its `prizeMint`,** and nothing signs: anyone sends it once the raffle is settled or cancelled, its prize is out and its entry accounts are closed. The `…Async` builder places the vault and the escrow. `close_core_raffle` takes the raffle and its `creator`, for a raffle of a Core asset. Every lamport of the raffle goes to that creator.
- **A byte field of fixed length is made to fit.** `creator_add`'s `label` and a membership rule's `symbol` are padded with zero bytes when shorter, and cut without an error when longer. Check the length before building the instruction.
- **It is built on [`@solana/kit`](https://github.com/anza-xyz/kit),** a peer dependency, version 8.5 or later.
- **ES modules only.**
- **One version with the program.** `VERSION` is the release, and the program's repository says which cluster runs it: [`deployments.json`](https://github.com/piggygang/raffles-program/blob/main/deployments.json).

How to pin a release, and what the client doesn't have yet: [docs/releases.md](https://github.com/piggygang/raffles-program/blob/main/docs/releases.md). The accounts, the events and the instructions: [docs/account-model.md](https://github.com/piggygang/raffles-program/blob/main/docs/account-model.md), [docs/events.md](https://github.com/piggygang/raffles-program/blob/main/docs/events.md) and [docs/instructions.md](https://github.com/piggygang/raffles-program/blob/main/docs/instructions.md).

## Building it

Nothing generated is committed. From `clients/ts`:

```sh
npm ci --ignore-scripts
npm run build    # scripts/generate.mjs, then tsc
npm test
```

`npm run build` reads `idls/raffles.json`, the IDL of record, and writes `src/generated`, `src/release.ts`, `idl/` and `dist/`.

The tests encode a value of every type in the IDL with a second implementation of Borsh, `tests/reference.mjs`, and require each generated codec to agree in both directions. They build every instruction too, and require its accounts to be where the IDL places them. They name nothing from the interface, so they need no change when it grows. `tests/draw.test.mjs` is the exception, for the one thing here that is written by hand from the interface: it holds a draw's seed to the values that the program's own test has.
