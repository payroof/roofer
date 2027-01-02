//! Ten stories of merchants who earn money: a shop, a poker room, a charity. Each creates a
//! wallet, connects it to a server of its own, is paid, and gets the money out. They are about
//! what goes wrong in between; `payments`, `marketplace` and `two_stores` follow the usual way.
//!
//! Needs `anvil`, `cast`, `solc` and the Payroof release binary (`roofer e2e`).

mod common;

use common::shop::*;
use common::*;
use serde_json::{Value, json};
use std::sync::Arc;

const TREASURY: &str = "0x2222222222222222222222222222222222222222";

/// A merchant with one shop on one network, whose own address holds nothing yet.
struct Scene {
    anvil: Anvil,
    contracts: Contracts,
    /// Holds the supply of every token.
    bank: String,
    tokens: Vec<Token>,
    payroof: Payroof,
    shop: Shop,
    /// The merchant's own address.
    own: String,
    dir: std::path::PathBuf,
}

impl Scene {
    async fn open(name: &str, mode: &'static str, kinds: &[(&'static str, Kind)]) -> Scene {
        let dir = temp_dir(name);
        let anvil = Anvil::start(31337).await;
        anvil.deploy_factory().await;
        let contracts = Contracts::compile();
        let bank = anvil.accounts[19].clone();
        let mut tokens = Vec::new();
        for (symbol, kind) in kinds {
            tokens.push(contracts.deploy(&anvil, &bank, symbol, 6, *kind).await);
        }
        let watched = [Watch::new(&anvil, "Anvil", tokens.iter().collect())];
        let chains = [watched[0].network()];
        let payroof = Payroof::start(&watched, &dir, 0).await;
        let (wallet, own) = blocking(|| {
            let wallet = restored_wallet();
            let own = parse(&wallet.address(0, Some(0)).unwrap())["address"]
                .as_str()
                .unwrap()
                .to_ascii_lowercase();
            (wallet, own)
        })
        .await;
        let shop = Shop::open(&wallet, 0, mode, &payroof.origin, &chains).await;
        Scene {
            anvil,
            contracts,
            bank,
            tokens,
            payroof,
            shop,
            own,
            dir,
        }
    }

    /// Payment addresses of `count` orders.
    async fn addresses(&self, count: usize) -> Vec<String> {
        let mut addresses = Vec::new();
        for order in 0..count {
            let order = format!("O-{order}");
            addresses.push(self.shop.address(&order, &self.anvil.chain).await);
        }
        addresses
    }

    /// Pays every address the same amount of a token, many in a transaction.
    async fn pay_all(&self, token: &Token, addresses: &[String], amount: u128) {
        let batch = self.contracts.deploy_batch(&self.anvil, &self.bank).await;
        let supply = amount * addresses.len() as u128;
        self.anvil
            .pay_token(&token.address, &self.bank, &batch, supply)
            .await;
        for part in addresses.chunks(50) {
            let amounts = vec![amount.to_string(); part.len()];
            self.pay_batch(&batch, token, part, &amounts).await;
        }
    }

    async fn pay_batch(&self, batch: &str, token: &Token, to: &[String], amounts: &[String]) {
        let to = format!("[{}]", to.join(","));
        let amounts = format!("[{}]", amounts.join(","));
        let call = "payTokens(address,address[],uint256[])";
        let function = [call, token.address.as_str(), &to, &amounts];
        self.anvil.call(&self.bank, batch, 0, &function).await;
    }

    /// Plans sending everything of an asset to the treasury.
    async fn plan_all(&self, asset: &str, decimals: u8) -> Value {
        self.shop.open_send(&self.anvil, asset, decimals).await;
        self.shop.plan(json!({"to": TREASURY, "all": true})).await
    }

    async fn held(&self, token: &Token, address: &str) -> u128 {
        self.anvil.token_balance(&token.address, address).await
    }

    fn close(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn reasons(list: &Value) -> Vec<(&str, &str)> {
    list.as_array()
        .unwrap_or_else(|| panic!("no list: {list}"))
        .iter()
        .map(|s| {
            let reason = s.get("reason").unwrap_or(&s["left"]);
            (s["address"].as_str().unwrap(), reason.as_str().unwrap())
        })
        .collect()
}

/// 1. A coffee shop on an `xpub`: 230 customers paid in USDC, one in the coin. That is more
/// than one plan draws on, so the merchant sends twice, without a refresh in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_coffee_shop_sends_hundreds_of_token_payments_with_the_gas_of_one_sale() {
    let s = Scene::open("coffee", "bip32", &[("USDC", Kind::Authorizing)]).await;
    let usdc = &s.tokens[0];
    let addresses = s.addresses(231).await;
    s.pay_all(usdc, &addresses[..230], usdc.units("3.5")).await;
    s.anvil
        .pay_native(&s.anvil.accounts[1], &addresses[230], ETHER)
        .await;
    s.shop.settle_count(231).await;
    let answer = s.plan_all(&usdc.asset, 6).await;
    assert_eq!(answer["more"], true, "the rest waits for the next send");
    assert_eq!(sponsors(&answer), [addresses[230].as_str()]);
    assert_eq!(s.shop.run().await["failed"], 0);
    assert_eq!(s.held(usdc, TREASURY).await, usdc.units("700"));
    let answer = s.plan_all(&usdc.asset, 6).await;
    assert_eq!(answer["plan"]["amount"], usdc.units("105").to_string());
    assert_eq!(s.shop.run().await["failed"], 0);
    assert_eq!(s.held(usdc, TREASURY).await, usdc.units("805"));
    s.close();
}

/// 2. A game server on deposit contracts: 230 players paid in a token. The merchant has the gas
/// for a few transactions, then for all, and collects until nothing is left, without a refresh
/// in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_game_collects_hundreds_of_deposits_as_far_as_its_gas_goes() {
    let s = Scene::open("game", "create2", &[("USDT", Kind::Tether)]).await;
    let usdt = &s.tokens[0];
    let addresses = s.addresses(230).await;
    s.pay_all(usdt, &addresses, usdt.units("2")).await;
    s.shop.settle_count(230).await;
    let answer = s.shop.sweep(&s.anvil, &usdt.asset).await;
    assert_eq!(code(&answer), "insufficient_gas", "{answer}");
    // A part of what one transaction needs collects a few.
    let needed = number(&answer["problem"]["needed"]);
    s.anvil.set_balance(&s.own, needed / 2).await;
    let few = s.shop.collect_some(&s.anvil, &usdt.asset).await;
    assert!(few > 0 && few < usdt.units("24"), "{few}");
    // What a few transactions need collects more, and the wallet says what is missing.
    s.anvil.set_balance(&s.own, needed * 5).await;
    let answer = s.shop.sweep(&s.anvil, &usdt.asset).await;
    let preview = &answer["preview"];
    assert!(number(&preview["missing_gas"]) > 0, "{answer}");
    assert_eq!(preview["differences"], json!([]), "{answer}");
    let waiting = reasons(&preview["excluded"]);
    assert!(waiting.iter().all(|(_, r)| *r == "no_gas"), "{answer}");
    let first = s.shop.collect_some(&s.anvil, &usdt.asset).await;
    assert!(first > 0 && first < usdt.units("400"), "{first}");
    s.anvil.set_balance(&s.own, ETHER).await;
    let mut collected = few + first;
    while collected < usdt.units("460") {
        let more = s.shop.collect_some(&s.anvil, &usdt.asset).await;
        assert!(more > 0);
        collected += more;
    }
    assert_eq!(s.held(usdt, &s.own).await, usdt.units("460"));
    let answer = s.shop.sweep(&s.anvil, &usdt.asset).await;
    assert_eq!(code(&answer), "nothing_to_collect", "{answer}");
    s.close();
}

/// 3. Customers withdraw from an exchange: one transaction pays six orders, one of them twice.
/// The coin it sends from a contract is not seen (a documented limit); the full check finds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exchange_pays_many_orders_in_one_transaction() {
    let s = Scene::open("exchange", "bip32", &[("USDC", Kind::Permitting)]).await;
    let usdc = &s.tokens[0];
    let orders = s.addresses(7).await;
    let batch = s.contracts.deploy_batch(&s.anvil, &s.bank).await;
    s.anvil
        .pay_token(&usdc.address, &s.bank, &batch, usdc.units("100"))
        .await;
    let mut to = orders[..6].to_vec();
    to.push(orders[0].clone());
    let amounts: Vec<String> = (1..=7u128).map(|n| (n * 1_000_000).to_string()).collect();
    s.pay_batch(&batch, usdc, &to, &amounts).await;
    s.shop.settle_count(7).await;
    let told = s.shop.told("confirmed");
    assert!(told.iter().all(|e| e["from"] == batch.as_str()), "{told:?}");
    let first = told.iter().filter(|e| e["reference"] == "O-0");
    let mut first: Vec<u128> = first.map(|e| number(&e["amount"])).collect();
    first.sort_unstable();
    assert_eq!(first, [1_000_000, 7_000_000]);
    // The coin, from the contract.
    let wei = (ETHER / 2).to_string();
    let function = [
        "payCoin(address[],uint256[])",
        &format!("[{}]", orders[6]),
        &format!("[{wei}]"),
    ];
    s.anvil.call(&s.bank, &batch, ETHER / 2, &function).await;
    let books = s.shop.books.clone();
    let totals = blocking(move || {
        books.check("all");
        books.totals()
    })
    .await;
    assert_eq!(totals[&s.anvil.native()], ETHER / 2);
    assert_eq!(totals[&usdc.asset], usdc.units("28"));
    let answer = s.plan_all(&usdc.asset, 6).await;
    assert_eq!(sponsors(&answer), [orders[6].as_str()]);
    assert_eq!(s.shop.run().await["failed"], 0);
    assert_eq!(s.held(usdc, TREASURY).await, usdc.units("28"));
    s.close();
}

/// 4. A token whose issuer freezes one payment address, in both address modes: the others are
/// paid out, and the frozen one once it is free.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frozen_address_holds_back_only_itself() {
    for mode in ["bip32", "create2"] {
        let s = Scene::open(&format!("frozen-{mode}"), mode, &[("EUR", Kind::Issuer)]).await;
        let eur = &s.tokens[0];
        let orders = s.addresses(5).await;
        s.pay_all(eur, &orders, eur.units("10")).await;
        s.shop.settle_count(5).await;
        s.anvil.set_balance(&s.own, ETHER).await;
        let freeze = "setFrozen(address,bool)";
        let freeze_third = [freeze, orders[2].as_str(), "true"];
        s.anvil.call(&s.bank, &eur.address, 0, &freeze_third).await;
        let target = if mode == "bip32" { TREASURY } else { &s.own };
        for (held_back, total) in [(true, "40"), (false, "50")] {
            let left = if mode == "bip32" {
                let answer = s.plan_all(&eur.asset, 6).await;
                answer["plan"]["skipped"].clone()
            } else {
                let answer = s.shop.sweep(&s.anvil, &eur.asset).await;
                answer["preview"]["excluded"].clone()
            };
            let reason = if mode == "bip32" {
                "would_revert"
            } else {
                "would_fail"
            };
            let expected = [(orders[2].as_str(), reason)];
            assert_eq!(reasons(&left), expected[..usize::from(held_back)], "{mode}");
            assert_eq!(s.shop.run().await["failed"], 0, "{mode}");
            assert_eq!(s.held(eur, target).await, eur.units(total), "{mode}");
            let thaw_third = [freeze, orders[2].as_str(), "false"];
            s.anvil.call(&s.bank, &eur.address, 0, &thaw_third).await;
        }
        s.close();
    }
}

/// 5. A token that charges for transfers: a collection announces what arrives, and a send says
/// that less than it moves arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_that_charges_for_transfers_pays_what_was_announced() {
    for mode in ["bip32", "create2"] {
        let s = Scene::open(&format!("charge-{mode}"), mode, &[("TAX", Kind::Issuer)]).await;
        let tax = &s.tokens[0];
        let orders = s.addresses(3).await;
        s.pay_all(tax, &orders, tax.units("10")).await;
        s.shop.settle_count(3).await;
        s.anvil.set_balance(&s.own, ETHER).await;
        s.anvil
            .call(&s.bank, &tax.address, 0, &["setFee(uint256)", "200"])
            .await;
        if mode == "bip32" {
            let answer = s.plan_all(&tax.asset, 6).await;
            assert_eq!(answer["plan"]["amount"], tax.units("30").to_string());
            assert_eq!(s.shop.run().await["failed"], 0);
            assert_eq!(s.held(tax, TREASURY).await, tax.units("29.4"));
        } else {
            let answer = s.shop.sweep(&s.anvil, &tax.asset).await;
            let preview = &answer["preview"];
            assert_eq!(preview["differences"], json!(["token_charges"]), "{answer}");
            assert_eq!(number(&preview["received"]), tax.units("29.4"), "{answer}");
            assert_eq!(s.shop.run().await["failed"], 0);
            assert_eq!(s.held(tax, &s.own).await, tax.units("29.4"));
        }
        s.close();
    }
}

/// 6. A block with a payment is replaced: the shop hears that the payment is gone, the customer
/// pays again, and only that counts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replaced_block_takes_its_payment_back() {
    let s = Scene::open("reorg", "bip32", &[("USDC", Kind::Authorizing)]).await;
    let usdc = &s.tokens[0];
    let order = s.addresses(1).await.remove(0);
    s.anvil.mining(false).await;
    s.anvil
        .submit_token(&usdc.address, &s.bank, &order, usdc.units("20"))
        .await;
    s.anvil.mine(1).await;
    eventually("seen", 60, || async {
        (s.shop.told("seen").len() == 1).then_some(())
    })
    .await;
    s.anvil.rpc("anvil_rollback", json!([1])).await;
    assert_eq!(s.held(usdc, &order).await, 0, "the payment is undone");
    s.anvil.mine(4).await;
    eventually("orphaned", 60, || async {
        (s.shop.told("orphaned").len() == 1).then_some(())
    })
    .await;
    assert_eq!(s.shop.told("confirmed"), Vec::<Value>::new());
    s.anvil.mining(true).await;
    s.anvil
        .pay_token(&usdc.address, &s.bank, &order, usdc.units("20"))
        .await;
    s.shop.settle_count(1).await;
    let books = s.shop.books.clone();
    let totals = blocking(move || books.totals()).await;
    assert_eq!(totals[&usdc.asset], usdc.units("20"));
    s.close();
}

/// 7. A charity is spammed: transfers of nothing, a token nobody knows, and dust. None of it is
/// reported as what it is not, and dust stays where moving it costs more than it is worth.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn spam_and_dust_cost_the_merchant_nothing() {
    let s = Scene::open("charity", "bip32", &[("USDC", Kind::Plain)]).await;
    let usdc = &s.tokens[0];
    let orders = s.addresses(4).await;
    let fake = s
        .contracts
        .deploy(&s.anvil, &s.bank, "USDC", 6, Kind::Plain)
        .await;
    for order in &orders {
        s.anvil.pay_token(&usdc.address, &s.bank, order, 0).await;
        s.anvil
            .pay_token(&fake.address, &s.bank, order, fake.units("1000"))
            .await;
    }
    for (order, amount) in orders.iter().zip(["500", "0.000001", "0.01"]) {
        s.anvil
            .pay_token(&usdc.address, &s.bank, order, usdc.units(amount))
            .await;
    }
    s.shop.settle_count(3).await;
    assert_eq!(s.shop.told("seen").len(), 3);
    s.anvil.set_balance(&s.own, ETHER).await;
    let open = json!({"chain": s.anvil.chain, "asset": usdc.asset, "decimals": 6, "slot": 0,
                      "prices": {"coin": "3000", "asset": "1"}});
    let (wallet, rpc) = (s.shop.books.wallet.clone(), s.anvil.url.clone());
    blocking(move || {
        wallet
            .send_open(rpc, open.to_string(), false)
            .expect("open")
    })
    .await;
    let everything = json!({"to": TREASURY, "all": true});
    let answer = s.shop.plan(everything).await;
    assert_eq!(answer["plan"]["amount"], usdc.units("500").to_string());
    let skipped = reasons(&answer["plan"]["skipped"]);
    assert_eq!(skipped.len(), 2, "{answer}");
    assert!(
        skipped.iter().all(|(_, r)| *r == "fee_too_high"),
        "{answer}"
    );
    assert_eq!(s.shop.run().await["failed"], 0);
    assert_eq!(s.held(usdc, TREASURY).await, usdc.units("500"));
    s.close();
}

/// 8. A poker room with one address per player: three people top up the same seat in two tokens
/// and the coin, one of them while the room is looking at the review. The room pays a winner from
/// what it collected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_poker_room_collects_while_players_keep_paying() {
    let kinds = [("USDC", Kind::Authorizing), ("USDT", Kind::Tether)];
    let s = Scene::open("poker", "create2", &kinds).await;
    let (usdc, usdt) = (&s.tokens[0], &s.tokens[1]);
    let seat = s.addresses(1).await.remove(0);
    for (token, amount) in [(usdc, "20"), (usdt, "15"), (usdc, "5")] {
        s.anvil
            .pay_token(&token.address, &s.bank, &seat, token.units(amount))
            .await;
    }
    s.anvil
        .pay_native(&s.anvil.accounts[3], &seat, ETHER / 10)
        .await;
    s.shop.settle_count(4).await;
    s.anvil.set_balance(&s.own, ETHER / 100).await;
    let answer = s.shop.sweep(&s.anvil, &usdc.asset).await;
    assert_eq!(number(&answer["preview"]["received"]), usdc.units("25"));
    s.anvil
        .pay_token(&usdc.address, &s.bank, &seat, usdc.units("7"))
        .await;
    assert_eq!(s.shop.run().await["failed"], 0);
    assert_eq!(
        s.held(usdc, &s.own).await,
        usdc.units("32"),
        "all of it came"
    );
    assert_eq!(
        s.shop.collect(&s.anvil, &usdt.asset).await,
        usdt.units("15")
    );
    let coin = s.shop.collect(&s.anvil, &s.anvil.native()).await;
    assert_eq!(coin, ETHER / 10);
    // The winner is paid from the room's own address.
    s.shop.open_send(&s.anvil, &usdc.asset, 6).await;
    let winner = s.anvil.accounts[5].clone();
    let answer = s
        .shop
        .plan(json!({"to": winner, "amount": usdc.units("31.999999").to_string()}))
        .await;
    assert!(answer["plan"].is_object(), "{answer}");
    assert_eq!(s.shop.run().await["failed"], 0);
    assert_eq!(s.held(usdc, &winner).await, usdc.units("31.999999"));
    assert_eq!(s.held(usdc, &s.own).await, 1);
    s.close();
}

/// 9. The shop's server and Payroof are down while customers pay. Each payment is told once,
/// `seen` before `confirmed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_outage_loses_and_repeats_no_payment() {
    let mut s = Scene::open("outage", "bip32", &[("USDC", Kind::Authorizing)]).await;
    let usdc = s.tokens[0].clone();
    let orders = s.addresses(6).await;
    let secret = s.shop.secret.lock().unwrap().take();
    for order in &orders[..3] {
        s.anvil
            .pay_token(&usdc.address, &s.bank, order, usdc.units("4"))
            .await;
    }
    s.payroof.stop();
    for order in &orders[3..] {
        s.anvil
            .pay_token(&usdc.address, &s.bank, order, usdc.units("4"))
            .await;
    }
    s.anvil.mine(30).await;
    s.payroof.resume().await;
    *s.shop.secret.lock().unwrap() = secret;
    s.shop.settle_count(6).await;
    for confirmed in s.shop.told("confirmed") {
        let inbox = s.shop.inbox.lock().unwrap();
        let kinds = inbox
            .iter()
            .filter(|e| e["transfer"] == confirmed["transfer"])
            .map(|e| e["event"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert!(
            kinds == ["seen", "confirmed"] || kinds == ["confirmed"],
            "{kinds:?}"
        );
    }
    s.close();
}

/// 10. The network's fee rises after the review, and a second phone with the same words sends at
/// the same time. Whatever each says, no payment is made twice and no money is lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fee_spike_and_a_second_phone_cost_no_money() {
    let s = Scene::open("phones", "bip32", &[("USDT", Kind::Tether)]).await;
    let usdt = &s.tokens[0];
    let orders = s.addresses(5).await;
    s.pay_all(usdt, &orders, usdt.units("10")).await;
    s.shop.settle_count(5).await;
    s.anvil.set_balance(&s.own, ETHER).await;
    let answer = s.plan_all(&usdt.asset, 6).await;
    let cap = number(&answer["plan"]["max_fee_per_gas"]);
    let spike = json!([format!("0x{:x}", cap * 3)]);
    s.anvil.rpc("anvil_setNextBlockBaseFeePerGas", spike).await;
    s.anvil.mine(1).await;
    let progress = s.shop.run().await;
    let arrived = s.held(usdt, TREASURY).await;
    let transfers = progress["transfers_done"].as_u64().unwrap();
    assert_eq!(
        arrived,
        u128::from(transfers) * usdt.units("10"),
        "{progress}"
    );
    // The spike passes; both phones send what is left at once.
    eventually("the fee falls", 90, || async {
        let gas = quantity(&s.anvil.rpc("eth_gasPrice", json!([])).await);
        (gas < cap).then_some(())
    })
    .await;
    let second = blocking(restored_wallet).await;
    let books = s.shop.books.clone();
    let document = blocking(move || {
        books
            .wallet
            .export_project(books.origin.clone(), books.id.clone())
            .expect("export")
    })
    .await;
    let (w, d) = (second.clone(), document.clone());
    blocking(move || w.import_project(d).expect("import")).await;
    let mut phones = Vec::new();
    for wallet in [s.shop.books.wallet.clone(), second] {
        let open = json!({"chain": s.anvil.chain, "asset": usdt.asset, "decimals": 6, "slot": 0});
        let rpc = s.anvil.url.clone();
        phones.push(tokio::task::spawn_blocking(move || {
            wallet
                .send_open(rpc, open.to_string(), false)
                .expect("open");
            let request = json!({"to": TREASURY, "all": true}).to_string();
            let answer = parse(&wallet.send_plan(request).expect("plan"));
            answer["plan"]
                .is_object()
                .then(|| run_send(&wallet, Arc::new(Journal::default())))
        }));
    }
    for phone in phones {
        phone.await.unwrap();
    }
    // Whatever one phone took from the other, another send brings the rest.
    for _ in 0..3 {
        if s.held(usdt, TREASURY).await == usdt.units("50") {
            break;
        }
        s.plan_all(&usdt.asset, 6).await;
        s.shop.run().await;
    }
    assert_eq!(s.held(usdt, TREASURY).await, usdt.units("50"));
    s.close();
}
