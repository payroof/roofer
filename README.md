# roofer

**One command to run the whole local Payroof stack, and to test it end to end.**

`roofer` starts an Anvil chain (with Payroof's deposit factory), Payroof, Stor and the
isolated Payroof Wallet on your machine, acts as the faucet, and runs the end-to-end tests of the three projects together.

```text
                 roofer  (up, down, status, logs, e2e)
                                  |
     +----------+----------+-----+-----+-----------+
     |          |          |           |           |
   Anvil     Payroof      Stor       Wallet      faucet
   chain     payments    stores    (macOS/iOS)  fund, send,
     ^          |  ^        |           |        mine, tokens
     |          |  +--------+-----------+
     |          |   webhooks   project, store, collect
     +----------+--- customers pay, Payroof watches the chain
```

| You want to | Run |
| --- | --- |
| Start or stop the local stack | `roofer up`, `roofer down` |
| Get test money and tokens | `roofer fund`, `roofer send`, `roofer token add` |
| Try it on an iPhone | `roofer ios` |
| Check the projects work together (purchases, both address modes, Send, collecting) | `roofer e2e`, `roofer docker` |
| Be walked through it | `roofer guide` |

## Requirements

| Needed for | Requirement |
| --- | --- |
| Everything | Rust 1.100.1 (pinned in [`rust-toolchain.toml`](rust-toolchain.toml)) and `lsof` |
| Chain and tokens | [Foundry](https://getfoundry.sh) (`anvil`, `cast`) and `solc` 0.9.0 |
| The stack | Sibling checkouts `payroof/`, `stor/` and `wallet/` next to `roofer/` |
| Wallet apps | macOS with Xcode and `xcodegen` (skip with `--no-wallet`) |
| `roofer docker` | Docker |

## Install

```sh
brew install payroof/tap/roofer
```

```sh
cargo install roofer
```

Or download a prebuilt binary from
[GitHub Releases](https://github.com/payroof/roofer/releases).

## Quick start

From anywhere inside your workspace (or with `ROOFER_ROOT=/path/to/workspace`):

```sh
roofer up        # build, start Anvil + Payroof + Stor, open the Wallet
roofer guide     # walkthrough: tokens, store, wallet, purchase, balances, send or collect
roofer status    # what is running
roofer down      # stop everything (chain state is kept)
```

`roofer --help` and `roofer <command> --help` document every option.

## Documentation

Read it at **[payroof.github.io/roofer](https://payroof.github.io/roofer/)**, or here:

- [Getting started](docs/getting-started.md)
- [Commands](docs/commands.md)
- [Environment variables](docs/environment.md)
- [iOS and Apple signing](docs/ios.md)
- [End-to-end tests](docs/e2e.md): a purchase, a busy marketplace, and the money of both address modes from checkout to Send and collect
- [Workspace layout](docs/workspace.md)
- [Troubleshooting](docs/troubleshooting.md)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option.
