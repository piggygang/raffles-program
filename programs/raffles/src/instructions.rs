//! One module per instruction: its accounts struct and its `handle_<name>`
//! function. `lib.rs` only dispatches. docs/instructions.md has what each one
//! takes, checks and emits. The test here holds its list to the code, and the
//! integration tests hold the list and every accounts table to the IDL.

pub mod accept_authority;
pub mod allowlist_add;
pub mod allowlist_remove;
pub mod cancel_raffle;
pub mod claim_core_prize;
pub mod claim_entries;
pub mod claim_prize;
pub mod close_core_raffle;
pub mod close_entry_accounts;
pub mod close_raffle;
pub mod create_core_raffle;
pub mod create_raffle;
pub mod creator_add;
pub mod creator_remove;
pub mod fulfill_draw;
pub mod init_config;
pub mod reclaim_core_prize;
pub mod reclaim_prize;
pub mod request_draw;
pub mod set_authority;
pub mod update_config;

pub use {
    accept_authority::*, allowlist_add::*, allowlist_remove::*, cancel_raffle::*,
    claim_core_prize::*, claim_entries::*, claim_prize::*, close_core_raffle::*,
    close_entry_accounts::*, close_raffle::*, create_core_raffle::*, create_raffle::*,
    creator_add::*, creator_remove::*, fulfill_draw::*, init_config::*, reclaim_core_prize::*,
    reclaim_prize::*, request_draw::*, set_authority::*, update_config::*,
};

#[cfg(test)]
mod tests {
    use {
        crate::{instruction, state::testing::INSTRUCTIONS},
        anchor_lang::Discriminator,
    };

    /// Each instruction by the name a client calls it, with its discriminator
    /// as the summary table's first columns. The integration tests check both
    /// against the IDL, which ties each name to its type here.
    macro_rules! summary_rows {
        ($($name:literal => $args:ident),+ $(,)?) => {
            vec![$({
                let discriminator: String = instruction::$args::DISCRIMINATOR
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                format!("| `{}` | `{discriminator}` |", $name)
            }),+]
        };
    }

    #[test]
    fn the_document_lists_every_instruction_with_its_discriminator() {
        let rows = summary_rows![
            "init_config" => InitConfig,
            "update_config" => UpdateConfig,
            "set_authority" => SetAuthority,
            "accept_authority" => AcceptAuthority,
            "creator_add" => CreatorAdd,
            "creator_remove" => CreatorRemove,
            "allowlist_add" => AllowlistAdd,
            "allowlist_remove" => AllowlistRemove,
            "create_raffle" => CreateRaffle,
            "create_core_raffle" => CreateCoreRaffle,
            "claim_entries" => ClaimEntries,
            "request_draw" => RequestDraw,
            "fulfill_draw" => FulfillDraw,
            "cancel_raffle" => CancelRaffle,
            "claim_prize" => ClaimPrize,
            "claim_core_prize" => ClaimCorePrize,
            "reclaim_prize" => ReclaimPrize,
            "reclaim_core_prize" => ReclaimCorePrize,
            "close_entry_accounts" => CloseEntryAccounts,
            "close_raffle" => CloseRaffle,
            "close_core_raffle" => CloseCoreRaffle,
        ];

        INSTRUCTIONS.assert_table("## 2. The instructions", "", &rows);
        // Each has its section, in the same order, and nothing else has one.
        let names: Vec<String> = rows
            .iter()
            .map(|row| row.split('`').nth(1).unwrap().to_owned())
            .collect();
        assert_eq!(INSTRUCTIONS.subsections("## 3. Accounts and checks"), names);
    }
}
