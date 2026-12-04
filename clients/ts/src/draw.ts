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
