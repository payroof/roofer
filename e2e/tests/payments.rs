//! The money of a store, from checkout to the merchant's own address, once with `bip32`
//! addresses and once with `create2` deposit contracts, on two Anvil chains with the real
//! `payroof` binary, Stor and the Wallet core:
//!
//! 1. Connect the project, pair Stor, check out, pay in the coin and in an ERC-20: `seen`,
//!    a Payroof restart while the payment confirms, `confirmed`, delivered.
//! 2. A part payment below `retain_minimum`; a payment late by its block's time (manual
//!    review); a timely payment whose webhook arrives after the window (delivered); an
//!    unpaid address that expires, is deleted and gives its order a new index.
//! 3. A second chain is added: an old order gains a destination; payments in the wrong
//!    token or on the wrong network are stray.
//! 4. The Wallet reads the paid addresses, checks every address ever issued, and does the
//!    same again restored from its words alone.
//! 5. Without Payroof: `bip32` spends through Send, `create2` collects through the factory
//!    (with a fee, and again after another payment), both also from an export.
//!
//! Needs `anvil`, `cast`, `solc` and the Payroof release binary (`roofer e2e`).

mod common;

use common::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bip32_payments_reach_the_merchant_and_are_spent() {
    scenario("bip32").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn create2_payments_reach_the_merchant_and_are_collected() {
    scenario("create2").await;
}

/// The coin that keeps an address: 0.001 of it.
const RETAIN_NATIVE: u128 = 1_000_000_000_000_000;
/// The token units that keep an address: one token of six decimals.
const RETAIN_TOKEN: u128 = 1_000_000;
const FEE_BPS: u16 = 100;
const TREASURY: &str = "0x2222222222222222222222222222222222222222";

/// One payment to an address of the project.
struct Payment {
    chain: String,
    address: String,
    asset: String,
    amount: u128,
    /// Payroof keeps the address for this payment: its address list names it.
    listed: bool,
}

#[derive(Default)]
struct Ledger(Vec<Payment>);
impl Ledger {
    fn add(&mut self, asset: &str, address: &str, amount: u128, listed: bool) {
        self.0.push(Payment {
            chain: asset.split('/').next().unwrap().to_string(),
            address: address.to_ascii_lowercase(),
            asset: asset.to_string(),
            amount,
            listed,
        });
    }
    /// The (chain, address) pairs Payroof lists.
    fn listed(&self) -> BTreeSet<(&str, &str)> {
        self.0
            .iter()
            .filter(|p| p.listed)
            .map(|p| (p.chain.as_str(), p.address.as_str()))
            .collect()
    }
    /// What the addresses hold by asset: of `every` payment, or only at listed addresses.
    fn totals(&self, every: bool) -> BTreeMap<String, u128> {
        let listed = self.listed();
        let mut totals = BTreeMap::new();
        for p in &self.0 {
            if every || listed.contains(&(p.chain.as_str(), p.address.as_str())) {
                *totals.entry(p.asset.clone()).or_default() += p.amount;
            }
        }
        totals
    }
    fn addresses(&self, chain: &str) -> BTreeSet<&str> {
        self.0
            .iter()
            .filter(|p| p.chain == chain)
            .map(|p| p.address.as_str())
            .collect()
    }
}

fn watch<'a>(anvil: &'a Anvil, name: &'a str, tokens: Vec<&'a Token>) -> Watch<'a> {
    Watch {
        retain_native: RETAIN_NATIVE,
        retain_token: RETAIN_TOKEN,
        ..Watch::new(anvil, name, tokens)
    }
}

struct World {
    a: Anvil,
    b: Anvil,
    usdc: Token,
    usdt: Token,
    usdc_b: Token,
    app: stortop::App,
    merchant: Merchant,
    payroof: Payroof,
    customers: u8,
}

/// An order and the customer who made it.
struct Order {
    customer: Customer,
    id: String,
    address: String,
    amount: u128,
}
impl Order {
    async fn wait(&self, status: &str) -> Value {
        self.customer.wait_status(&self.id, status, 90).await
    }
    async fn view(&self) -> Value {
        self.customer.order(&self.id).await
    }
}

impl World {
    /// A new customer (the limits are per client) checks out one `sku` in `asset`.
    async fn buy(&mut self, sku: &str, asset: &str) -> Order {
        self.customers += 1;
        let ip = format!("10.0.0.{}", self.customers);
        let customer = Customer::visit(&self.merchant.storefront, &ip).await.0;
        customer.add(sku, 1).await.ok();
        let order = customer.checkout(asset, &[sku]).await.ok();
        assert_eq!(order["status"], "awaiting_payment", "{order}");
        assert_eq!(order["chain"], self.a.chain, "{order}");
        Order {
            id: order["id"].as_str().unwrap().to_string(),
            address: order["address"].as_str().unwrap().to_ascii_lowercase(),
            amount: order["amount"].as_str().unwrap().parse().unwrap(),
            customer,
        }
    }
    /// Stor's address of the order on a chain.
    async fn address_on(&self, order: &Order, chain: &str) -> String {
        sqlx::query_scalar("SELECT address FROM order_addresses WHERE order_id=? AND chain=?")
            .bind(&order.id)
            .bind(chain)
            .fetch_one(&self.app.db)
            .await
            .unwrap()
    }
}

/// `PUT` of an order, with a key of the project that can only do that.
async fn put_reference(origin: &str, token: &str, order: &str) -> (u16, Value) {
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .put(format!("{origin}/v1/projects/{PROJECT}/references/{order}"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap())
}

fn destination<'a>(reference: &'a Value, chain: &str) -> &'a str {
    reference["destinations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["chain"] == chain)
        .unwrap_or_else(|| panic!("no destination on {chain}: {reference}"))["address"]
        .as_str()
        .unwrap()
}

/// Puts an address past its watch time in the stopped server's database, instead of
/// waiting the days it is watched.
async fn expire_address(payroof: &mut Payroof, order: &str) {
    payroof.stop();
    let db = sqlx::SqlitePool::connect(&format!("sqlite://{}", payroof.database.display()))
        .await
        .unwrap();
    let changed = sqlx::query("UPDATE addresses SET watch_until=1 WHERE reference=?")
        .bind(order)
        .execute(&db)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 1);
    // Maintenance cleans when it starts.
    payroof.resume().await;
    eventually("the expired address deleted", 90, || async {
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM addresses WHERE reference=?")
            .bind(order)
            .fetch_one(&db)
            .await
            .unwrap();
        (left == 0).then_some(())
    })
    .await;
    db.close().await;
}

async fn scenario(mode: &'static str) {
    let create2 = mode == "create2";
    let dir = temp_dir(&format!("payments-{mode}"));
    let (a, b) = tokio::join!(Anvil::start(31337), Anvil::start(31338));
    a.deploy_factory().await;
    b.deploy_factory().await;
    let contracts = Contracts::compile();
    let deployer = a.accounts[19].clone();
    let usdc = contracts
        .deploy(&a, &deployer, "USDC", 6, Kind::Authorizing)
        .await;
    let usdt = contracts
        .deploy(&a, &deployer, "USDT", 6, Kind::Tether)
        .await;
    let usdc_b = contracts
        .deploy(&b, &b.accounts[19], "USDC", 6, Kind::Authorizing)
        .await;
    let buyer = a.accounts[1].clone();
    let buyer_b = b.accounts[1].clone();
    for token in [&usdc, &usdt] {
        a.pay_token(&token.address, &deployer, &buyer, token.units("1000"))
            .await;
    }
    b.pay_token(
        &usdc_b.address,
        &b.accounts[19],
        &buyer_b,
        usdc_b.units("1000"),
    )
    .await;

    // Chain A alone at first.
    let network_a = watch(&a, "Anvil", vec![&usdc, &usdt]).network();
    let payroof = Payroof::start(&[watch(&a, "Anvil", vec![&usdc, &usdt])], &dir, FEE_BPS).await;
    let (stor, app, memory) = stor(&payroof.origin).await;
    let eth = a.native();
    let merchant = Merchant::open(
        &payroof.origin,
        &stor,
        &app,
        &memory,
        vec![network_a],
        mode,
        &[(&eth, "3000"), (&usdc.asset, "1")],
        Some(vec![
            product("coin", "0.01 ETH", 50),
            product("token", "10 USDC", 50),
        ]),
    )
    .await;
    let mut w = World {
        a,
        b,
        usdc,
        usdt,
        usdc_b,
        app,
        merchant,
        payroof,
        customers: 0,
    };
    let mut ledger = Ledger::default();
    let eth = w.a.native();
    let usdc = w.usdc.asset.clone();

    // 1. The coin: seen, Payroof restarts while it confirms, delivered.
    let first = w.buy("coin", &eth).await;
    w.a.mining(false).await;
    w.a.submit_native(&buyer, &first.address, first.amount)
        .await;
    w.a.rpc("evm_mine", json!([])).await;
    first.wait("seen").await;
    w.payroof.stop();
    let height = w.a.block_number().await;
    w.a.mining(true).await;
    eventually("blocks while Payroof is down", 30, || async {
        (w.a.block_number().await >= height + 3).then_some(())
    })
    .await;
    w.payroof.resume().await;
    let delivered = first.wait("delivered").await;
    assert_eq!(delivered["delivery"][0], "code-coin", "{delivered}");
    ledger.add(&eth, &first.address, first.amount, true);

    // An ERC-20.
    let second = w.buy("token", &usdc).await;
    w.a.pay_token(&w.usdc.address, &buyer, &second.address, second.amount)
        .await;
    second.wait("delivered").await;
    ledger.add(&usdc, &second.address, second.amount, true);

    // 2. An order that stays open until a second chain exists, one whose address expires.
    let old = w.buy("coin", &eth).await;
    let gone = w.buy("coin", &eth).await;

    // Below `retain_minimum`: counted by Stor, not listed by Payroof.
    let small = w.buy("coin", &eth).await;
    w.a.pay_native(&buyer, &small.address, RETAIN_NATIVE / 10)
        .await;
    small.wait("partial").await;
    ledger.add(&eth, &small.address, RETAIN_NATIVE / 10, false);

    // Late by the block's time: never delivered.
    let late = w.buy("token", &usdc).await;
    end_window(&w.app, &late.id, stortop::time::now() - 5).await;
    late.wait("expired").await;
    w.a.pay_token(&w.usdc.address, &buyer, &late.address, late.amount)
        .await;
    let review = late.wait("manual_review").await;
    assert!(review.get("delivery").is_none(), "{review}");
    ledger.add(&usdc, &late.address, late.amount, true);

    // In time by the block's time, reported after the window: delivered.
    let delayed = w.buy("token", &usdc).await;
    w.payroof.stop();
    let hash =
        w.a.pay_token(&w.usdc.address, &buyer, &delayed.address, delayed.amount)
            .await;
    end_window(&w.app, &delayed.id, w.a.block_time(&hash).await).await;
    delayed.wait("expired").await;
    w.payroof.resume().await;
    delayed.wait("delivered").await;
    ledger.add(&usdc, &delayed.address, delayed.amount, true);

    // An unpaid address expires and is deleted: the order gets a new index.
    let books = w.merchant.books.clone();
    let token = blocking(move || {
        let grant = books
            .wallet
            .create_grant(
                books.origin,
                books.id,
                "test".into(),
                vec!["references".into()],
            )
            .expect("grant");
        parse(&grant)["token"].as_str().unwrap().to_string()
    })
    .await;
    let (status, before) = put_reference(&w.payroof.origin, &token, &gone.id).await;
    assert_eq!(status, 200, "{before}");
    assert_eq!(destination(&before, &w.a.chain), gone.address);
    expire_address(&mut w.payroof, &gone.id).await;
    let (status, after) = put_reference(&w.payroof.origin, &token, &gone.id).await;
    assert_eq!(status, 201, "{after}");
    assert!(
        after["index"].as_u64() > before["index"].as_u64(),
        "{before} then {after}"
    );
    assert_ne!(destination(&after, &w.a.chain), gone.address);
    // Money to the deleted address: no webhook, only a full check finds it.
    w.a.pay_native(&buyer, &gone.address, 5 * RETAIN_NATIVE)
        .await;
    ledger.add(&eth, &gone.address, 5 * RETAIN_NATIVE, false);

    // 3. The second chain.
    let (status, single) = put_reference(&w.payroof.origin, &token, &old.id).await;
    assert_eq!(status, 200, "{single}");
    assert_eq!(
        single["destinations"].as_array().unwrap().len(),
        1,
        "{single}"
    );
    w.payroof
        .reconfigure(&[
            watch(&w.a, "Anvil", vec![&w.usdc, &w.usdt]),
            watch(&w.b, "Anvil B", vec![&w.usdc_b]),
        ])
        .await;
    let network_b = watch(&w.b, "Anvil B", vec![&w.usdc_b]).network();
    w.merchant.books.chains.push(network_b);
    let origin = w.payroof.origin.clone();
    let gained = eventually("the old order on the new chain", 90, || async {
        let (status, reference) = put_reference(&origin, &token, &old.id).await;
        assert_eq!(status, 200, "{reference}");
        (reference["destinations"].as_array().unwrap().len() == 2).then_some(reference)
    })
    .await;
    assert_eq!(gained["index"], single["index"]);
    assert_eq!(destination(&gained, &w.a.chain), old.address);
    let old_b = destination(&gained, &w.b.chain).to_string();
    let eth_b = w.b.native();
    w.b.pay_native(&buyer_b, &old_b, 50 * RETAIN_NATIVE).await;
    ledger.add(&eth_b, &old_b, 50 * RETAIN_NATIVE, true);

    // The wrong token, then the wrong network: stray, and the order still waits.
    let stray = w.buy("token", &usdc).await;
    let stray_b = w.address_on(&stray, &w.b.chain).await;
    w.a.pay_token(&w.usdt.address, &buyer, &stray.address, stray.amount)
        .await;
    w.b.pay_token(&w.usdc_b.address, &buyer_b, &stray_b, stray.amount)
        .await;
    let view = eventually("both stray payments confirmed", 60, || async {
        let view = stray.view().await;
        view["stray"]
            .as_array()
            .is_some_and(|s| s.len() == 2 && s.iter().all(|p| p["confirmed"] == true))
            .then_some(view)
    })
    .await;
    assert_eq!(view["status"], "awaiting_payment", "{view}");
    assert_eq!(view["paid"], "0", "{view}");
    ledger.add(&w.usdt.asset, &stray.address, stray.amount, true);
    ledger.add(&w.usdc_b.asset, &stray_b, stray.amount, true);
    w.a.pay_token(&w.usdc.address, &buyer, &stray.address, stray.amount)
        .await;
    stray.wait("delivered").await;
    ledger.add(&usdc, &stray.address, stray.amount, true);
    assert_eq!(small.view().await["status"], "partial");
    assert_eq!(gone.view().await["paid"], "0");

    // 4. The Wallet reads where it was paid, and what is there.
    let listed = ledger.listed().len();
    let books = w.merchant.books.clone();
    let summary = eventually("every paid address listed", 60, || async {
        let books = books.clone();
        let summary = blocking(move || books.sync()).await;
        (summary["known"] == listed).then_some(summary)
    })
    .await;
    if create2 {
        let terms = summary["terms"].as_array().unwrap();
        assert_eq!(terms.len(), 2, "one range per chain: {summary}");
        assert!(terms.iter().all(|t| t["fee_bps"] == FEE_BPS), "{summary}");
    }
    let books = w.merchant.books.clone();
    let (known, document, all) = blocking(move || {
        books.check("known");
        let known = books.totals();
        let document = books
            .wallet
            .export_project(books.origin.clone(), books.id.clone())
            .expect("export");
        books.check("all");
        (known, document, books.totals())
    })
    .await;
    assert_eq!(known, ledger.totals(false), "the listed addresses");
    assert_eq!(all, ledger.totals(true), "every address ever issued");

    // Restored from the words, with nothing else.
    let (origin, chains) = (w.payroof.origin.clone(), w.merchant.books.chains.clone());
    let (restored, totals) = blocking(move || {
        let wallet = restored_wallet();
        let connected = connect_project(&wallet, &origin, mode, &chains);
        assert_eq!(connected["recovered"], true, "{connected}");
        let restored = Books {
            wallet,
            origin,
            id: connected["project"]["id"].as_str().unwrap().to_string(),
            chains,
        };
        restored.sync();
        restored.check("all");
        let totals = restored.totals();
        (restored, totals)
    })
    .await;
    assert_eq!(totals, ledger.totals(true), "restored from the words");

    // 5. Payroof is gone for good.
    w.payroof.stop();
    let (origin, chains, id) = (
        restored.origin.clone(),
        restored.chains.clone(),
        restored.id.clone(),
    );
    let imported = blocking(move || {
        let wallet = restored_wallet();
        let summary = parse(&wallet.import_project(document).expect("import"));
        assert_eq!(summary["connected"], false, "{summary}");
        let imported = Books {
            wallet,
            origin,
            id,
            chains,
        };
        imported.check("all");
        imported
    })
    .await;
    if create2 {
        collect(&w, &restored, &imported, &ledger, &second).await;
    } else {
        spend(&w, &restored, &imported, &ledger).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

async fn balance_of(anvil: &Anvil, token: Option<&str>, who: &str) -> u128 {
    match token {
        Some(token) => anvil.token_balance(token, who).await,
        None => anvil.balance(who).await,
    }
}

/// The merchant's own address: the first of the account.
async fn account_address(books: &Books) -> String {
    let wallet = books.wallet.clone();
    let address = blocking(move || parse(&wallet.address(0, Some(0)).unwrap())).await;
    address["address"].as_str().unwrap().to_string()
}

/// What the addresses of the ledger hold of an asset, read from the chain.
async fn held(anvil: &Anvil, token: Option<&str>, ledger: &Ledger) -> Vec<(String, u128)> {
    let mut held = Vec::new();
    for address in ledger.addresses(&anvil.chain) {
        let amount = balance_of(anvil, token, address).await;
        if amount > 0 {
            held.push((address.to_string(), amount));
        }
    }
    held
}

fn sum(held: &[(String, u128)]) -> u128 {
    held.iter().map(|(_, amount)| amount).sum()
}

/// Sends all of one asset from the account's addresses; returns the plan.
async fn send_all(books: &Books, anvil: &Anvil, asset: &str, decimals: u8) -> Value {
    let (wallet, rpc) = (books.wallet.clone(), anvil.url.clone());
    let open = json!({"chain": anvil.chain, "asset": asset, "decimals": decimals, "slot": 0});
    let request = json!({"to": TREASURY, "all": true}).to_string();
    let (plan, progress) = blocking(move || {
        let opened = parse(
            &wallet
                .send_open(rpc, open.to_string(), false)
                .expect("open"),
        );
        assert_eq!(opened["source"], "known");
        let planned = parse(&wallet.send_plan(request).expect("plan"));
        let plan = planned
            .get("plan")
            .unwrap_or_else(|| panic!("{planned}"))
            .clone();
        let progress = run_send(&wallet, Arc::new(Journal::default()));
        (plan, progress)
    })
    .await;
    assert_eq!(progress["failed"], 0, "{progress} in {plan}");
    plan
}

/// `bip32`: the Wallet restored from words spends what arrived on chain A; the Wallet
/// restored from words and an export, what arrived on chain B.
async fn spend(w: &World, restored: &Books, imported: &Books, ledger: &Ledger) {
    // The addresses that hold tokens hold no coin: the account's own address pays their gas.
    let account = account_address(restored).await;
    w.a.set_balance(&account, ETHER).await;
    let usdc = held(&w.a, Some(&w.usdc.address), ledger).await;
    send_all(restored, &w.a, &w.usdc.asset, 6).await;
    assert_eq!(
        w.a.token_balance(&w.usdc.address, TREASURY).await,
        sum(&usdc)
    );
    for (books, anvil) in [(restored, &w.a), (imported, &w.b)] {
        // A send of the coin takes the account's own too.
        let before = sum(&held(anvil, None, ledger).await) + anvil.balance(&account).await;
        let treasury = anvil.balance(TREASURY).await;
        let plan = send_all(books, anvil, &anvil.native(), 18).await;
        let number = |key: &str| plan[key].as_str().unwrap().parse::<u128>().unwrap();
        assert_eq!(
            anvil.balance(TREASURY).await,
            treasury + number("amount"),
            "{plan}"
        );
        // All that stays behind is the fees and what is not worth its own fee.
        let mut dust = 0;
        for skipped in plan["skipped"].as_array().unwrap() {
            assert_eq!(skipped["reason"], "fee_too_high", "{plan}");
            dust += anvil.balance(skipped["address"].as_str().unwrap()).await;
        }
        assert!(dust < RETAIN_NATIVE, "{plan}");
        assert!(
            before - number("amount") - dust <= number("maximum_fee"),
            "{before} held, but {plan}"
        );
    }
}

/// Collects one asset from the deposit contracts and checks who received what.
async fn collect_asset(books: &Books, anvil: &Anvil, token: Option<&str>, ledger: &Ledger) {
    let asset = token.map_or_else(|| anvil.native(), |t| format!("{}/erc20:{t}", anvil.chain));
    let deposits = held(anvil, token, ledger).await;
    let total = sum(&deposits);
    assert!(total > 0, "nothing of {asset}");
    let fee: u128 = deposits
        .iter()
        .map(|(_, amount)| amount * u128::from(FEE_BPS) / 10_000)
        .sum();
    let merchant = account_address(books).await;
    let merchant_before = balance_of(anvil, token, &merchant).await;
    let fee_before = balance_of(anvil, token, FEE_RECIPIENT).await;

    let (b, request) = (
        books.clone(),
        json!({"origin": books.origin, "id": books.id, "endpoint": anvil.url,
               "chain": anvil.chain, "asset": asset}),
    );
    let (preview, progress) = blocking(move || {
        // What arrived since the last read.
        b.check("known");
        let answer = parse(
            &b.wallet
                .sweep_preview(request.to_string(), false)
                .expect("preview"),
        );
        let preview = answer
            .get("preview")
            .unwrap_or_else(|| panic!("{answer}"))
            .clone();
        let progress = run_send(&b.wallet, Arc::new(Journal::default()));
        (preview, progress)
    })
    .await;
    assert_eq!(progress["failed"], 0, "{progress}");
    assert_eq!(preview["excluded"], json!([]), "{preview}");
    assert_eq!(preview["differences"], json!([]), "{preview}");
    assert_eq!(
        preview["included"].as_array().unwrap().len(),
        deposits.len(),
        "{preview}"
    );
    assert_eq!(preview["received"], (total - fee).to_string(), "{preview}");
    assert_eq!(preview["fee"], fee.to_string(), "{preview}");

    let mut gas = 0;
    if token.is_none() {
        for step in progress["steps"].as_array().unwrap() {
            let receipt = anvil.receipt(step["detail"].as_str().unwrap()).await;
            gas += quantity(&receipt["gasUsed"]) * quantity(&receipt["effectiveGasPrice"]);
        }
    }
    assert_eq!(
        balance_of(anvil, token, &merchant).await,
        merchant_before + total - fee - gas
    );
    assert_eq!(
        balance_of(anvil, token, FEE_RECIPIENT).await,
        fee_before + fee
    );
    assert_eq!(sum(&held(anvil, token, ledger).await), 0);
}

/// `create2`: the merchant address pays the gas and receives, less the fee.
async fn collect(w: &World, restored: &Books, imported: &Books, ledger: &Ledger, paid: &Order) {
    let merchant = account_address(restored).await;
    w.a.set_balance(&merchant, ETHER).await;
    w.b.set_balance(&merchant, ETHER).await;

    collect_asset(restored, &w.a, Some(&w.usdc.address), ledger).await;
    // The contract exists now; another payment to it is collected the same way.
    w.a.pay_token(
        &w.usdc.address,
        &w.a.accounts[1],
        &paid.address,
        w.usdc.units("3"),
    )
    .await;
    collect_asset(restored, &w.a, Some(&w.usdc.address), ledger).await;
    collect_asset(restored, &w.a, None, ledger).await;
    collect_asset(imported, &w.b, None, ledger).await;
}
