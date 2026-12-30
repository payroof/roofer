//! Payroof, Stor and Payroof Wallet as one system, on a local Anvil chain:
//!
//! 1. The Wallet registers a project on a real `payroof` server (its release binary).
//! 2. The Wallet creates the project's store on Stor, which prepares the store's sheet
//!    (an in-memory `Source`: Google Sheets are not reachable from a test).
//! 3. Stor syncs the sheet, connects to Payroof and registers its webhook.
//! 4. Two customers check out the same product and pay to its one address on Anvil.
//! 5. Payroof sees and confirms the transfers and signs webhooks; Stor tells the orders apart
//!    by their exact amount, delivers them and lists them on the Orders tab.
//! 6. The Wallet finds the paid address in the project's address list, with both payments on
//!    it, and derives the same address itself: the money is the merchant's.
//!
//! Needs `anvil` on PATH and the Payroof binary (`PAYROOF_BIN`, default
//! `payroof/target/release/payroof` in the workspace); `roofer e2e` builds it and runs this test.

mod common;

use common::*;
use serde_json::Value;

#[tokio::test(flavor = "multi_thread")]
async fn a_purchase_on_a_stor_storefront_pays_the_merchants_own_address() {
    let dir = temp_dir("purchase");
    let anvil = Anvil::start(31337).await;
    anvil.deploy_factory().await;
    let watch = Watch::new(&anvil, "Anvil", vec![]);
    let network = watch.network();
    let server = Payroof::start(&[watch], &dir, 0).await;
    let payroof = server.origin.clone();
    let (stor, app, memory) = stor(&payroof).await;

    // 1–3. The merchant's Wallet: a project on Payroof, its store on Stor with Stor's
    // sample catalog, and a USD rate for Anvil ETH.
    let eth = anvil.native();
    let merchant = Merchant::open(
        &payroof,
        &stor,
        &app,
        &memory,
        vec![network],
        "bip32",
        &[(&eth, "3000")],
        None,
    )
    .await;
    let origin = stor.clone();
    let info: serde_json::Value =
        blocking(move || serde_json::from_str(&wallet::ffi::stor_info(origin).unwrap()).unwrap())
            .await;
    assert_eq!(info["share_with"], "stor@example.iam.gserviceaccount.com");
    assert_eq!(
        info["store_url"]
            .as_str()
            .unwrap()
            .replace("{store}", "shop"),
        merchant.storefront
    );
    assert_eq!(memory.setting("Payments", "URL"), payroof);
    // Every sample product Stor wrote below the header of Products is live.
    let products = memory.tab("Products").rows.len() - 1;
    let status = memory.setting("Store", "STATUS");
    assert!(
        status.starts_with(&format!("Live · {products} products")),
        "{status}"
    );

    // 4. Two customers buy the same product at the same time. All its orders are paid to its
    // one address and told apart by their exact amount.
    let sku = "starter-guide";
    let mut orders = Vec::new();
    for ip in ["10.0.0.1", "10.0.0.2"] {
        let customer = Customer::visit(&merchant.storefront, ip).await.0;
        customer.add(sku, 1).await.ok();
        let order = customer.checkout(&eth, &[sku]).await.ok();
        assert_eq!(order["status"], "awaiting_payment", "{order}");
        assert_eq!(order["chain"], anvil.chain);
        orders.push((customer, order));
    }
    let amount = |order: &Value| order["amount"].as_str().unwrap().parse::<u128>().unwrap();
    let address = orders[0].1["address"].as_str().unwrap().to_string();
    assert_eq!(orders[1].1["address"], address.as_str());
    let total: u128 = orders.iter().map(|(_, order)| amount(order)).sum();
    assert_ne!(amount(&orders[0].1), amount(&orders[1].1));
    // The second pays first: the amount says whose payment it is.
    for (n, (customer, order)) in orders.iter().enumerate().rev() {
        anvil
            .pay_native(&anvil.accounts[8 + n], &address, amount(order))
            .await;

        // 5. Payroof confirms it and Stor delivers.
        let delivered = customer
            .wait_status(order["id"].as_str().unwrap(), "delivered", 90)
            .await;
        assert_eq!(delivered["paid"], amount(order).to_string());
        assert!(delivered["transaction"].as_str().unwrap().starts_with("0x"));
        assert!(
            !delivered["delivery"].as_array().unwrap().is_empty(),
            "{delivered}"
        );
        if n == 1 {
            let (first, waiting) = &orders[0];
            let waiting = first.order(waiting["id"].as_str().unwrap()).await;
            assert_eq!(waiting["status"], "awaiting_payment", "{waiting}");
        }
    }
    // The Orders tab gets both sales.
    let sales = eventually("two rows on the Orders tab", 30, || async {
        let rows = memory.tab("Orders").rows;
        (rows.len() > 2).then_some(rows)
    })
    .await;
    assert!(
        sales[1..].iter().all(|row| row.contains(&sku.to_string())),
        "{sales:?}"
    );

    // 6. The merchant's Wallet reads where it was paid and derives the address on its own;
    // it is not the account's Receive address.
    let books = merchant.books.clone();
    let (summary, totals, derived) = blocking(move || {
        let summary = books.sync();
        books.check("known");
        let derived = parse(&books.wallet.exact_path("m/44'/60'/0'/1/0".into()).unwrap());
        (summary, books.totals(), derived)
    })
    .await;
    assert_eq!(
        (&summary["next_address_index"], &summary["known"]),
        (&1.into(), &1.into()),
        "one address for both orders"
    );
    assert!(
        derived["address"]
            .as_str()
            .unwrap()
            .eq_ignore_ascii_case(&address),
        "{derived}"
    );
    assert_eq!(totals, [(eth.clone(), total)].into());
    assert_ne!(address.to_ascii_lowercase(), merchant.receive);
    let _ = std::fs::remove_dir_all(&dir);
}
