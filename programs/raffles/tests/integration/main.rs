//! Integration tests on LiteSVM: the program `anchor build` produced, next to
//! Token Metadata, mpl-core and Squads v4 as mainnet runs them, and ORAO VRF
//! as devnet runs it, which `scripts/fetch-programs.sh` dumps into
//! `tests/fixtures`.
//!
//! One test binary with modules, so the suite links LiteSVM once.

// Test code may panic, index and compute freely; the workspace lints are for
// program code, the pedantic group's among them.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::pedantic,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::wildcard_enum_match_arm
)]

mod authority;
mod cancel;
mod claim;
mod close;
mod close_raffle;
mod config;
mod create;
mod create_core;
mod documents;
mod draw;
mod edge_cases;
mod harness;
mod interface;
mod lifecycle;
mod metaplex;
mod orao;
mod prize;
mod registry;
mod security;
mod squads;
mod vault;
