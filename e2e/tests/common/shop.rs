//! A shop's own server: it asks Payroof for an address per order with a delegated token and
//! listens for signed webhooks, and its merchant reads, sends and collects with the Wallet.
use super::*;

/// Webhooks received, by transfer: `(event, reference, asset, amount, from)`.
pub type Inbox = Arc<Mutex<Vec<Value>>>;

/// A shop's server: it asks Payroof for an address per order and listens for payments.
pub struct Shop {
    pub books: Books,
    pub slot: u32,
    pub token: String,
    pub inbox: Inbox,
    /// The webhook secret. Without it the shop's server is down: it answers 503.
    pub secret: Arc<Mutex<Option<[u8; 32]>>>,
    pub http: reqwest::Client,
}

/// Receives webhooks and keeps the ones whose signature is right, each once.
pub async fn receiver(secret: Arc<Mutex<Option<[u8; 32]>>>) -> (String, Inbox) {
    use axum::{body::Bytes, http::HeaderMap, http::StatusCode, routing::post};
    let inbox = Inbox::default();
    let kept = inbox.clone();
    let hook = move |headers: HeaderMap, body: Bytes| {
        let (kept, secret) = (kept.clone(), secret.clone());
        async move {
            let header = |name: &str| headers[name].to_str().unwrap().to_string();
            let timestamp: i64 = header("payroof-timestamp").parse().unwrap();
            let Some(secret) = *secret.lock().unwrap() else {
                return StatusCode::SERVICE_UNAVAILABLE;
            };
            let expected = stortop::payroof::signature::sign_webhook(&secret, timestamp, &body);
            assert_eq!(header("payroof-signature"), expected, "a forged webhook");
            let event: Value = serde_json::from_slice(&body).unwrap();
            let mut kept = kept.lock().unwrap();
            if !kept.iter().any(|e| e["id"] == event["id"]) {
                kept.push(event);
            }
            StatusCode::NO_CONTENT
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/payments", listener.local_addr().unwrap());
    let router = axum::Router::new().route("/payments", post(hook));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, inbox)
}

impl Shop {
    pub async fn open(
        wallet: &Arc<wallet::ffi::Wallet>,
        slot: u32,
        mode: &'static str,
        origin: &str,
        chains: &[Network],
    ) -> Shop {
        let (w, o, c) = (wallet.clone(), origin.to_string(), chains.to_vec());
        let (id, token) = blocking(move || {
            let connected = connect_account(&w, slot, &o, mode, &c);
            let id = connected["project"]["id"].as_str().unwrap().to_string();
            let permissions = vec!["references".into(), "webhooks".into()];
            let grant = parse(
                &w.create_grant(o, id.clone(), "server".into(), permissions)
                    .expect("grant"),
            );
            (id, grant["token"].as_str().unwrap().to_string())
        })
        .await;
        let secret = Arc::new(Mutex::new(None));
        let (url, inbox) = receiver(secret.clone()).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let created: Value = http
            .post(format!("{origin}/v1/webhooks"))
            .bearer_auth(&token)
            .json(&json!({"url": url, "events": ["seen", "confirmed"]}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        *secret.lock().unwrap() = Some(
            stortop::payroof::signature::decode_webhook_secret(created["secret"].as_str().unwrap())
                .unwrap(),
        );
        Shop {
            books: Books {
                wallet: wallet.clone(),
                origin: origin.into(),
                id,
                chains: chains.to_vec(),
            },
            slot,
            token,
            inbox,
            secret,
            http,
        }
    }

    /// The address of an order on a network.
    pub async fn address(&self, order: &str, chain: &str) -> String {
        let response = self
            .http
            .put(format!("{}/v1/references/{order}", self.books.origin))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success(), "{}", response.status());
        let reference: Value = response.json().await.unwrap();
        reference["destinations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["chain"] == chain)
            .unwrap_or_else(|| panic!("no destination on {chain}: {reference}"))["address"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
    }

    /// Waits until the shop was told of every sale, then reads what the wallet holds.
    pub async fn settle(&self, sales: &[Sale]) {
        for sale in sales {
            eventually(&format!("the payment of {}", sale.order), 60, || async {
                let told = self
                    .inbox
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|e| e["event"] == "confirmed" && e["transaction"] == sale.hash.as_str())
                    .cloned()
                    .collect::<Vec<_>>();
                assert!(told.len() <= 1, "told twice: {told:?}");
                let event = told.first()?;
                assert_eq!(event["reference"], sale.order.as_str(), "{event}");
                assert_eq!(event["asset"], sale.asset.as_str(), "{event}");
                assert_eq!(event["amount"], sale.amount.to_string(), "{event}");
                assert_eq!(event["from"], sale.payer.as_str(), "{event}");
                Some(())
            })
            .await;
        }
        let books = self.books.clone();
        blocking(move || {
            books.sync();
            books.check("known");
        })
        .await;
    }

    /// The webhooks received of one kind.
    pub fn told(&self, event: &str) -> Vec<Value> {
        let inbox = self.inbox.lock().unwrap();
        inbox
            .iter()
            .filter(|e| e["event"] == event)
            .cloned()
            .collect()
    }

    /// Waits until the shop was told of this many confirmed payments, then reads what the
    /// wallet holds.
    pub async fn settle_count(&self, payments: usize) {
        eventually(&format!("{payments} payments"), 120, || async {
            let told = self.told("confirmed").len();
            assert!(told <= payments, "{told} payments, not {payments}");
            (told == payments).then_some(())
        })
        .await;
        let books = self.books.clone();
        blocking(move || {
            books.sync();
            books.check("known");
        })
        .await;
    }

    pub async fn open_send(&self, anvil: &Anvil, asset: &str, decimals: u8) {
        let (wallet, rpc, slot) = (self.books.wallet.clone(), anvil.url.clone(), self.slot);
        let open = json!({"chain": anvil.chain, "asset": asset, "decimals": decimals,
                          "slot": slot});
        blocking(move || {
            wallet
                .send_open(rpc, open.to_string(), false)
                .expect("open")
        })
        .await;
    }

    /// `{"plan": …}` or `{"problem": …}`.
    pub async fn plan(&self, request: Value) -> Value {
        let wallet = self.books.wallet.clone();
        blocking(move || parse(&wallet.send_plan(request.to_string()).expect("plan"))).await
    }

    /// The addresses the wallet offers as gas payers.
    pub async fn payers(&self) -> Vec<String> {
        let wallet = self.books.wallet.clone();
        let payers = blocking(move || parse(&wallet.send_payers().expect("payers"))).await;
        payers
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["address"].as_str().unwrap().to_string())
            .collect()
    }

    /// Chooses who pays the gas on a network; none leaves it to the wallet.
    pub async fn choose_payer(&self, chain: &str, paths: Vec<String>) {
        let edit = json!({"op": "set_gas_payers", "chain": chain, "slot": self.slot,
                          "paths": paths});
        self.books
            .wallet
            .send_edit(edit.to_string())
            .expect("choose a payer");
    }

    pub async fn run(&self) -> Value {
        let wallet = self.books.wallet.clone();
        blocking(move || run_send(&wallet, Arc::new(Journal::default()))).await
    }

    pub async fn sweep(&self, anvil: &Anvil, asset: &str) -> Value {
        let books = self.books.clone();
        let request = json!({"origin": books.origin, "id": books.id, "endpoint": anvil.url,
                             "chain": anvil.chain, "asset": asset});
        blocking(move || {
            parse(
                &books
                    .wallet
                    .sweep_preview(request.to_string(), false)
                    .expect("preview"),
            )
        })
        .await
    }

    /// Collects what one preview offers; returns what arrived.
    pub async fn collect_some(&self, anvil: &Anvil, asset: &str) -> u128 {
        let answer = self.sweep(anvil, asset).await;
        assert!(answer["preview"].is_object(), "{answer}");
        assert_eq!(self.run().await["failed"], 0);
        number(&answer["preview"]["received"])
    }

    /// Previews and carries out a collection; returns what arrived.
    pub async fn collect(&self, anvil: &Anvil, asset: &str) -> u128 {
        let answer = self.sweep(anvil, asset).await;
        assert!(answer["preview"].is_object(), "{answer}");
        assert_eq!(answer["preview"]["excluded"], json!([]), "{answer}");
        assert_eq!(self.run().await["failed"], 0);
        number(&answer["preview"]["received"])
    }
}

pub struct Sale {
    pub order: String,
    pub address: String,
    pub payer: String,
    pub asset: String,
    pub amount: u128,
    pub hash: String,
}

/// A customer pays an order in the coin (`token` none) or in a token.
pub async fn sell(
    shop: &Shop,
    anvil: &Anvil,
    order: &str,
    customer: usize,
    token: Option<&Token>,
    amount: u128,
) -> Sale {
    let address = shop.address(order, &anvil.chain).await;
    let payer = anvil.accounts[customer].clone();
    let (asset, hash) = match token {
        Some(token) => (
            token.asset.clone(),
            anvil
                .pay_token(&token.address, &payer, &address, amount)
                .await,
        ),
        None => (
            anvil.native(),
            anvil.pay_native(&payer, &address, amount).await,
        ),
    };
    Sale {
        order: order.into(),
        address,
        payer,
        asset,
        amount,
        hash,
    }
}

pub fn number(value: &Value) -> u128 {
    value.as_str().unwrap().parse().unwrap()
}

pub fn code(answer: &Value) -> &str {
    answer["problem"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no problem: {answer}"))
}

/// Who pays gas for others in a plan.
pub fn sponsors(answer: &Value) -> Vec<&str> {
    answer["plan"]["gas_payers"]
        .as_array()
        .unwrap_or_else(|| panic!("no plan: {answer}"))
        .iter()
        .map(|p| p["address"].as_str().unwrap())
        .collect()
}
