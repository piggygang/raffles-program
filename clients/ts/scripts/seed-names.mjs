// The seeds of an address that instructions derive from differently named
// values. Codama names a seed after the argument or the account its value
// comes from, and takes two derivations with differently named seeds for two
// addresses: it would generate a second address function, named after an
// instruction, and rename the first when an instruction is added.
//
// scripts/generate.mjs gives each seed here the name it has in the other
// derivations, and fails when it finds an address with two functions.

export const SEED_NAMES = [
  // A `CreatorEntry` is at `[b"creator", wallet]`. The registry instructions
  // take the wallet as an argument, and the two creates as their `creator`
  // account.
  { instruction: "create_raffle", account: "creator_entry", seed: "creator", named: "wallet" },
  { instruction: "create_core_raffle", account: "creator_entry", seed: "creator", named: "wallet" },
];
