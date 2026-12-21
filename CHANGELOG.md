# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this
project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
