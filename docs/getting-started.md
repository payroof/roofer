---
title: Getting started
description: Install Roofer, start the local Payroof stack and walk through a first purchase.
---

# Getting started

Roofer starts a test chain, Payroof, Stor and the Wallet on your machine. Nothing here touches real
money.

## 1. Check what you need

| For | You need |
|---|---|
| Everything | Rust, in the version of [`rust-toolchain.toml`](../rust-toolchain.toml), and `lsof` |
| Chain and tokens | [Foundry](https://getfoundry.sh) (`anvil`, `cast`) and `solc` 0.9.0 |
| The Wallet app | macOS with Xcode and `xcodegen`. Without them, use `--no-wallet` |
| New stores | A Google service-account key; see [environment variables](environment.md) |
| `roofer docker` | Docker |

## 2. Get the projects

Roofer builds the projects from source, side by side in one directory:

```sh
mkdir payroof-workspace && cd payroof-workspace
for project in payroof stor wallet; do
  git clone https://github.com/payroof/$project
done
```

## 3. Install Roofer

```sh
brew install payroof/tap/roofer     # or: cargo install roofer
```

Prebuilt binaries are on [GitHub Releases](https://github.com/payroof/roofer/releases).

> [!NOTE]
> `roofer up` builds offline. Run `cargo fetch` once in `payroof/`, `stor/` and `wallet/` before the first
> start, so that their dependencies are there.

## 4. Start the stack

From anywhere inside the workspace:

```sh
roofer up        # build and start everything, then open the Wallet
roofer status    # what is running, and where
roofer guide     # a walkthrough of a first purchase
```

`roofer guide` leads you through tokens, a store, the Wallet, a purchase and collecting the money.

## 5. Stop, or start over

```sh
roofer down          # stop everything and keep the data
roofer reset --yes   # also delete the chain, databases, stores and tokens
```

> [!WARNING]
> By default anyone on your network can reach the running services, including the chain with its unlocked
> test accounts. Set `PAYROOF_BIND_HOST=127.0.0.1` to keep them on your machine.

Something not working? See [troubleshooting](troubleshooting.md).
