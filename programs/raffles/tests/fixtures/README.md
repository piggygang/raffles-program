# Program fixtures

Mainnet programs the LiteSVM tests load, written by `scripts/dump-fixtures.sh`. Don't edit by hand.

| File | Program | Last deployed slot | Upgradeable |
| --- | --- | --- | --- |
| `mpl_token_metadata.so` | `metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s` | 380725176 | no |
| `mpl_core.so` | `CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d` | 455005931 | yes |
| `squads_multisig.so` | `SQDS4ep65T869zMMBKyuUq6aD6EgTu8psMjkvj52pCf` | 302582236 | no |

Accounts of those programs, in the `solana account --output json` format, read at slot 476633226:

| File | Account | Is |
| --- | --- | --- |
| `squads_program_config.json` | `BSTq9w3kZwNwpBXJEvTZz2G9ZTNyKBvoSeXMvwb4cNZr` | Squads' program config: the multisig creation fee, and the treasury it goes to |
| `piggy_gang_collection.json` | `J3nHgSDJj6CPj2ypuDWNuvuiYii965RcSmFAPQVDWA18` | Piggy Gang's Core collection, as mpl-core holds it |
| `piggy_gang_asset.json` | `12ruPvhouMCmAQRTMXhxmeu4NsTd3BXv6ZjCqgXvXvvA` | Piggy Gang #2369, a Core asset of that collection |

And two that the PIG-133 claim spike's dump script read at slot 467373812, copied here from the spike's fixtures before the spike was removed. The next run of `scripts/dump-fixtures.sh` reads them with the rest:

| File | Account | Is |
| --- | --- | --- |
| `sol_gang_metadata.json` | `AzDYEUbWsA3z5QvmQU3M22yYctnmap2KEWgQHLgsazoD` | Token Metadata's account for SOL Gang #6545, the mint `CVqmUYDPX4FgVjoTCLASdt4Nz3TUgKEV8KCYoxrwcUuv` |
| `girl_gang_metadata.json` | `EeXZ1TeLuBTfDh3VA1uMx1b7WD13984Pf28xQ7fZE3gM` | Token Metadata's account for Girl Gang #1310, the mint `Dk1cJAAYPMa6Y39Qs31Jo8EofTJqJFFE62FXDdtyRQmN` |

`stand-ins/` isn't written here: `scripts/fixtures/localnet.sh` dumps the fixture set's stand-ins and look-alikes into it, with a README of its own.

Nor is `orao/`: `scripts/dump-orao-fixtures.sh` dumps devnet's ORAO VRF program and its accounts into it, with a README of its own.
