---
title: End-to-end tests
description: What the end-to-end tests of Payroof, Stor and the Wallet cover, and how to run them.
---

# End-to-end tests

`roofer e2e` builds `payroof` in release mode, then runs `cargo test -p roofer-e2e`
(extra arguments go to cargo, e.g. `roofer e2e --test purchase -- --nocapture`). The
[`e2e`](../e2e) crate depends on Stor and the Wallet core by path, so the projects stay
independent; it is part of the repository but not of the published crate. It needs
`anvil` and `cast` (Foundry) and `solc` 0.9.0 on `PATH`. Test tokens target Cancun,
like the Payroof factory. Every service binds a random loopback port: the
tests do not conflict with a running `roofer up`.

## `purchase`

`e2e/tests/purchase.rs` runs one purchase through the whole system on a local Anvil chain:

1. The Wallet core registers a project on the real `payroof` binary.
2. The Wallet creates the project's store on Stor (`stortop`, embedded with an in-memory
   sheet source, since Google Sheets is not reachable from a test).
3. Stor syncs the sheet, connects to Payroof and registers its webhook.
4. Two customers check out the same product and pay to its one address on Anvil.
5. Payroof confirms the transfers and signs webhooks; Stor tells the orders apart by their
   exact amount, delivers them and lists them on the Orders tab.
6. The Wallet reads the project's address list and derives the same payment address from
   its own keys.

## `payments`

`e2e/tests/payments.rs` follows the money of a store on two Anvil chains, once for a `bip32`
project and once for a `create2` project (deposit contracts at a 1% fee; the tests deploy the
factory as `roofer up` does):

1. Coin and ERC-20 checkouts: `seen`, a Payroof restart while the payment confirms,
   `confirmed`, delivered.
2. A part payment below `retain_minimum`; a payment late by its block's time
   (`manual_review`); a timely payment whose webhook arrives after the window (delivered); an
   unpaid address whose watch time is moved into the past in the test database, deleted by
   Payroof, after which the order gets a new index.
3. Chain B is added to Payroof: an open order gains a destination; payments in another token
   and on the other network are stray, and the right one still delivers.
4. The Wallet reads the paid addresses (`/addresses`) and their balances, checks every
   address ever issued (which also finds the small payment and the one to the deleted
   address), and does the same after being restored from its words alone.
5. With Payroof stopped: `bip32` sends everything through Send (the account's own address pays
   the gas of the addresses that hold only tokens; dust stays); `create2` collects through the
   factory (the fee recipient and the merchant are checked on the chain, and again after
   another payment). Both also work from a wallet restored from words and an export.

## `marketplace`

`e2e/tests/marketplace.rs` runs a busy store end to end, on two Anvil chains with test
tokens compiled from [`e2e/contracts/Tokens.sol`](../e2e/contracts/Tokens.sol) (USDC with
EIP-2612 and EIP-3009, BNB with EIP-2612, a plain POL, a Tether-like USDT without return
values):

1. A 20-product catalog with token, USD and mixed prices, resolved to exact options on
   every network.
2. Races: five customers check out the last unit at the same instant; five more race for
   three units. Exactly the stock is reserved; a loser's bag stays usable.
3. Ten customers pay exactly, in parts, too much, in the wrong token or on the wrong
   network (the stray transfer is recorded and flagged to refund, the order stays awaiting
   payment, and the correct payment that follows delivers it), a bag split into two
   payments, a four-product order, three transfers in one block.
4. Deadlines: no payment, a late payment with and without stock left (`manual_review`,
   never delivered), a part payment (`manual_review`, also once the rest arrives late), a
   payment made in time and still unconfirmed when the window ends (stays `seen`, then
   delivered).
5. Forged, stale, replayed and mismatched webhooks.
6. Stock counters, allocations, payments and the Orders tab agree.
7. The Wallet reads the paid addresses and derives them (never its own Receive addresses),
   reads the balances customers paid, sends all USDT from addresses without gas through its
   Send session (the merchant's own address pays the gas), and sends 9 tokens from addresses
   holding 1.3, 3.5, 5.8, 2.1 and 6.4 (only the last with ETH) for each kind of token: a
   top-up, an EIP-3009 authorization or a permit pays the gas.

The Orders tab has a row for each confirmed stray payment as well as for each status an order
reached.

Correctness checks are collected and reported together, so one run lists every defect.
Payment windows are ended early by moving `expires_at` instead of waiting an hour.

## `two_stores`

`e2e/tests/two_stores.rs` runs two shops of one merchant from one wallet, on two Anvil chains:
the first on `bip32` addresses, the second on `create2` deposit contracts. Their servers use
Payroof's API with a delegated token and check each webhook's signature; eight customers pay from
wallets of their own.

1. Only token sales: no address holds gas. Send says so, and there is nothing to confirm.
2. A small sale in the coin pays for one of two transfers; the wallet says how much can go now.
3. Larger ones pay for all. The merchant picks another payer, which also holds the token and keeps
   the gas of its own transfer; the choice does not touch the other network.
4. The chosen payer's coin disappears between review and confirmation: no token moves, and the
   send works again with another payer.
5. Chosen addresses are gathered on one payment address, one is left out, and a wallet restored
   from the words finishes a send that was interrupted after its top-ups.
6. The deposit shop cannot collect without gas; the first shop's coin pays for it. A deposit that
   is paid again after it was collected is collected again.
7. Everything left of the first shop goes out, tokens before the coin that pays for them.

## `scenarios`

`e2e/tests/scenarios.rs` tells ten short stories of merchants, each on an Anvil chain of its own:

| Merchant | What happens |
| --- | --- |
| Coffee shop, `xpub` | 230 customers pay in USDC and one in the coin; two sends move everything with that gas |
| Game, `create2` | 230 deposits; the merchant collects as far as the gas goes, then the rest, without a refresh |
| Shop paid from an exchange | One transaction pays six orders, one of them twice; coin sent by a contract is found by the full check |
| Both modes | The issuer freezes one address: the others are paid out, and it follows once it is free |
| Both modes | The token charges for transfers: what arrives is what the collection announced |
| Shop, reorg | The block of a payment is replaced: `orphaned`, paid again, counted once |
| Charity | Transfers of nothing, an unknown token and dust: no false webhook, and dust stays |
| Poker room, `create2` | One address per seat, paid in two tokens and the coin, also during the review |
| Shop, outage | The shop and Payroof are down while customers pay: each payment is told once |
| Two phones | The fee spikes after the review, then two wallets with the same words send at once |

## Other tests

`e2e/tests/connect.rs` and `e2e/tests/send_max.rs` cover connecting a store made on Stor's
page with a key from the Wallet, and the maximum amount of the network's coin through a Send
session (the plan for Max is what Review accepts, one wei more is refused).

## Development checks

```sh
cargo fmt --check
cargo test -p roofer                       # CLI unit tests (fast, no services)
cargo clippy -p roofer --all-targets -- -D warnings
```
