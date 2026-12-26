//! A store made on Stor's own page, connected to the merchant's project afterwards:
//!
//! 1. The store is created as Stor's page does it: a sheet and an address, no payments.
//!    The Payments tab waits for a URL and KEY.
//! 2. The Wallet can't create that store again (the address and the sheet are taken);
//!    it connects it instead: a key that can only create payment addresses, and the
//!    project's URL, for the merchant to paste into the Payments tab.
//! 3. Pasted in, the next sync connects the store to Payroof and lists its tokens.
//!
//! Needs `anvil` on PATH and the Payroof binary, as `purchase.rs`.

mod common;

use common::*;
use serde_json::Value;

#[tokio::test(flavor = "multi_thread")]
async fn a_store_made_on_stors_page_is_connected_with_a_key_from_the_wallet() {
    let dir = temp_dir("connect");
    let anvil = Anvil::start(31337).await;
    anvil.deploy_factory().await;
    let watch = Watch::new(&anvil, "Anvil", vec![]);
    let network = watch.network();
    let server = Payroof::start(&[watch], &dir, 0).await;
    let payroof = server.origin.clone();
    let (stor, app, memory) = stor(&payroof).await;

    // 1. Stor's page: the store and its tabs, nothing about payments.
    stortop::stores::create(&app, "shop", &format!("mem:{SHEET}"), None)
        .await
        .expect("create on Stor's page");
    let store = stortop::stores::StoreId(
        sqlx::query_scalar("SELECT id FROM stores WHERE slug='shop'")
            .fetch_one(&app.db)
            .await
            .unwrap(),
    );
    stortop::source::sync(&app, &store).await.expect("sync");
    let payments = memory.tab("Payments");
    assert_eq!(
        (payments.rows[1][1].as_str(), payments.rows[2][1].as_str()),
        ("", "")
    );
    assert!(
        payments.rows[3][1].starts_with("Add the URL and KEY"),
        "{:?}",
        payments.rows[3]
    );

    // 2. The Wallet's project; New store is refused, Connect store gives URL and KEY.
    let (p, s) = (payroof.clone(), stor.clone());
    let (refused, connected, grants) = blocking(move || {
        let wallet = restored_wallet();
        let answer = connect_project(&wallet, &p, "bip32", &[network]);
        let id = answer["project"]["id"].as_str().unwrap().to_string();
        let refused = parse(
            &wallet
                .create_store(
                    p.clone(),
                    id.clone(),
                    s,
                    "shop".into(),
                    format!("mem:{SHEET}"),
                )
                .expect("create store"),
        );
        assert!(
            wallet
                .create_store_key(p.clone(), id.clone(), "Not A Store".into())
                .is_err()
        );
        let connected = parse(
            &wallet
                .create_store_key(p.clone(), id.clone(), "shop".into())
                .expect("store key"),
        );
        let grants = parse(&wallet.grants(p, id).unwrap());
        (refused, connected, grants)
    })
    .await;
    assert_eq!(refused["error"], "subdomain_taken");
    let url = connected["url"].as_str().unwrap();
    let key = connected["key"].as_str().unwrap();
    assert_eq!(url, format!("{payroof}/v1/projects/{PROJECT}"));
    assert!(key.starts_with("prf_"), "a Payroof key");
    // The refused store took its key back; the connected one has exactly a store's.
    let named: Vec<&Value> = grants
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["name"] == "Stor shop")
        .collect();
    assert_eq!(named.len(), 1, "{grants}");
    assert_eq!(
        named[0]["permissions"],
        serde_json::json!(["references", "webhooks"])
    );

    // 3. Pasted into the Payments tab: Stor connects and lists the project's tokens.
    memory.set("Payments", 1, 1, url);
    memory.set("Payments", 2, 1, key);
    stortop::source::sync(&app, &store).await.expect("sync");
    assert_eq!(
        memory.tab("Payments").rows[3][1],
        "Tokens added; prices follow in a moment"
    );
    assert!(
        memory
            .tab("Tokens")
            .rows
            .iter()
            .any(|r| r.get(2).is_some_and(|a| *a == anvil.native())),
        "{:?}",
        memory.tab("Tokens").rows
    );
    // A USD rate typed in, as the merchant would where CoinGecko has none (Anvil ETH).
    let row = memory
        .tab("Tokens")
        .rows
        .iter()
        .position(|r| r.get(2).is_some_and(|a| *a == anvil.native()))
        .unwrap();
    memory.set("Tokens", row, 4, "3000");
    stortop::source::sync(&app, &store).await.expect("sync");
    // Every sample product Stor wrote below the Catalog's header is live.
    let products = memory.tab("Catalog").rows.len() - 1;
    let status = &memory.tab("Payments").rows[3][1];
    assert!(
        status.starts_with(&format!("Live · {products} products")),
        "{status}"
    );
}
