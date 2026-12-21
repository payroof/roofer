//! Holdings and Send, full stack: the real `payroof` binary, an Anvil chain and the Wallet
//! core.
//!
//! A project hands out 30 payment references. Customers pay each address in an ERC-20
//! (all 30) and in the coin (10 of them): the token-only addresses hold no gas. Once
//! confirmed, Payroof's holdings index must say what the addresses hold: totals, and
//! address pages with the payers. Then the Wallet's one Send moves part of each asset, and
//! then everything, to an outside address, handling gas itself (top-ups). A payer on the
//! user's deny list holds back the address it paid, unless the user includes it. After the
//! sends have confirmed, Payroof's holdings are what is left, from the outgoing movements
//! it indexed.
//!
//! Needs `anvil`, `solc` and the Payroof release binary (`roofer e2e`).

mod common;

use common::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use wallet::ffi::Wallet;

const REFERENCES: usize = 30;
/// The reference paid by the flagged payer, with the largest token balance.
const FLAGGED: usize = 7;
const RECIPIENT: &str = "0x4444444444444444444444444444444444444444";

/// Payer `n` of the references (Anvil accounts 1, 2, 4, 5, 6; account 3 is the flagged one).
fn payer(anvil: &Anvil, reference: usize) -> String {
    if reference == FLAGGED {
        return anvil.accounts[3].clone();
    }
    anvil.accounts[[1, 2, 4, 5, 6][reference % 5]].clone()
}

/// Whole tokens held by reference `n` (6 decimals), distinct and growing with `n`.
fn tokens(token: &Token, reference: usize) -> u128 {
    if reference == FLAGGED {
        token.units("1000")
    } else {
        token.units(&((reference + 1) * 10).to_string())
    }
}

/// Coin paid to reference `n` (only the first ten): 0.5 ETH plus 0.1 ETH per step.
fn coin(reference: usize) -> u128 {
    ETHER / 2 + reference as u128 * ETHER / 10
}

/// A Payroof read with the grant's key.
struct Index {
    http: reqwest::Client,
    base: String,
    key: String,
}
impl Index {
    async fn get(&self, path: &str) -> Value {
        let reply = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.key)
            .send()
            .await
            .unwrap();
        let status = reply.status();
        let body: Value = reply.json().await.unwrap();
        assert!(status.is_success(), "{path}: {status} {body}");
        body
    }
    /// The project's holdings of one asset: `(total, addresses)`, or zeros.
    async fn total(&self, asset: &str) -> (u128, u64) {
        let all = self.get(&format!("/v1/projects/{PROJECT}/holdings")).await;
        all["assets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["asset"] == asset)
            .map_or((0, 0), |a| {
                (
                    a["total"].as_str().unwrap().parse().unwrap(),
                    a["addresses"].as_str().unwrap().parse().unwrap(),
                )
            })
    }
    /// Every address page of one asset, `limit` rows at a time (the asset's `/` escaped).
    async fn rows(&self, asset: &str, limit: usize) -> Vec<Value> {
        let escaped = asset.replace('/', "%2F");
        let mut rows = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut path =
                format!("/v1/projects/{PROJECT}/holdings/{escaped}/addresses?limit={limit}");
            if let Some(cursor) = &cursor {
                path += &format!("&cursor={cursor}");
            }
            let page = self.get(&path).await;
            let items = page["items"].as_array().unwrap();
            assert!(items.len() <= limit, "{page}");
            rows.extend(items.iter().cloned());
            match page["next"].as_str() {
                Some(next) => cursor = Some(next.to_string()),
                None => return rows,
            }
        }
    }
}

/// What the chain holds of the asset on each of the addresses (those holding any).
async fn on_chain(
    anvil: &Anvil,
    token: Option<&Token>,
    addresses: &[String],
) -> HashMap<String, u128> {
    let mut chain = HashMap::new();
    for a in addresses {
        let held = match token {
            Some(t) => anvil.token_balance(&t.address, a).await,
            None => anvil.balance(a).await,
        };
        if held > 0 {
            chain.insert(a.clone(), held);
        }
    }
    chain
}

/// Waits until Payroof's holdings of the asset equal what the chain holds on the project's
/// addresses (so every movement is confirmed and indexed), then checks every row against
/// the chain and returns the rows.
async fn settled(
    index: &Index,
    anvil: &Anvil,
    token: Option<&Token>,
    addresses: &[String],
) -> Vec<Value> {
    let asset = token.map_or_else(|| anvil.native(), |t| t.asset.clone());
    eventually("the holdings to equal the chain", 90, || async {
        let chain = on_chain(anvil, token, addresses).await;
        let (total, count) = index.total(&asset).await;
        (total == chain.values().sum::<u128>() && count == chain.len() as u64).then_some(())
    })
    .await;
    let chain = on_chain(anvil, token, addresses).await;
    let rows = index.rows(&asset, 7).await;
    assert_eq!(rows.len(), chain.len(), "{rows:?}");
    for row in &rows {
        let address = row["address"].as_str().unwrap();
        assert_eq!(
            row["balance"].as_str().unwrap().parse::<u128>().unwrap(),
            chain[address],
            "{address}: {row}"
        );
        assert_eq!(row["approximate"], false, "{row}");
    }
    rows
}

#[tokio::test(flavor = "multi_thread")]
async fn holdings_index_and_send_from_many_payment_addresses() {
    let dir = temp_dir("holdings");
    let anvil = Anvil::start(31337).await;
    let deployer = anvil.accounts[19].clone();
    let token = Contracts::compile()
        .deploy(&anvil, &deployer, "TST", 6, Kind::Plain)
        .await;
    for account in 1..=6 {
        anvil
            .pay_token(
                &token.address,
                &deployer,
                &anvil.accounts[account],
                token.units("100000"),
            )
            .await;
    }
    let (payroof, _payroof) = payroof(
        &[Watch {
            anvil: &anvil,
            name: "Anvil",
            tokens: vec![&token],
        }],
        &dir,
    )
    .await;

    // The Wallet's project, and a key to allocate references and read the index with.
    // SAFETY: set before the Wallet core reads the environment, by every test alike.
    unsafe { std::env::set_var("PAYROOF_WALLET_LOCAL_DEVELOPMENT", "1") };
    let p = payroof.clone();
    let (wallet, grant) = blocking(move || {
        let wallet = Wallet::create(MERCHANT_MNEMONIC.into(), PIN.into()).unwrap();
        wallet.unlock(PIN.into()).unwrap();
        assert_eq!(wallet.add_project("Main".into(), Some(0)).unwrap(), 0);
        wallet.connect(p.clone(), PROJECT.into(), 0).unwrap();
        let grant: Value = serde_json::from_str(
            &wallet
                .create_grant(
                    p,
                    PROJECT.into(),
                    "e2e".into(),
                    vec!["references".into(), "holdings".into()],
                )
                .unwrap(),
        )
        .unwrap();
        (wallet, grant)
    })
    .await;
    let index = Index {
        http: reqwest::Client::builder().no_proxy().build().unwrap(),
        base: payroof.clone(),
        key: grant["token"].as_str().unwrap().to_string(),
    };

    // 30 payment references, one address each.
    let mut addresses = Vec::new();
    for n in 0..REFERENCES {
        let reply = index
            .http
            .put(format!(
                "{payroof}/v1/projects/{PROJECT}/references/PAY-{n:02}"
            ))
            .bearer_auth(&index.key)
            .send()
            .await
            .unwrap();
        assert!(reply.status().is_success(), "{}", reply.status());
        let body: Value = reply.json().await.unwrap();
        let destination = body["destinations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["chain"] == anvil.chain)
            .unwrap_or_else(|| panic!("{body}"));
        addresses.push(
            destination["address"]
                .as_str()
                .unwrap()
                .to_ascii_lowercase(),
        );
    }

    // Customers pay: every address in the token, the first ten also in coin.
    let mut hashes = Vec::new();
    for (n, address) in addresses.iter().enumerate() {
        let from = payer(&anvil, n);
        hashes.push(
            anvil
                .submit_token(&token.address, &from, address, tokens(&token, n))
                .await,
        );
        if n < 10 {
            hashes.push(anvil.submit_native(&from, address, coin(n)).await);
        }
    }
    for hash in &hashes {
        assert_eq!(anvil.receipt(hash).await["status"], "0x1");
    }
    let token_total: u128 = (0..REFERENCES).map(|n| tokens(&token, n)).sum();
    let coin_total: u128 = (0..10).map(coin).sum();

    // Once confirmed: totals, then the address pages with the payers.
    eventually("the payments in the holdings", 90, || async {
        (index.total(&token.asset).await == (token_total, 30)
            && index.total(&anvil.native()).await == (coin_total, 10))
            .then_some(())
    })
    .await;
    // The Wallet reads the same totals with its own credential.
    let (w, p) = (wallet.clone(), payroof.clone());
    let totals: Value =
        serde_json::from_str(&blocking(move || w.holdings(p, PROJECT.into()).unwrap()).await)
            .unwrap();
    let held = totals["assets"].as_array().unwrap();
    assert_eq!(held.len(), 2, "{totals}");
    for (asset, total, count) in [
        (&token.asset, token_total, 30),
        (&anvil.native(), coin_total, 10),
    ] {
        let entry = held.iter().find(|a| a["asset"] == *asset).unwrap();
        assert_eq!(entry["total"], total.to_string(), "{totals}");
        assert_eq!(entry["addresses"], count.to_string(), "{totals}");
        assert_eq!(entry["chain"], anvil.chain);
    }
    let rows = index.rows(&token.asset, 7).await;
    assert_eq!(rows.len(), 30, "five pages of seven");
    let balances: Vec<u128> = rows
        .iter()
        .map(|r| r["balance"].as_str().unwrap().parse().unwrap())
        .collect();
    assert!(
        balances.windows(2).all(|w| w[0] >= w[1]),
        "largest first: {balances:?}"
    );
    assert_eq!(rows[0]["reference"], format!("PAY-{FLAGGED:02}"));
    let wallet_path = |index: &str| format!("m/44'/60'/0'/1/{index}");
    for row in &rows {
        let n: usize = row["reference"].as_str().unwrap()[4..].parse().unwrap();
        assert_eq!(row["address"], addresses[n], "{row}");
        assert_eq!(row["balance"], tokens(&token, n).to_string(), "{row}");
        assert_eq!(row["approximate"], false, "{row}");
        assert_eq!(row["payers"], json!([payer(&anvil, n)]), "{row}");
        // The index number is the derivation index: the Wallet gets the same address.
        let (w, path) = (wallet.clone(), wallet_path(row["index"].as_str().unwrap()));
        let derived: Value =
            serde_json::from_str(&blocking(move || w.exact_path(path).unwrap()).await).unwrap();
        assert_eq!(
            derived["address"].as_str().unwrap().to_ascii_lowercase(),
            addresses[n]
        );
    }
    let coin_rows = index.rows(&anvil.native(), 4).await;
    assert_eq!(coin_rows.len(), 10);
    for row in &coin_rows {
        let n: usize = row["reference"].as_str().unwrap()[4..].parse().unwrap();
        assert!(n < 10, "{row}");
        assert_eq!(row["balance"], coin(n).to_string(), "{row}");
        assert_eq!(row["payers"], json!([payer(&anvil, n)]), "{row}");
    }
    // A bad page request and an asset nobody holds.
    let none = index
        .rows(&format!("{}/erc20:0x{}", anvil.chain, "11".repeat(20)), 7)
        .await;
    assert!(none.is_empty());

    // The payer of the flagged address is on the user's deny list: it is held back.
    let flagged = payer(&anvil, FLAGGED);
    let w = wallet.clone();
    let list = blocking(move || {
        w.screening_edit(
            json!({"op": "set", "address": flagged, "kind": "deny", "note": "chargeback"})
                .to_string(),
        )
        .unwrap()
    })
    .await;
    assert!(list.contains("\"count\":1"), "{list}");

    let send = |asset: String, decimals: u32| {
        let (w, rpc, origin) = (wallet.clone(), anvil.url.clone(), payroof.clone());
        let chain = anvil.chain.clone();
        move || {
            let open = json!({"chain": chain, "asset": asset, "decimals": decimals, "slot": 0,
                              "payroof": {"origin": origin, "project": PROJECT}});
            let opened: Value =
                serde_json::from_str(&w.send_open(rpc, open.to_string(), false).unwrap()).unwrap();
            assert_eq!(opened["source"], "index");
        }
    };
    let plan = |request: Value| {
        let w = wallet.clone();
        async move {
            let answer =
                blocking(move || w.send_plan(request.to_string()).expect("send_plan")).await;
            let plan: Value = serde_json::from_str(&answer).unwrap();
            assert!(plan.get("plan").is_some(), "{plan}");
            plan
        }
    };
    let run = || {
        let w = wallet.clone();
        async move {
            let progress = blocking(move || run_send(&w, Arc::new(Journal::default()))).await;
            assert_eq!(progress["failed"], 0, "{progress}");
            assert_eq!(progress["confirmed"], progress["total"], "{progress}");
            progress
        }
    };
    let used = |plan: &Value| -> Vec<(String, u128)> {
        plan["plan"]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["address"].as_str().unwrap().to_string(),
                    s["amount"].as_str().unwrap().parse().unwrap(),
                )
            })
            .collect()
    };

    // ---- The token: part, then Max. Nine tenths of the addresses hold no gas.
    blocking(send(token.asset.clone(), token.decimals)).await;
    // 700 tokens: the three largest unflagged balances (300, 290 and 110 of 280).
    let part = token.units("700");
    let reviewed = plan(json!({"to": RECIPIENT, "amount": part.to_string()})).await;
    assert_eq!(
        used(&reviewed),
        [
            (addresses[29].clone(), token.units("300")),
            (addresses[28].clone(), token.units("290")),
            (addresses[27].clone(), token.units("110")),
        ],
        "{reviewed}"
    );
    let (w, filter) = (wallet.clone(), json!({"risk": "blocked"}).to_string());
    let view: Value =
        serde_json::from_str(&blocking(move || w.send_sources(filter).unwrap()).await).unwrap();
    assert_eq!(view["rows"][0]["address"], addresses[FLAGGED], "{view}");
    assert_eq!(view["rows"][0]["included"], false, "{view}");
    assert_eq!(
        view["rows"][0]["reasons"][0]["code"], "local_deny",
        "{view}"
    );

    let kinds: Vec<&str> = reviewed["plan"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds.iter().filter(|k| **k == "top_up").count(),
        3,
        "no gas: {kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|k| **k == "transfer").count(),
        3,
        "{kinds:?}"
    );
    run().await;
    assert_eq!(anvil.token_balance(&token.address, RECIPIENT).await, part);
    // Payroof sees the outgoing transfers once they are confirmed.
    let rows = settled(&index, &anvil, Some(&token), &addresses).await;
    assert_eq!(rows.len(), 28, "two addresses emptied");
    assert_eq!(index.total(&token.asset).await, (token_total - part, 28));
    let row = rows.iter().find(|r| r["address"] == addresses[27]).unwrap();
    assert_eq!(row["balance"], token.units("170").to_string(), "{row}");

    // Max: everything but the flagged address's, whatever the gas arrangement.
    blocking(send(token.asset.clone(), token.decimals)).await;
    let everything = plan(json!({"to": RECIPIENT, "all": true})).await;
    assert_eq!(everything["more"], false);
    let sources = used(&everything);
    assert_eq!(sources.len(), 27, "28 holders, one flagged: {everything}");
    assert!(sources.iter().all(|(a, _)| *a != addresses[FLAGGED]));
    let rest = token_total - part - token.units("1000");
    assert_eq!(sources.iter().map(|s| s.1).sum::<u128>(), rest);
    assert_eq!(everything["plan"]["amount"], rest.to_string());
    assert!(
        everything["plan"]["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["address"] == addresses[FLAGGED] && s["reason"] == "risk"),
        "{everything}"
    );
    run().await;
    assert_eq!(
        anvil.token_balance(&token.address, RECIPIENT).await,
        part + rest
    );
    assert_eq!(
        anvil
            .token_balance(&token.address, &addresses[FLAGGED])
            .await,
        token.units("1000"),
        "the flagged payer's funds stay"
    );
    let rows = settled(&index, &anvil, Some(&token), &addresses).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["address"], addresses[FLAGGED]);
    assert_eq!(rows[0]["payers"], json!([payer(&anvil, FLAGGED)]));
    assert_eq!(index.total(&token.asset).await, (token.units("1000"), 1));
    let (w, p) = (wallet.clone(), payroof.clone());
    let totals: Value =
        serde_json::from_str(&blocking(move || w.holdings(p, PROJECT.into()).unwrap()).await)
            .unwrap();
    let entry = totals["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["asset"] == token.asset)
        .unwrap();
    assert_eq!(entry["total"], token.units("1000").to_string(), "{totals}");

    // ---- The coin: part, then Max. Every source pays its own fee out of its balance.
    // The ten addresses that paid for gas of others, and the addresses they topped up, are
    // whatever the chain says now; Payroof must agree with it after the sends.
    settled(&index, &anvil, None, &addresses).await;
    let flagged_coin = anvil.balance(&addresses[FLAGGED]).await;
    assert_eq!(
        flagged_coin,
        coin(FLAGGED),
        "nobody spends from the flagged address"
    );
    blocking(send(anvil.native(), 18)).await;
    let two = 2 * ETHER;
    let reviewed = plan(json!({"to": RECIPIENT, "amount": two.to_string()})).await;
    let sources = used(&reviewed);
    assert!(
        sources.iter().all(|(a, _)| *a != addresses[FLAGGED]),
        "{reviewed}"
    );
    assert_eq!(sources.iter().map(|s| s.1).sum::<u128>(), two);
    let recipient_before = anvil.balance(RECIPIENT).await;
    run().await;
    assert_eq!(anvil.balance(RECIPIENT).await - recipient_before, two);
    settled(&index, &anvil, None, &addresses).await;

    blocking(send(anvil.native(), 18)).await;
    let everything = plan(json!({"to": RECIPIENT, "all": true})).await;
    let sources = used(&everything);
    assert!(
        sources.iter().all(|(a, _)| *a != addresses[FLAGGED]),
        "{everything}"
    );
    let amount: u128 = everything["plan"]["amount"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(sources.iter().map(|s| s.1).sum::<u128>(), amount);
    let recipient_before = anvil.balance(RECIPIENT).await;
    run().await;
    assert_eq!(anvil.balance(RECIPIENT).await - recipient_before, amount);
    assert_eq!(anvil.balance(&addresses[FLAGGED]).await, flagged_coin);
    let rows = settled(&index, &anvil, None, &addresses).await;
    let held: &Value = rows
        .iter()
        .find(|r| r["address"] == addresses[FLAGGED])
        .expect("the flagged address still holds its coin");
    assert_eq!(held["balance"], flagged_coin.to_string());
    // What is left besides it is what the fees left behind: less than a tenth of a coin.
    let others: u128 = rows
        .iter()
        .filter(|r| r["address"] != addresses[FLAGGED])
        .map(|r| r["balance"].as_str().unwrap().parse::<u128>().unwrap())
        .sum();
    assert!(others < ETHER / 10, "left over: {others}");
}
