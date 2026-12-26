---
title: Commands
description: Every Roofer command with its options.
---

# Commands

`roofer <command> --help` documents every option. State, secrets and logs live in
`.local/manual/` at the workspace root.

| Command | Description |
| --- | --- |
| `roofer up [--no-build] [--rebuild-wallet] [--no-wallet] [--web] [--ios]` | Build (offline), start Anvil + Payroof + Stor, deploy the deposit factory on Anvil, open the Wallet (alias `start`) |
| `roofer down` | Stop everything; chain state kept (alias `stop`) |
| `roofer restart [up options]` | `down` + `up` |
| `roofer status` | Processes, readiness, block height, stores, tokens (alias `st`) |
| `roofer logs [all\|anvil\|payroof\|stor]` | Follow logs |
| `roofer tokens` | Anvil tokens with the exact values for Wallet → Add token |
| `roofer token add SYMBOL [DECIMALS] [NAME] [SUPPLY]` | Deploy an ERC-20 and register it with Payroof |
| `roofer fund ADDRESS [ETH] [TOKENS]` | Faucet: ETH (10) + every token (1000) |
| `roofer send ASSET AMOUNT ADDRESS` | Send ETH or a token from the faucet (e.g. pay a checkout) |
| `roofer balance ADDRESS` | ETH + token balances (alias `bal`) |
| `roofer mine [N]` | Mine N blocks now (3) |
| `roofer accounts` | Standard Anvil dev accounts |
| `roofer wallet` | (Re)open the local Wallet app |
| `roofer ios [--device NAME] [--local] [--no-build]` | Build, install and launch the Wallet on a paired iPhone (see [iOS](ios.md)) |
| `roofer reset --yes [--wallet]` | Stop and delete chain, databases and tokens |
| `roofer e2e [CARGO TEST ARGS]` | End-to-end tests (alias `test`; see [e2e](e2e.md)) |
| `roofer docker` | Hardened container checks of Payroof and Stor |
| `roofer guide` | Walkthrough: tokens → store → wallet → purchase → balances → send or collect |

## Notes

- `up` builds offline (`cargo --offline`); the Wallet app is rebuilt only when its sources
  changed, or with `--rebuild-wallet`.
- `up` deploys Payroof's deposit factory on Anvil through the deterministic deployment proxy
  (`payroof/contracts/factory.creation.hex`, at `deployed_factory` of `contracts/vectors.json`),
  once: it stays across restarts. Only the Anvil chain gets `create2_factory`; the contracts are
  not audited, so the real networks offer regular addresses only.
- Addresses are kept for good after a confirmed transfer of at least `retain_minimum`: 0.0005 ETH
  and one token on Anvil. `PAYROOF_FEE_BPS` charges a test fee on new deposit addresses.
- The state directory belongs to one release. `up` refuses the databases of an earlier one and
  asks for `roofer reset --yes`.
- `reset` keeps Wallet data unless `--wallet` is given. Payroof's new database is empty: an
  account that already had a project cannot register again (its addresses would be issued
  twice), so connect a new account.
- `roofer docker` builds the Payroof and Stor images and runs them together, hardened as in
  their `compose.yaml` files (read-only, no capabilities, no privilege escalation, UID
  10001), against an Anvil chain on this host: image size and user, compose validity, the
  built-in healthcheck, readiness, public routes, chain scanning from the container, the
  network alias, no shell, and a clean stop on SIGTERM.
- Without installing, run from a checkout with
  `cargo run --manifest-path roofer/Cargo.toml -- <command>`.
