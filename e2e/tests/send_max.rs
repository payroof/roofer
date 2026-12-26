//! Send's Max for a network's coin, on a local Anvil chain: the fee of each address's
//! transfer comes out of the same balance, so the most an account can send is less than
//! it holds. The Wallet core says exactly how much, Review accepts exactly that much,
//! and one wei more is refused with the same figure.
//!
//! Needs `anvil` on PATH.

mod common;

use common::*;
use serde_json::{Value, json};
use wallet::ffi::Wallet;

#[tokio::test(flavor = "multi_thread")]
async fn max_for_the_networks_coin_is_what_review_accepts() {
    let anvil = Anvil::start(31337).await;
    // SAFETY: set before the Wallet core reads the environment, by every test alike.
    unsafe { std::env::set_var("PAYROOF_WALLET_LOCAL_DEVELOPMENT", "1") };
    let (wallet, addresses) = blocking(|| {
        let wallet = Wallet::create(MERCHANT_MNEMONIC.into(), PIN.into()).unwrap();
        wallet.unlock(PIN.into()).unwrap();
        assert_eq!(wallet.add_project("Main".into(), Some(0)).unwrap(), 0);
        let addresses: Vec<String> = (0..2)
            .map(|_| {
                let a: Value = serde_json::from_str(&wallet.address(0, None).unwrap()).unwrap();
                a["address"].as_str().unwrap().to_ascii_lowercase()
            })
            .collect();
        (wallet, addresses)
    })
    .await;
    // The figure from the report: 0.041164 ETH shown, and a second, small address.
    let held = [41_164_000_000_000_000u128, 1_000_000_000_000_000];
    for (address, wei) in addresses.iter().zip(held) {
        anvil.set_balance(address, wei).await;
    }
    let total: u128 = held.iter().sum();
    // No new blocks meanwhile, so every quote below sees the same base fee.
    anvil.mining(false).await;
    let recipient = "0x3333333333333333333333333333333333333333";
    // One send session for the network's coin; the plans below are all made from it.
    let (w, rpc, open) = (
        wallet.clone(),
        anvil.url.clone(),
        json!({"chain": anvil.chain, "asset": anvil.native(), "decimals": 18, "slot": 0})
            .to_string(),
    );
    let opened: Value =
        serde_json::from_str(&blocking(move || w.send_open(rpc, open, false).unwrap()).await)
            .unwrap();
    assert_eq!(opened["source"], "derived", "no project is connected");
    let plan = |request: Value| {
        let w = wallet.clone();
        async move {
            let answer =
                blocking(move || w.send_plan(request.to_string()).expect("send_plan")).await;
            serde_json::from_str::<Value>(&answer).unwrap()
        }
    };

    // Max needs no recipient yet.
    let maximum = plan(json!({"to": "", "all": true})).await;
    let maximum: u128 = maximum["plan"]["amount"]
        .as_str()
        .unwrap_or_else(|| panic!("{maximum}"))
        .parse()
        .unwrap();
    assert!(0 < maximum && maximum < total, "{maximum} of {total}");

    // Review takes exactly that much, and what is left over is exactly its fees.
    let reviewed = plan(json!({"to": recipient, "amount": maximum.to_string()})).await;
    let reviewed = reviewed.get("plan").unwrap_or_else(|| panic!("{reviewed}"));
    assert_eq!(reviewed["amount"], maximum.to_string());
    assert_eq!(
        reviewed["steps"].as_array().unwrap().len(),
        2,
        "both addresses send"
    );
    assert_eq!(
        reviewed["maximum_fee"]
            .as_str()
            .unwrap()
            .parse::<u128>()
            .unwrap(),
        total - maximum,
        "nothing left but the fees"
    );
    let w = wallet.clone();
    blocking(move || w.send_confirm(false).unwrap()).await;

    // One wei more is refused, naming the same maximum.
    let refused = plan(json!({"to": recipient, "amount": (maximum + 1).to_string()})).await;
    assert_eq!(
        refused["problem"]["code"], "insufficient_funds",
        "{refused}"
    );
    assert_eq!(refused["problem"]["held"], maximum.to_string());
}
