# The rules of a fixture raffle

A fixture raffle is a raffle of the PiggyGang raffles program that `scripts/fixtures raffle` creates on a test cluster, devnet or a local validator, and takes from its create to its close. Its `rules_hash` is the sha256 of this file, byte for byte, and its `rules_uri` is where this file is published. Nothing in it is worth anything: the pigs are the fixture set's stand-ins, the prize is a test token, and the SOL is a test cluster's.

- **The prize** is one Test Prize Token (TPRZ), in the raffle's escrow from its create on. Once the raffle is closed, the winner hands it back to the creator, so that the fixture set's balances stay as they were.
- **The entries.** A wallet enters each of its stand-ins for SOL Gang, Girl Gang and Piggy Gang once, for an entry each, up to the raffle's entry cap. A wallet that has entered a pig of each of the three collections also has the Full Gang bonus, once.
- **The end, the cap and the bonus** are those that the raffle's create states, which the cluster's `Config` allows. The end is a few minutes after the create.
- **The draw.** Once the raffle has ended, anyone requests its draw from ORAO VRF, and ORAO's randomness picks the winning entry among all of them. Anyone then records the winner.
- **The prize goes to the winner,** who claims it. Then anyone closes the raffle's entry accounts, and each wallet has back the rent it paid for them, and closes the raffle, whose lamports go back to its creator.
