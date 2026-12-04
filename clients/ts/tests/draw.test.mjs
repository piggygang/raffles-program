// A draw's seed and its request account, which `src/draw.ts` writes by hand:
// the IDL can't say how either is made. So this file names what the others
// don't, `request_draw` and two of the IDL's constants, and holds the seed to
// the values that the program's own test holds `Raffle::draw_seed` to.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { getAddressDecoder, getAddressEncoder, getProgramDerivedAddress } from "@solana/kit";

import * as client from "../dist/index.js";

const idl = JSON.parse(readFileSync(new URL("../idl/raffles.json", import.meta.url), "utf8"));

/** A raffle whose address is `byte` 32 times. */
function raffleOf(byte) {
  return getAddressDecoder().decode(new Uint8Array(32).fill(byte));
}

test("a draw's seed is the sha256 of the prefix, the raffle, the request's number and the slot's hash", async () => {
  const [raffle, slotHash] = [raffleOf(1), new Uint8Array(32).fill(2)];
  const seed = await client.getDrawSeed({ raffle, request: 1, slotHash });

  // The program's own values.
  assert.equal(
    Buffer.from(seed).toString("hex"),
    "a4b005b44c38d3bf9ccae9cb234a7e45cf05c6535c5467e349c4a0095ac0dc33",
  );
  // And a second reading of the recipe, with the prefix as the IDL has it.
  const prefix = idl.constants.find((constant) => constant.name === "VRF_SEED_PREFIX");
  assert.equal(prefix.type, "bytes");
  const hashed = createHash("sha256")
    .update(Uint8Array.from(JSON.parse(prefix.value)))
    .update(getAddressEncoder().encode(raffle))
    // The number as a little-endian `u32`.
    .update(Uint8Array.from([1, 0, 0, 0]))
    .update(slotHash)
    .digest();
  assert.deepEqual(seed, Uint8Array.from(hashed));

  // Each part makes it another seed: the raffle, the number, and the hash.
  const others = [
    await client.getDrawSeed({ raffle: raffleOf(3), request: 1, slotHash }),
    await client.getDrawSeed({ raffle, request: 2, slotHash }),
    await client.getDrawSeed({ raffle, request: 257, slotHash }),
    await client.getDrawSeed({ raffle, request: 1, slotHash: new Uint8Array(32).fill(3) }),
  ];
  for (const other of others) assert.notDeepEqual(other, seed);
  assert.equal(new Set(others.map((other) => Buffer.from(other).toString("hex"))).size, others.length);
});

test("a draw's seed takes a request's number and a slot's hash, and nothing else", async () => {
  const [raffle, slotHash] = [raffleOf(1), new Uint8Array(32).fill(2)];

  // A request is numbered from 1, in a `u32`.
  for (const request of [0, -1, 1.5, 2 ** 32, Number.NaN]) {
    await assert.rejects(client.getDrawSeed({ raffle, request, slotHash }), `${request}`);
  }
  await client.getDrawSeed({ raffle, request: 2 ** 32 - 1, slotHash });
  // A hash is 32 bytes.
  for (const length of [0, 31, 33]) {
    await assert.rejects(client.getDrawSeed({ raffle, request: 1, slotHash: new Uint8Array(length) }), `${length}`);
  }
});

test("a draw's request account is ORAO's for the seed", async () => {
  const request = idl.instructions.find((instruction) => instruction.name === "request_draw");
  const vrfProgram = request.accounts.find((account) => account.name === "vrf_program").address;
  assert.equal(client.VRF_PROGRAM_ADDRESS, vrfProgram);

  const seed = await client.getDrawSeed({ raffle: raffleOf(1), request: 1, slotHash: new Uint8Array(32).fill(2) });
  const expected = await getProgramDerivedAddress({
    programAddress: vrfProgram,
    seeds: [new TextEncoder().encode("orao-vrf-randomness-request"), seed],
  });

  assert.deepEqual(await client.findVrfRequestPda({ seed }), expected);
  // ORAO's network state, which the IDL gives as a fixed address, derives
  // the same way: the builder places it without the caller.
  const [networkState] = await getProgramDerivedAddress({
    programAddress: vrfProgram,
    seeds: [new TextEncoder().encode("orao-vrf-network-configuration")],
  });
  assert.equal(request.accounts.find((account) => account.name === "vrf_network_state").address, networkState);
  // The window that a named slot has to be in is among the constants.
  assert.equal(client.VRF_SEED_SLOT_WINDOW, 152);
});
