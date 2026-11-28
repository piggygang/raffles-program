// The accounts an instruction takes at the address that one of its arguments
// names. Anchor's `address = <argument>` constraint isn't in the IDL, which
// lists such an account without saying where it is. A caller would have to
// give the same address twice, and nothing would hold the two together.
//
// scripts/generate.mjs makes the argument the account's default, and
// tests/client.test.mjs expects every builder to place it.

export const ARGUMENT_ACCOUNTS = [
  // The mint or the Core collection that the entry admits. The program reads
  // it, and fails with `ConstraintAddress` unless it is at `address`.
  { instruction: "allowlist_add", account: "prize", argument: "address" },
];
