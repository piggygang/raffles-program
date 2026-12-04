import {
  type Address,
  type ProgramDerivedAddress,
  type ReadonlyUint8Array,
  getAddressEncoder,
  getProgramDerivedAddress,
} from "@solana/kit";

import { VRF_SEED_PREFIX } from "./generated/index.js";

/**
 * ORAO VRF, which a draw's randomness comes from: at the same address on
 * devnet and on mainnet. `request_draw` takes it as `vrfProgram`, where the
 * IDL places it.
 */
export const VRF_PROGRAM_ADDRESS =
  "VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y" as Address<"VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y">;

/**
 * The seed of a raffle's `request`-th randomness request, counted from 1:
 * what `request_draw` asks the VRF provider for, and what the request
 * account's address derives from (`findVrfRequestPda`).
 *
 * It is the sha256 of `VRF_SEED_PREFIX`, the raffle's address, the number as
 * a little-endian `u32`, and `slotHash`: the 32-byte hash of the slot that
 * the request names in its `slot` argument. That slot is one of the
 * `VRF_SEED_SLOT_WINDOW` newest entries of the SlotHashes sysvar, whose data
 * is its count of entries in 8 bytes, then the entries from the newest slot
 * down: a slot as a little-endian `u64`, then its hash.
 *
 * A raffle's first request is number 1, and a later one is the raffle's
 * `vrfRequests` plus 1 (docs/instructions.md).
 */
export async function getDrawSeed(input: {
  raffle: Address;
  request: number;
  slotHash: ReadonlyUint8Array;
}): Promise<Uint8Array> {
  const { raffle, request, slotHash } = input;
  if (slotHash.length !== 32) {
    throw new Error(`a slot's hash is 32 bytes, and this one ${slotHash.length}`);
  }
  if (!Number.isInteger(request) || request < 1 || request > 0xffff_ffff) {
    throw new Error(`a request's number is 1 to 4,294,967,295, and this one ${request}`);
  }
  const address = getAddressEncoder().encode(raffle);
  const bytes = new Uint8Array(VRF_SEED_PREFIX.length + address.length + 4 + slotHash.length);
  bytes.set(VRF_SEED_PREFIX, 0);
  bytes.set(address, VRF_SEED_PREFIX.length);
  new DataView(bytes.buffer).setUint32(VRF_SEED_PREFIX.length + address.length, request, true);
  bytes.set(slotHash, VRF_SEED_PREFIX.length + address.length + 4);
  return new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
}

/**
 * The VRF provider's request account for `seed`, a draw's seed as
 * `getDrawSeed` makes it: `request_draw` takes it as `vrfRequest`, and ORAO
 * creates it there. The randomness is in it once ORAO's authorities have
 * answered.
 */
export async function findVrfRequestPda(input: {
  seed: ReadonlyUint8Array;
}): Promise<ProgramDerivedAddress> {
  return await getProgramDerivedAddress({
    programAddress: VRF_PROGRAM_ADDRESS,
    seeds: ["orao-vrf-randomness-request", input.seed],
  });
}

/**
 * The entry that a raffle's draw picks from `randomness`, among the raffle's
 * `totalEntries`: the first 8 bytes of the randomness as a little-endian
 * `u64`, modulo `totalEntries`. `null` for a raffle without an entry, which
 * has no draw. The entry position whose ranges hold the index is the one
 * that `fulfill_draw` takes as the winner's.
 *
 * The randomness is ORAO's answer to the raffle's latest request: in the data
 * of the request account for the raffle's `vrfSeed` (`findVrfRequestPda`),
 * byte 8 is 1 once a quorum of ORAO's authorities has answered, and the
 * randomness is the 64 bytes from offset 73 (docs/instructions.md).
 */
export function getWinnerIndex(input: { randomness: ReadonlyUint8Array; totalEntries: number }): number | null {
  const { randomness, totalEntries } = input;
  if (randomness.length !== 64) {
    throw new Error(`a draw's randomness is 64 bytes, and this one ${randomness.length}`);
  }
  if (!Number.isInteger(totalEntries) || totalEntries < 0 || totalEntries > 0xffff_ffff) {
    throw new Error(`a raffle has 0 to 4,294,967,295 entries, and this one ${totalEntries}`);
  }
  if (totalEntries === 0) return null;
  const first = new DataView(randomness.buffer, randomness.byteOffset, 8).getBigUint64(0, true);
  return Number(first % BigInt(totalEntries));
}
