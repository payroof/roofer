# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.7.0] - 2027-01-02

For Payroof 0.10 to 0.13, Stor 0.10 to 0.14 and Wallet 0.11.

### Added

- The end-to-end `scenarios`: ten merchants who are paid and get their money out while something goes
  wrong. Hundreds of token payments without gas on an `xpub` and on deposit contracts, an exchange
  that pays many orders in one transaction, a frozen address, a token that charges for transfers, a
  replaced block, spam and dust, a poker seat that is paid during a collection, an outage of the
  shop and of Payroof, a fee spike and two phones with the same words.

## [0.6.0] - 2026-12-31

For Payroof 0.10 to 0.13, Stor 0.10 and Wallet 0.10.

### Added

- The end-to-end `two_stores` test: one merchant with an `xpub` shop and a `create2` shop, eight
  customers, two networks. It follows the gas: nobody has any, a sale in the coin pays for some of
  the token sales or for all, the merchant picks the payer, the payer's coin disappears, a send
  is interrupted and resumed, and one shop's sales pay for the other's collection.

## [0.5.0] - 2026-12-30

For Payroof 0.10 to 0.13, Stor 0.10 and Wallet 0.9.

### Breaking

- A state directory of 0.4 cannot be used: Stor 0.10 starts from an empty database. `roofer up`
  says so; run `roofer reset --yes` (Wallet data is kept).

### Changed

- The end-to-end tests run against Stor 0.10: its tabs, and columns and settings found by name.
- The `purchase` test pays two orders to the one address of a product, told apart by their exact
  amount, and checks that the Wallet finds one address with both payments.
- The `marketplace` and `payments` tests read the Wallet's typed step results (`hash`, `reason`).

### Fixed

- `roofer up` and `roofer docker` start Stor under its new name: the command `stor`, the
  `STOR_*` keys, `/etc/stor/stor.toml` and port 8080 in the container.
- `roofer up` finds the macOS Wallet under its new name, `Payroof.app`.

## [0.4.0] - 2026-12-27

For Payroof 0.10, Stor 0.6 and Wallet 0.8.

### Breaking

- A state directory of 0.3 cannot be used: Payroof 0.10 and Stor 0.6 start from empty databases.
  `roofer up` says so; run `roofer reset --yes` (Wallet data and keys are kept).

### Changed

- The end-to-end tests use Payroof's new API, in which the token selects the project.

## [0.3.1] - 2026-12-26

For Payroof 0.9, Stor 0.5 and Wallet 0.7.

### Changed

- `roofer up` and the end-to-end tests need `solc` 0.9.0 and compile their tokens for Cancun,
  like Payroof's deposit factory.

## [0.3.0] - 2026-12-26

For Payroof 0.7.0, Stor 0.5.0 and Wallet 0.5.0.

### Breaking

- A state directory of 0.2.0 cannot be used: Payroof 0.7 and Stor 0.5 start from empty databases.
  `roofer up` says so; run `roofer reset --yes` (Wallet data and keys are kept).
- The end-to-end `holdings` test is gone, with Payroof's holdings index, path feed and outgoing
  movements.

### Added

- A documentation site, <https://payroof.github.io/roofer/>, with a guide for getting started.
- `roofer up` deploys Payroof's deposit factory on Anvil, deterministically and once, and offers
  deposit contracts (`create2` projects) there. The real networks get no factory.
- `PAYROOF_FEE_BPS` charges a test fee on new deposit addresses.
- `payments` end-to-end tests, for `bip32` and `create2` projects: checkout to delivery, restarts,
  late and delayed payments, expiry, a chain added later, stray payments, the Wallet's address
  list, full check and recovery, Send and collecting with Payroof stopped.

### Changed

- Generated configurations carry `retain_minimum` for every asset (0.0005 ETH and one token
  locally) and `create2_factory` on Anvil only.
- The end-to-end tests follow the new releases: the Wallet's `connect_project`, `project_sync`,
  full check, export/import and `sweep_preview`; Stor's webhook-only payment states, where a
  payment late by its block's time is left to the seller instead of delivered; Payroof's events
  with `index` and `block.time`.
- CI runs the end-to-end tests with Foundry 1.5.1.

## [0.2.0] - 2026-12-21

### Changed

- Rust 1.100.1 (`rust-toolchain.toml`) and `rust-version` 1.100. All dependencies of the CLI and
  of the end-to-end tests are at their latest releases, aligned with Payroof, Stor and the
  Wallet: anyhow 1.0.105, clap 4.6.10, libc 0.2.192, serde_json 1.0.157, altcha 1.1.0,
  sqlx 0.9.1, tokio 1.55.0, toml 1.2.3, zeroize 1.9.2.
- The end-to-end tests follow Wallet 0.4.0 (the core is built with the `ffi` and
  `local-development` features; it no longer stores payment addresses, only how far the
  project's path feed was read, and derives them; Collect and sweep are gone and one Send
  session, `send_open` / `send_plan` / `send_confirm` / `send_round`, moves money, drawing on
  Payroof's holdings index), Stor 0.4.0 (11-column Catalog, the `rows`, `file` and
  `download` source methods, sample Content rows, History rows for manual review and for each
  confirmed stray payment, and a payment in another token or network no longer sending the
  order to manual review: it stays awaiting payment, is flagged to refund, and a correct
  payment still delivers it) and Payroof 0.6.0 (holdings index, outgoing movements, the payer
  in `from`).
- `marketplace` and `send_max` use the Send session instead of the removed planning calls;
  the stray-payment checks and the History rows follow Stor's new behaviour.
- README refreshed: what roofer orchestrates, requirements and common tasks as tables.

### Added

- `holdings` end-to-end test: the real Payroof binary, Anvil and the Wallet core with a
  project of 30 payment references paid in an ERC-20 and in coin on addresses with no gas.
  It checks the holdings totals and address pages (largest first, payers, derivation
  indexes), then a part Send and a Max Send of each asset to an outside address with
  automatic gas top-ups, the on-chain balances, and Payroof's holdings falling to what
  remains once the outgoing movements confirm. A payer on the local deny list holds its
  address back by default.

## [0.1.0] - 2026-10-25

- First public release.
- Run the local Payroof stack (Anvil, Payroof, Stor, Wallet) with `roofer up` and `roofer down`.
- Faucet and token tools: fund, send, balance, mine, and deploy ERC-20 tokens.
- Build and launch the Wallet on a paired iPhone with `roofer ios`.
- End-to-end tests and hardened container checks, plus a guided walkthrough with `roofer guide`.
