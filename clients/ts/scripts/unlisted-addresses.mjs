// The program's addresses that no instruction names among its own accounts.
// The IDL derives an address where an instruction's accounts give its seeds,
// and Codama makes an address function of each. An address that an
// instruction only takes after its own accounts isn't in the IDL at all, and
// would have no function.
//
// scripts/generate.mjs adds a function for each address here, and
// tests/client.test.mjs holds each function to these seeds. The prefix is one
// of the IDL's constants, so it is the program's own.

export const UNLISTED_ADDRESSES = [
  // An `EntryReceipt` is at `[b"receipt", raffle, nft]`. `claim_entries` takes
  // each NFT's receipt after the NFT's own accounts, where the caller appends
  // it: `nft` is a Token Metadata NFT's mint, or a Core asset.
  { account: "entry_receipt", prefix: "RECEIPT_SEED", seeds: ["raffle", "nft"] },
];
