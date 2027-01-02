//! One merchant, one wallet, two shops on two networks: the first takes payments on the
//! children of an `xpub`, the second on `create2` deposit contracts. Eight customers with
//! wallets of their own pay in tokens and in the coin; the shops talk to Payroof as any
//! integration does, with a delegated token and a signed webhook.
//!
//! It follows the gas. The addresses of an `xpub` shop hold what customers paid, so most hold
//! tokens and no coin, and the merchant's own address starts empty:
//!
//! 1. Nobody has gas: Send says what is missing and signs nothing.
//! 2. A small payment in the coin pays for one transfer, and the wallet says how much can go.
//! 3. A larger one pays for all; the merchant may pick which. A choice for one network does
//!    not touch the other.
//! 4. The coin of the chosen payer is gone at the last moment: nothing is lost, and the send
//!    works again with another.
//! 5. Chosen addresses are gathered on one payment address, one is left alone, the app dies
//!    half way and a wallet restored from the words finishes without paying twice.
//! 6. The deposit shop cannot collect without gas; the first shop's sales in the coin pay for it.
//!    A deposit paid again after it was collected is collected again.
//!
//! Needs `anvil`, `cast`, `solc` and the Payroof release binary (`roofer e2e`).

mod common;

use common::shop::*;
use common::*;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines, reason = "one story, in the order it happens")]
async fn sales_in_the_coin_pay_the_gas_of_the_token_sales_of_two_shops() {
    let dir = temp_dir("two-stores");
    let (a, b) = tokio::join!(Anvil::start(31337), Anvil::start(31338));
    a.deploy_factory().await;
    b.deploy_factory().await;
    let contracts = Contracts::compile();
    let bank = a.accounts[19].clone();
    let usdc = contracts
        .deploy(&a, &bank, "USDC", 6, Kind::Authorizing)
        .await;
    let usdt = contracts.deploy(&a, &bank, "USDT", 6, Kind::Tether).await;
    let usdc_b = contracts
        .deploy(&b, &bank, "USDC", 6, Kind::Permitting)
        .await;
    // Eight customers, each with a wallet of their own.
    for customer in 1..=8 {
        for (anvil, token) in [(&a, &usdc), (&a, &usdt), (&b, &usdc_b)] {
            let to = anvil.accounts[customer].clone();
            anvil
                .pay_token(&token.address, &bank, &to, token.units("500"))
                .await;
        }
    }
    let watched = [
        Watch::new(&a, "Anvil", vec![&usdc, &usdt]),
        Watch::new(&b, "Anvil B", vec![&usdc_b]),
    ];
    let chains: Vec<Network> = watched.iter().map(Watch::network).collect();
    let payroof = Payroof::start(&watched, &dir, 0).await;
    let wallet = blocking(|| {
        let wallet = restored_wallet();
        assert_eq!(wallet.add_project("Second".into(), Some(1)).unwrap(), 1);
        for slot in [0, 1] {
            wallet.address(slot, Some(0)).unwrap();
        }
        wallet
    })
    .await;
    let first = Shop::open(&wallet, 0, "bip32", &payroof.origin, &chains).await;
    let second = Shop::open(&wallet, 1, "create2", &payroof.origin, &chains).await;
    let treasury = "0x2222222222222222222222222222222222222222";
    let own = |slot: u32| parse(&wallet.address(slot, Some(0)).unwrap())["address"].clone();
    let own_first = own(0).as_str().unwrap().to_ascii_lowercase();

    // 1. Only token sales: 10 and 25 USDC, 40 USDT on A, 7.5 USDC on B. The first customer
    // pays the same address again.
    let mut sales = vec![
        sell(&first, &a, "A-1", 1, Some(&usdc), usdc.units("10")).await,
        sell(&first, &a, "A-2", 2, Some(&usdc), usdc.units("25")).await,
        sell(&first, &b, "A-3", 3, Some(&usdc_b), usdc_b.units("7.5")).await,
        sell(&first, &a, "A-4", 4, Some(&usdt), usdt.units("40")).await,
        sell(&first, &a, "A-1", 1, Some(&usdc), usdc.units("5")).await,
    ];
    assert_eq!(sales[0].address, sales[4].address);
    first.settle(&sales).await;
    first.open_send(&a, &usdc.asset, 6).await;
    let everything = json!({"to": treasury, "all": true});
    let answer = first.plan(everything.clone()).await;
    assert_eq!(code(&answer), "no_gas_payer", "{answer}");
    assert_eq!(answer["problem"]["held"], "0", "{answer}");
    assert_eq!(first.payers().await, Vec::<String>::new());
    let one_transfer = number(&answer["problem"]["needed"]);
    let confirmed = {
        let wallet = wallet.clone();
        blocking(move || wallet.send_confirm(true)).await
    };
    assert!(confirmed.is_err(), "nothing to confirm");

    // 2. A sale in the coin that is worth one transfer and a half.
    let small = sell(&first, &a, "A-5", 5, None, one_transfer * 3 / 2).await;
    first.settle(std::slice::from_ref(&small)).await;
    first.open_send(&a, &usdc.asset, 6).await;
    let answer = first.plan(everything.clone()).await;
    assert_eq!(sponsors(&answer), [small.address.as_str()]);
    assert_eq!(answer["plan"]["amount"], usdc.units("25").to_string());
    assert_eq!(answer["plan"]["skipped"][0]["reason"], "no_gas", "{answer}");
    let exact = json!({"to": treasury, "amount": usdc.units("40").to_string()});
    let answer = first.plan(exact).await;
    assert_eq!(code(&answer), "insufficient_funds", "{answer}");
    assert_eq!(answer["problem"]["held"], usdc.units("25").to_string());
    assert!(number(&answer["problem"]["gas"]) > 0, "{answer}");
    let too_much = json!({"to": treasury, "amount": usdc.units("41").to_string()});
    let answer = first.plan(too_much).await;
    assert!(answer["problem"].get("gas").is_none(), "{answer}");

    // 3. Two larger sales in the coin on A, one on B; the customer of A-7 also pays USDC to it.
    let coin = [
        sell(&first, &a, "A-6", 6, None, 2 * ETHER).await,
        sell(&first, &a, "A-7", 7, None, ETHER).await,
        sell(&first, &b, "A-8", 8, None, ETHER / 2).await,
        sell(&first, &a, "A-7", 7, Some(&usdc), usdc.units("3")).await,
    ];
    first.settle(&coin).await;
    sales.extend(coin);
    let of = |order: &str| {
        let sale = sales.iter().find(|s| s.order == order).unwrap();
        sale.address.as_str()
    };
    let paths: HashMap<String, String> = {
        let sources = (0..40).map(|i| {
            let path = format!("m/44'/60'/0'/1/{i}");
            let address = wallet::derivation::address(MERCHANT_MNEMONIC, "", &path).unwrap();
            (address, path)
        });
        sources.collect()
    };
    first.open_send(&a, &usdc.asset, 6).await;
    let answer = first.plan(everything.clone()).await;
    assert_eq!(sponsors(&answer), [of("A-6")], "the most coin pays");
    assert_eq!(answer["plan"]["skipped"], json!([]));
    assert_eq!(answer["plan"]["amount"], usdc.units("43").to_string());
    assert_eq!(first.payers().await, [of("A-6"), of("A-7"), &small.address]);
    // The merchant picks A-7, which keeps what its own transfer needs.
    let choice = vec![paths[of("A-7")].clone()];
    first.choose_payer(&a.chain, choice).await;
    let answer = first.plan(everything.clone()).await;
    assert_eq!(sponsors(&answer), [of("A-7")], "the merchant's choice pays");
    assert_eq!(answer["plan"]["amount"], usdc.units("43").to_string());

    // The choice is for A: on B the sale in B's coin pays, for a token with permits only.
    first.open_send(&b, &usdc_b.asset, 6).await;
    let answer = first.plan(everything.clone()).await;
    assert_eq!(sponsors(&answer), [of("A-8")]);
    assert_eq!(first.run().await["failed"], 0);
    assert_eq!(
        b.token_balance(&usdc_b.address, treasury).await,
        usdc_b.units("7.5")
    );

    // 4. The chosen payer's coin is gone after the review: nothing moves, nothing is lost.
    first.open_send(&a, &usdt.asset, 6).await;
    let answer = first.plan(everything.clone()).await;
    assert_eq!(sponsors(&answer), [of("A-7")]);
    let held = a.balance(of("A-7")).await;
    a.set_balance(of("A-7"), 0).await;
    let progress = first.run().await;
    assert!(progress["failed"].as_u64().unwrap() > 0, "{progress}");
    assert_eq!(a.token_balance(&usdt.address, treasury).await, 0);
    assert_eq!(
        a.token_balance(&usdt.address, of("A-4")).await,
        usdt.units("40")
    );
    // Asked again, the wallet says the choice cannot pay; left to the wallet, A-6 does.
    first.open_send(&a, &usdt.asset, 6).await;
    let answer = first.plan(everything.clone()).await;
    assert_eq!(code(&answer), "no_gas_payer", "{answer}");
    first.choose_payer(&a.chain, Vec::new()).await;
    let answer = first.plan(everything.clone()).await;
    assert_eq!(sponsors(&answer), [of("A-6")]);
    a.set_balance(of("A-7"), held).await;

    // 5. Gather on the payment address of A-6: 40 USDT and 15 more, all but A-2's USDC. The
    // app dies after the top-ups went out.
    let late = sell(&first, &a, "A-9", 8, Some(&usdt), usdt.units("15")).await;
    first.settle(std::slice::from_ref(&late)).await;
    first.open_send(&a, &usdt.asset, 6).await;
    let gather = json!({"to": of("A-6"), "all": true});
    let answer = first.plan(gather.clone()).await;
    assert_eq!(answer["plan"]["steps"].as_array().unwrap().len(), 4);
    assert_eq!(sponsors(&answer), [of("A-6")]);
    let journal = Arc::new(Journal::default());
    let (w, j) = (wallet.clone(), journal.clone());
    blocking(move || {
        w.send_confirm(true).expect("confirm");
        w.send_round(j).expect("first round");
        w.send_cancel();
    })
    .await;
    let state = journal.states.lock().unwrap().last().unwrap().clone();
    let endpoint = a.url.clone();
    let progress = blocking(move || {
        let restored = restored_wallet();
        restored.send_resume(endpoint, state).expect("resume");
        run_send(&restored, Arc::new(Journal::default()))
    })
    .await;
    assert_eq!(progress["failed"], 0, "{progress}");
    let gathered = a.token_balance(&usdt.address, of("A-6")).await;
    assert_eq!(gathered, usdt.units("55"));

    first.open_send(&a, &usdc.asset, 6).await;
    first.plan(gather.clone()).await;
    wallet
        .send_choose(paths[of("A-2")].clone(), Some(false))
        .unwrap();
    let answer = first.plan(gather).await;
    assert_eq!(answer["plan"]["amount"], usdc.units("18").to_string());
    assert_eq!(first.run().await["failed"], 0);
    let usdc_at = |address: &str| {
        let address = address.to_string();
        let (a, usdc) = (&a, &usdc);
        async move { a.token_balance(&usdc.address, &address).await }
    };
    assert_eq!(usdc_at(of("A-6")).await, usdc.units("18"));
    assert_eq!(usdc_at(of("A-2")).await, usdc.units("25"));
    assert_eq!(usdc_at(of("A-1")).await, 0);
    assert_eq!(usdc_at(of("A-7")).await, 0);

    // 6. The deposit shop: contracts hold the money, and only the merchant's address can pay.
    let deposits = [
        sell(&second, &a, "B-1", 2, Some(&usdc), usdc.units("30")).await,
        sell(&second, &a, "B-2", 3, Some(&usdc), usdc.units("12")).await,
        sell(&second, &a, "B-3", 4, None, 3 * ETHER / 10).await,
        sell(&second, &b, "B-4", 5, Some(&usdc_b), usdc_b.units("9")).await,
    ];
    second.settle(&deposits).await;
    let merchant = own(1).as_str().unwrap().to_ascii_lowercase();
    let answer = second.sweep(&a, &usdc.asset).await;
    assert_eq!(code(&answer), "insufficient_gas", "{answer}");
    let missing = number(&answer["problem"]["missing"]);
    // The first shop's sales in the coin pay for it, on each network.
    for anvil in [&a, &b] {
        first.open_send(anvil, &anvil.native(), 18).await;
        let answer = first
            .plan(json!({"to": merchant, "amount": (missing * 10).to_string()}))
            .await;
        assert!(answer["plan"].is_object(), "{answer}");
        assert_eq!(first.run().await["failed"], 0);
    }
    assert_eq!(second.collect(&a, &usdc.asset).await, usdc.units("42"));
    assert_eq!(second.collect(&a, &a.native()).await, 3 * ETHER / 10);
    assert_eq!(second.collect(&b, &usdc_b.asset).await, usdc_b.units("9"));
    // The contract of B-1 exists now; its customer pays it once more.
    let again = sell(&second, &a, "B-1", 2, Some(&usdc), usdc.units("4")).await;
    assert_eq!(again.address, deposits[0].address);
    second.settle(std::slice::from_ref(&again)).await;
    assert_eq!(second.collect(&a, &usdc.asset).await, usdc.units("4"));
    assert_eq!(usdc_at(&merchant).await, usdc.units("46"));
    let answer = second.sweep(&a, &usdc.asset).await;
    assert_eq!(code(&answer), "nothing_to_collect", "{answer}");

    // 7. Everything left of the first shop goes out, tokens first: they need the coin.
    let books = first.books.clone();
    blocking(move || books.check("known")).await;
    for (asset, decimals) in [(&usdt.asset, 6), (&usdc.asset, 6), (&a.native(), 18)] {
        first.open_send(&a, asset, decimals).await;
        let answer = first.plan(everything.clone()).await;
        assert!(answer["plan"].is_object(), "{asset}: {answer}");
        assert_eq!(first.run().await["failed"], 0, "{asset}");
    }
    assert_eq!(
        a.token_balance(&usdt.address, treasury).await,
        usdt.units("55")
    );
    assert_eq!(usdc_at(treasury).await, usdc.units("43"));
    let mut left = a.balance(&own_first).await;
    for sale in sales.iter().chain([&small, &late]) {
        left += a.balance(&sale.address).await;
    }
    assert!(left < ETHER / 1_000, "{left} wei stayed behind");
    let _ = std::fs::remove_dir_all(&dir);
}
