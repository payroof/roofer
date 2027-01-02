//! The local system the tests run against: Anvil chains with test tokens and the deposit
//! factory, the real
//! `payroof` binary watching them, Stor in this process with an in-memory sheet, the
//! merchant's Payroof Wallet and customers' browsers.
#![allow(dead_code)]

pub mod shop;

use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use stortop::source::{
    Change, Download, Failure, File, Fut, Source,
    sheet::{Cell, Tab},
};
use wallet::ffi::Wallet;
use zeroize::Zeroizing;

/// The merchant's recovery words. Anvil's accounts come from other words, so no
/// merchant address starts out with coins.
pub const MERCHANT_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
/// Anvil's own (funded, unlocked) accounts: the customers and the token deployer.
pub const BUYER_MNEMONIC: &str = "test test test test test test test test test test test junk";
pub const PIN: &str = "123456";
pub const PROJECT: &str = "shop";
pub const SHEET: &str = "sheet";
pub const ETHER: u128 = 1_000_000_000_000_000_000;

/// A child process that is killed when the test ends, pass or fail.
pub struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

pub async fn eventually<T, F>(what: &str, seconds: u64, mut probe: impl FnMut() -> F) -> T
where
    F: Future<Output = Option<T>>,
{
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(value) = probe().await {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Runs a blocking Wallet core call (it has its own runtime) off the async workers.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

pub fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("payroof-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ------------------------------------------------------------------ sheets

/// Spreadsheets in memory, keyed by ID; `mem:<id>` names one.
#[derive(Default)]
pub struct Memory {
    pub sheets: Mutex<HashMap<String, Vec<Tab>>>,
}
impl Memory {
    pub fn tab(&self, title: &str) -> Tab {
        self.sheets.lock().unwrap()[SHEET]
            .iter()
            .find(|t| t.title == title)
            .cloned()
            .unwrap_or_else(|| panic!("no tab {title}"))
    }
    /// Changes a tab, as a merchant does in the sheet.
    fn edit<T>(&self, title: &str, change: impl FnOnce(&mut Vec<Vec<String>>) -> T) -> T {
        let mut sheets = self.sheets.lock().unwrap();
        let tab = sheets
            .get_mut(SHEET)
            .unwrap()
            .iter_mut()
            .find(|t| t.title == title)
            .unwrap_or_else(|| panic!("no tab {title}"));
        change(&mut tab.rows)
    }
    /// Writes the cell of `row` under the column called `column`.
    pub fn set(&self, title: &str, row: usize, column: &str, value: &str) {
        self.edit(title, |rows| {
            let column = position(rows, column);
            write(rows, row, column, value.into());
        });
    }
    /// The value of a setting on the Store or Payments tab.
    pub fn setting(&self, title: &str, name: &str) -> String {
        self.edit(title, |rows| {
            let row = setting(rows, name);
            rows[row].get(1).cloned().unwrap_or_default()
        })
    }
    pub fn set_setting(&self, title: &str, name: &str, value: &str) {
        self.edit(title, |rows| {
            let row = setting(rows, name);
            write(rows, row, 1, value.into());
        });
    }
    /// Types a USD rate for `asset` on the Tokens tab, in place of CoinGecko's.
    pub fn set_rate(&self, asset: &str, rate: &str) {
        let row = self.edit("Tokens", |rows| {
            let column = position(rows, "Asset");
            rows.iter()
                .position(|r| r.get(column).is_some_and(|a| a == asset))
                .unwrap_or_else(|| panic!("{asset} on the Tokens tab: {rows:?}"))
        });
        self.set("Tokens", row, "CoinGecko", "");
        self.set("Tokens", row, "USD rate", rate);
    }
    /// Replaces every row below the header.
    pub fn replace_rows(&self, title: &str, new: Vec<Vec<String>>) {
        self.edit(title, |rows| {
            rows.truncate(1);
            rows.extend(new);
        });
    }
}
fn position(rows: &[Vec<String>], column: &str) -> usize {
    stortop::source::sheet::find(rows, column)
        .unwrap_or_else(|| panic!("no column {column}: {:?}", rows.first()))
}
fn setting(rows: &[Vec<String>], name: &str) -> usize {
    rows.iter()
        .position(|r| r.first().is_some_and(|n| n == name))
        .unwrap_or_else(|| panic!("no setting {name}: {rows:?}"))
}
fn write(rows: &mut Vec<Vec<String>>, row: usize, column: usize, value: String) {
    if rows.len() <= row {
        rows.resize(row + 1, Vec::new());
    }
    if rows[row].len() <= column {
        rows[row].resize(column + 1, String::new());
    }
    rows[row][column] = value;
}
fn render(cell: &Cell) -> String {
    match cell {
        Cell::Header(s) | Cell::Text(s) | Cell::Formula(s) => s.clone(),
        Cell::Number(n) => n.to_string(),
        // Days since the end of 1899, as Google Sheets counts them.
        Cell::Date(d) => (*d as f64 / 86_400.0 + 25_569.0).to_string(),
        Cell::Check(ticked) => ticked.to_string(),
        Cell::Empty => String::new(),
    }
}
impl Source for Memory {
    fn kind(&self) -> &'static str {
        "google"
    }
    fn id(&self, input: &str) -> Option<String> {
        input.strip_prefix("mem:").map(str::to_string)
    }
    fn account(&self) -> &str {
        "stor@example.iam.gserviceaccount.com"
    }
    fn read<'a>(&'a self, id: &'a str) -> Fut<'a, Vec<Tab>> {
        Box::pin(async move {
            self.sheets
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .ok_or_else(|| Failure::Unreachable.into())
        })
    }
    fn rows<'a>(
        &'a self,
        id: &'a str,
        tab: i64,
        start: usize,
        count: usize,
    ) -> Fut<'a, Vec<Vec<String>>> {
        Box::pin(async move {
            let sheets = self.sheets.lock().unwrap();
            let tab = sheets
                .get(id)
                .and_then(|tabs| tabs.iter().find(|t| t.id == tab))
                .ok_or(Failure::Unreachable)?;
            Ok(tab.rows.iter().skip(start).take(count).cloned().collect())
        })
    }
    /// The tests share no Drive files with Stor.
    fn file<'a>(&'a self, _id: &'a str) -> Fut<'a, File> {
        Box::pin(async { Err(Failure::Unreachable.into()) })
    }
    fn download<'a>(&'a self, _id: &'a str, _range: Option<&'a str>) -> Fut<'a, Download> {
        Box::pin(async { Err(Failure::Unreachable.into()) })
    }
    fn apply<'a>(&'a self, id: &'a str, changes: &'a [Change]) -> Fut<'a, ()> {
        Box::pin(async move {
            let mut sheets = self.sheets.lock().unwrap();
            let tabs = sheets.get_mut(id).ok_or(Failure::Unreachable)?;
            for change in changes {
                match change {
                    Change::Add { tab, title } => tabs.push(Tab {
                        title: title.clone(),
                        ..Tab::of(*tab, Vec::new())
                    }),
                    Change::Map { tab, merges, .. } => {
                        tabs.iter_mut().find(|t| t.id == *tab).unwrap().merges = merges.clone();
                    }
                    Change::Rename { tab, title } => {
                        tabs.iter_mut().find(|t| t.id == *tab).unwrap().title = title.clone()
                    }
                    Change::Write {
                        tab,
                        row,
                        column,
                        rows,
                    } => {
                        let t = tabs.iter_mut().find(|t| t.id == *tab).unwrap();
                        for (r, cells) in rows.iter().enumerate() {
                            for (c, cell) in cells.iter().enumerate() {
                                write(&mut t.rows, row + r, column + c, render(cell));
                            }
                        }
                    }
                    Change::Append { tab, rows } => {
                        let t = tabs.iter_mut().find(|t| t.id == *tab).unwrap();
                        t.rows
                            .extend(rows.iter().map(|r| r.iter().map(render).collect()));
                    }
                    // Looks, statistics and the store's mark: nothing the tests read.
                    Change::Format { .. } | Change::Stats { .. } | Change::Mark { .. } => {}
                }
            }
            Ok(())
        })
    }
}

// ------------------------------------------------------------------ chains

pub struct Anvil {
    pub id: u64,
    pub chain: String,
    pub url: String,
    pub http: reqwest::Client,
    pub accounts: Vec<String>,
    _process: Process,
}
impl Anvil {
    /// A chain mining a block every second, with 20 funded accounts.
    pub async fn start(id: u64) -> Self {
        let port = free_port();
        let process = Command::new("anvil")
            .args(["--port", &port.to_string(), "--chain-id", &id.to_string()])
            .args(["--block-time", "1", "--accounts", "20"])
            .args(["--mnemonic", BUYER_MNEMONIC])
            .stdout(Stdio::null())
            .spawn()
            .expect("anvil on PATH (Foundry)");
        let mut anvil = Anvil {
            id,
            chain: format!("eip155:{id}"),
            url: format!("http://127.0.0.1:{port}"),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            accounts: Vec::new(),
            _process: Process(process),
        };
        eventually("anvil", 30, || async {
            anvil.try_rpc("eth_chainId", json!([])).await
        })
        .await;
        anvil.accounts = anvil
            .rpc("eth_accounts", json!([]))
            .await
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_ascii_lowercase())
            .collect();
        anvil
    }
    pub fn native(&self) -> String {
        format!("{}/slip44:60", self.chain)
    }
    pub async fn try_rpc(&self, method: &str, params: Value) -> Option<Value> {
        let body: Value = self
            .http
            .post(&self.url)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        assert!(body.get("error").is_none(), "{method}: {body}");
        Some(body["result"].clone())
    }
    pub async fn rpc(&self, method: &str, params: Value) -> Value {
        self.try_rpc(method, params).await.expect("anvil answers")
    }
    /// Sends from an unlocked account and waits until it is mined successfully.
    pub async fn send(&self, from: &str, to: Option<&str>, value: u128, data: &str) -> Value {
        let mut tx =
            json!({"from": from, "value": format!("0x{value:x}"), "data": format!("0x{data}")});
        if let Some(to) = to {
            tx["to"] = json!(to);
        }
        let hash = self.rpc("eth_sendTransaction", json!([tx])).await;
        let receipt = self.receipt(hash.as_str().unwrap()).await;
        assert_eq!(receipt["status"], "0x1", "transaction failed: {receipt}");
        receipt
    }
    /// Submits a token transfer without waiting for it to be mined; returns its hash.
    pub async fn submit_token(&self, token: &str, from: &str, to: &str, amount: u128) -> String {
        let data = format!("0xa9059cbb{}{}", pad(to), word(amount));
        let hash = self
            .rpc(
                "eth_sendTransaction",
                json!([{"from": from, "to": token, "data": data}]),
            )
            .await;
        hash.as_str().unwrap().to_string()
    }
    /// Submits a coin transfer without waiting for it to be mined; returns its hash.
    pub async fn submit_native(&self, from: &str, to: &str, wei: u128) -> String {
        let tx = json!({"from": from, "to": to, "value": format!("0x{wei:x}")});
        let hash = self.rpc("eth_sendTransaction", json!([tx])).await;
        hash.as_str().unwrap().to_string()
    }
    pub async fn receipt(&self, hash: &str) -> Value {
        eventually("receipt", 60, || async {
            let r = self.rpc("eth_getTransactionReceipt", json!([hash])).await;
            (!r.is_null()).then_some(r)
        })
        .await
    }
    pub async fn pay_native(&self, from: &str, to: &str, wei: u128) -> String {
        let r = self.send(from, Some(to), wei, "").await;
        r["transactionHash"].as_str().unwrap().into()
    }
    pub async fn pay_token(&self, token: &str, from: &str, to: &str, amount: u128) -> String {
        let data = format!("a9059cbb{}{}", pad(to), word(amount));
        let r = self.send(from, Some(token), 0, &data).await;
        r["transactionHash"].as_str().unwrap().into()
    }
    /// Calls a contract's function, given as `cast` takes it, from an unlocked account.
    pub async fn call(&self, from: &str, to: &str, wei: u128, function: &[&str]) -> String {
        let output = Command::new("cast")
            .arg("calldata")
            .args(function)
            .output()
            .expect("cast on PATH (Foundry)");
        assert!(output.status.success(), "cast calldata {function:?}");
        let data = String::from_utf8(output.stdout).unwrap();
        let data = data.trim().trim_start_matches("0x");
        let receipt = self.send(from, Some(to), wei, data).await;
        receipt["transactionHash"].as_str().unwrap().into()
    }
    /// Mines this many blocks at once.
    pub async fn mine(&self, blocks: u32) {
        for _ in 0..blocks {
            self.rpc("evm_mine", json!([])).await;
        }
    }
    pub async fn balance(&self, address: &str) -> u128 {
        quantity(&self.rpc("eth_getBalance", json!([address, "latest"])).await)
    }
    pub async fn token_balance(&self, token: &str, address: &str) -> u128 {
        let data = format!("0x70a08231{}", pad(address));
        quantity(
            &self
                .rpc("eth_call", json!([{"to": token, "data": data}, "latest"]))
                .await,
        )
    }
    pub async fn set_balance(&self, address: &str, wei: u128) {
        self.rpc("anvil_setBalance", json!([address, format!("0x{wei:x}")]))
            .await;
    }
    /// Turns block production off (`false`) or back on, one block a second.
    pub async fn mining(&self, on: bool) {
        self.rpc("evm_setIntervalMining", json!([if on { 1 } else { 0 }]))
            .await;
    }
    pub async fn deploy(&self, from: &str, code: &str) -> String {
        let r = self.send(from, None, 0, code).await;
        r["contractAddress"].as_str().unwrap().to_ascii_lowercase()
    }
    /// Payroof's deposit factory, at the address it has on every chain: the salt and the
    /// creation code sent to the deterministic deployment proxy, as `roofer up` does.
    pub async fn deploy_factory(&self) {
        let salt = Command::new("cast")
            .args(["keccak", "payroof.factory.v1"])
            .output()
            .expect("cast on PATH (Foundry)");
        assert!(salt.status.success(), "cast keccak");
        let salt = String::from_utf8(salt.stdout).unwrap();
        let code = include_str!("../../../../payroof/contracts/factory.creation.hex");
        let data = format!(
            "{}{}",
            salt.trim().trim_start_matches("0x"),
            code.trim().trim_start_matches("0x")
        );
        self.send(
            &self.accounts[0],
            Some("0x4e59b44847b379578588920ca78fbf26c0b4956c"),
            0,
            &data,
        )
        .await;
        let code = self
            .rpc(
                "eth_getCode",
                json!([wallet::create2::DEPLOYED_FACTORY, "latest"]),
            )
            .await;
        assert!(
            code.as_str().unwrap().len() > 2,
            "no factory at its address"
        );
    }
    pub async fn block_number(&self) -> u128 {
        quantity(&self.rpc("eth_blockNumber", json!([])).await)
    }
    /// The timestamp of the block a mined transaction is in.
    pub async fn block_time(&self, hash: &str) -> i64 {
        let receipt = self.receipt(hash).await;
        let block = self
            .rpc("eth_getBlockByHash", json!([receipt["blockHash"], false]))
            .await;
        i64::try_from(quantity(&block["timestamp"])).unwrap()
    }
}

pub fn quantity(v: &Value) -> u128 {
    u128::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}
pub fn pad(address: &str) -> String {
    format!(
        "{:0>64}",
        address.trim_start_matches("0x").to_ascii_lowercase()
    )
}
pub fn word(n: u128) -> String {
    format!("{n:064x}")
}

// ------------------------------------------------------------------ tokens

/// An ERC-20 on one chain.
#[derive(Clone, Debug)]
pub struct Token {
    pub symbol: &'static str,
    pub decimals: u32,
    pub address: String,
    pub asset: String,
}
impl Token {
    /// `amount` whole tokens written as a decimal ("1.5"), in the smallest unit.
    pub fn units(&self, amount: &str) -> u128 {
        units(amount, self.decimals)
    }
}
pub fn units(amount: &str, decimals: u32) -> u128 {
    let (whole, fraction) = amount.split_once('.').unwrap_or((amount, ""));
    assert!(fraction.len() <= decimals as usize, "{amount} too precise");
    format!("{whole}{fraction:0<width$}", width = decimals as usize)
        .parse()
        .unwrap()
}

#[derive(Clone, Copy)]
pub enum Kind {
    /// EIP-2612 permit and EIP-3009 transferWithAuthorization, like USDC.
    Authorizing,
    /// EIP-2612 permit only.
    Permitting,
    /// Neither.
    Plain,
    /// Like Tether's USDT on Ethereum: no return values.
    Tether,
    /// Its deployer may freeze addresses and charge for transfers.
    Issuer,
}

/// Creation code of each test token contract, compiled with `solc`.
pub struct Contracts {
    token: String,
    tether: String,
    issuer: String,
    batch: String,
}
impl Contracts {
    pub fn compile() -> Self {
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/Tokens.sol");
        let out = Command::new("solc")
            .args([
                "--evm-version",
                "cancun",
                "--optimize",
                "--combined-json",
                "bin",
                source,
            ])
            .output()
            .expect("solc on PATH");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let json: Value = serde_json::from_slice(&out.stdout).unwrap();
        let bin = |name: &str| {
            json["contracts"]
                .as_object()
                .unwrap()
                .iter()
                .find(|(k, _)| k.ends_with(&format!(":{name}")))
                .map(|(_, v)| v["bin"].as_str().unwrap().to_string())
                .unwrap()
        };
        Contracts {
            token: bin("Token"),
            tether: bin("TetherToken"),
            issuer: bin("IssuerToken"),
            batch: bin("Batch"),
        }
    }
    /// Deploys the contract that pays many addresses at once.
    pub async fn deploy_batch(&self, anvil: &Anvil, from: &str) -> String {
        anvil.deploy(from, &self.batch).await
    }
    /// Deploys a token, its whole supply to `from`.
    pub async fn deploy(
        &self,
        anvil: &Anvil,
        from: &str,
        symbol: &'static str,
        decimals: u32,
        kind: Kind,
    ) -> Token {
        let supply = 10u128.pow(12) * 10u128.pow(decimals);
        let name = format!("Test {symbol}");
        let code = match kind {
            Kind::Tether | Kind::Issuer => format!(
                "{}{}",
                if matches!(kind, Kind::Tether) {
                    &self.tether
                } else {
                    &self.issuer
                },
                abi(&[
                    Arg::Str(&name),
                    Arg::Str(symbol),
                    Arg::Uint(decimals.into()),
                    Arg::Uint(supply)
                ])
            ),
            _ => format!(
                "{}{}",
                self.token,
                abi(&[
                    Arg::Str(&name),
                    Arg::Str(symbol),
                    Arg::Uint(decimals.into()),
                    Arg::Uint(supply),
                    Arg::Bool(matches!(kind, Kind::Authorizing | Kind::Permitting)),
                    Arg::Bool(matches!(kind, Kind::Authorizing)),
                ])
            ),
        };
        let address = anvil.deploy(from, &code).await;
        Token {
            symbol,
            decimals,
            asset: format!("{}/erc20:{address}", anvil.chain),
            address,
        }
    }
}

pub enum Arg<'a> {
    Str(&'a str),
    Uint(u128),
    Bool(bool),
}
/// ABI-encodes constructor arguments (hex, no `0x`).
pub fn abi(args: &[Arg]) -> String {
    let mut head = String::new();
    let mut tail = String::new();
    let head_size = 32 * args.len();
    for arg in args {
        match arg {
            Arg::Uint(n) => head += &word(*n),
            Arg::Bool(b) => head += &word(u128::from(*b)),
            Arg::Str(s) => {
                head += &word((head_size + tail.len() / 2) as u128);
                tail += &word(s.len() as u128);
                let mut bytes = hex(s.as_bytes());
                while !bytes.len().is_multiple_of(64) {
                    bytes.push('0');
                }
                tail += &bytes;
            }
        }
    }
    head + &tail
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------------ Payroof

/// What one Payroof chain watches.
#[derive(Clone)]
pub struct Watch<'a> {
    pub anvil: &'a Anvil,
    pub name: &'a str,
    pub tokens: Vec<&'a Token>,
    /// The smallest confirmed transfer that keeps an address for good: of the coin and,
    /// in each token's smallest unit, of the tokens.
    pub retain_native: u128,
    pub retain_token: u128,
}
impl<'a> Watch<'a> {
    pub fn new(anvil: &'a Anvil, name: &'a str, tokens: Vec<&'a Token>) -> Self {
        Self {
            anvil,
            name,
            tokens,
            retain_native: 1_000_000_000,
            retain_token: 1,
        }
    }
    /// The network and assets as the Wallet is told of them.
    pub fn network(&self) -> Network {
        let mut assets = vec![self.anvil.native()];
        assets.extend(self.tokens.iter().map(|t| t.asset.clone()));
        Network {
            chain: self.anvil.chain.clone(),
            endpoint: self.anvil.url.clone(),
            assets,
        }
    }
}

/// The real `payroof` binary: the same database and address across restarts.
pub struct Payroof {
    pub origin: String,
    pub database: std::path::PathBuf,
    config: std::path::PathBuf,
    binary: String,
    port: u16,
    fee_bps: u16,
    process: Option<Process>,
}

/// Who is paid the fee of deposit contracts.
pub const FEE_RECIPIENT: &str = "0x00000000000000000000000000000000000000fe";

impl Payroof {
    /// Starts it, watching each chain's coin and the given tokens and offering deposit
    /// contracts (at `fee_bps`) on every chain: the factory must be deployed.
    pub async fn start(chains: &[Watch<'_>], dir: &std::path::Path, fee_bps: u16) -> Payroof {
        let binary = std::env::var("PAYROOF_BIN").unwrap_or_else(|_| {
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../payroof/target/release/payroof"
            )
            .into()
        });
        assert!(
            std::path::Path::new(&binary).is_file(),
            "{binary} missing: build Payroof (cargo build --release in payroof) or set PAYROOF_BIN"
        );
        let port = free_port();
        let mut payroof = Payroof {
            origin: format!("http://127.0.0.1:{port}"),
            database: dir.join("payroof.sqlite"),
            config: dir.join("payroof.toml"),
            binary,
            port,
            fee_bps,
            process: None,
        };
        payroof.configure(chains);
        payroof.resume().await;
        payroof
    }

    /// Writes the configuration the next start reads.
    fn configure(&self, chains: &[Watch<'_>]) {
        let (port, origin) = (self.port, &self.origin);
        let mut config = format!(
            "bind = \"127.0.0.1:{port}\"\norigin = \"{origin}\"\ndatabase = \"sqlite://{}\"\ndevelopment = true\n",
            self.database.display()
        );
        for watch in chains {
            config += &format!(
                "[[chains]]\nid = \"{}\"\nname = \"{}\"\nrpc = \"{}\"\nconfirmations = 2\nstart_height = 0\ncreate2_factory = \"{}\"\n",
                watch.anvil.chain,
                watch.name,
                watch.anvil.url,
                wallet::create2::DEPLOYED_FACTORY
            );
            config += &format!(
                "[[chains.assets]]\nid = \"{}\"\nkind = \"native\"\nsymbol = \"ETH\"\ndecimals = 18\nretain_minimum = \"{}\"\n",
                watch.anvil.native(),
                watch.retain_native
            );
            for token in &watch.tokens {
                config += &format!(
                    "[[chains.assets]]\nid = \"{}\"\nkind = \"erc20\"\nsymbol = \"{}\"\ndecimals = {}\nretain_minimum = \"{}\"\n",
                    token.asset, token.symbol, token.decimals, watch.retain_token
                );
            }
        }
        if self.fee_bps > 0 {
            config += &format!(
                "[create2]\nfee_recipient = \"{FEE_RECIPIENT}\"\ndefault_fee_bps = {}\n",
                self.fee_bps
            );
        }
        // Every request of a test comes from one client: far above what it makes.
        config += "[limits]\n";
        for limit in [
            "project_per_minute",
            "pairing_per_minute",
            "recovery_per_minute",
            "challenge_per_minute",
            "public_per_day",
            "mutations_per_minute",
            "reads_per_minute",
            "allocations_per_minute",
            "address_reads_per_minute",
        ] {
            config += &format!("{limit} = 10000\n");
        }
        std::fs::write(&self.config, config).unwrap();
    }

    /// Kills the server, as a crash would.
    pub fn stop(&mut self) {
        self.process = None;
    }

    /// Starts a stopped server on its database, address and configuration.
    pub async fn resume(&mut self) {
        assert!(self.process.is_none(), "Payroof is running");
        let log = std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.config.with_extension("log"))
            .unwrap();
        let key = |byte: &str| byte.repeat(32);
        let process = Command::new(&self.binary)
            .arg(&self.config)
            .env("PAYROOF_MASTER_KEY", key("01"))
            .env("PAYROOF_CURSOR_KEY", key("02"))
            .env("PAYROOF_ALTCHA_KEY", key("03"))
            .env("RUST_LOG", "info")
            .stdout(log)
            .spawn()
            .expect("start payroof");
        self.process = Some(Process(process));
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("{}/readyz", self.origin);
        eventually("Payroof readiness", 60, || async {
            let r = http.get(&url).send().await.ok()?;
            r.status().is_success().then_some(())
        })
        .await;
    }

    /// Restarts with other chains, as an operator who adds one does.
    pub async fn reconfigure(&mut self, chains: &[Watch<'_>]) {
        self.stop();
        self.configure(chains);
        self.resume().await;
    }
}

// ------------------------------------------------------------------ Stor

pub const STOR_MASTER: [u8; 32] = [9; 32];

/// Stor in this process, with the in-memory sheets as its only source. Customers are
/// told apart by the client IP a trusted proxy (loopback) forwards.
pub async fn stor(payroof: &str) -> (String, stortop::App, Arc<Memory>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = format!("http://127.0.0.1:{port}");
    // No inclusion grace: a test ends a payment window by moving it into the past.
    let config: stortop::config::Config = toml::from_str(&format!(
        r#"bind = "127.0.0.1:{port}"
origin = "{origin}"
store_suffix = "stor.localhost:{port}"
database = "sqlite::memory:"
payroof_origins = ["{payroof}"]
development = true
inclusion_grace_minutes = 0
trusted_proxies = ["127.0.0.1/32"]
"#
    ))
    .unwrap();
    let memory = Arc::new(Memory::default());
    memory
        .sheets
        .lock()
        .unwrap()
        .insert(SHEET.into(), Vec::new());
    let app = stortop::State::new(
        config,
        stortop::db::connect("sqlite::memory:").await.unwrap(),
        Zeroizing::new(STOR_MASTER),
        Zeroizing::new("system-test-altcha".into()),
        reqwest::Client::builder().no_proxy().build().unwrap(),
        None,
        vec![memory.clone()],
    );
    stortop::workers::start(app.clone());
    stortop::workers::start_sync(app.clone());
    let router = stortop::http::router(app.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    (origin, app, memory)
}

/// Ends an order's payment window at `at` (instead of waiting an hour); Stor's worker then
/// looks at the order again just after it.
pub async fn end_window(app: &stortop::App, order: &str, at: i64) {
    sqlx::query("UPDATE orders SET expires_at=?,due_at=? WHERE id=?")
        .bind(at)
        .bind(at + 1)
        .bind(order)
        .execute(&app.db)
        .await
        .unwrap();
}

/// A response that may be an error, for requests a test expects to be refused.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}
impl Reply {
    pub fn ok(self) -> Value {
        assert!(
            (200..300).contains(&self.status),
            "{} {}",
            self.status,
            self.body
        );
        self.body
    }
    pub fn error(&self) -> &str {
        self.body["error"].as_str().unwrap_or_default()
    }
}

/// A customer's browser on one storefront: its host, Origin, cookie and client IP.
pub struct Customer {
    pub http: reqwest::Client,
    pub origin: String,
    pub cookie: String,
    pub ip: String,
}
impl Customer {
    pub async fn visit(storefront: &str, ip: &str) -> (Self, Value) {
        let http = storefront_client(storefront);
        let catalog = http
            .get(format!("{storefront}/v1/catalog"))
            .header("x-forwarded-for", ip)
            .send()
            .await
            .unwrap();
        assert!(
            catalog.status().is_success(),
            "catalog {}",
            catalog.status()
        );
        let cookie = catalog.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        assert!(cookie.starts_with("stor_customer="), "{cookie}");
        let catalog = catalog.json().await.unwrap();
        let customer = Customer {
            http,
            origin: storefront.into(),
            cookie,
            ip: ip.into(),
        };
        (customer, catalog)
    }
    pub async fn request(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Reply {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.origin))
            .header("cookie", &self.cookie)
            .header("origin", &self.origin)
            .header("x-forwarded-for", &self.ip);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        Reply { status, body }
    }
    pub async fn catalog(&self) -> Value {
        self.request(reqwest::Method::GET, "/v1/catalog", None)
            .await
            .ok()
    }
    pub async fn cart(&self) -> Reply {
        self.request(reqwest::Method::GET, "/v1/cart", None).await
    }
    pub async fn add(&self, sku: &str, quantity: u32) -> Reply {
        self.request(
            reqwest::Method::PUT,
            &format!("/v1/cart/{sku}"),
            Some(json!({"quantity": quantity})),
        )
        .await
    }
    pub async fn remove(&self, sku: &str) -> Reply {
        self.request(reqwest::Method::DELETE, &format!("/v1/cart/{sku}"), None)
            .await
    }
    /// A solved proof of work, then the checkout of these lines in this asset.
    pub async fn checkout(&self, asset: &str, skus: &[&str]) -> Reply {
        let proof = self.proof().await;
        self.checkout_with(proof, asset, skus).await
    }
    pub async fn checkout_with(&self, proof: Value, asset: &str, skus: &[&str]) -> Reply {
        self.request(
            reqwest::Method::POST,
            "/v1/checkout",
            Some(json!({"asset": asset, "skus": skus, "altcha": proof})),
        )
        .await
    }
    /// A solved checkout proof of work, so racing checkouts can be sent at once.
    pub async fn proof(&self) -> Value {
        let challenge: altcha::Challenge = self
            .http
            .get(format!("{}/v1/altcha?purpose=checkout", self.origin))
            .header("cookie", &self.cookie)
            .header("x-forwarded-for", &self.ip)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let solution = tokio::task::spawn_blocking(move || {
            let solution = altcha::solve_challenge(altcha::SolveChallengeOptions::new(&challenge))
                .unwrap()
                .expect("checkout proof");
            (challenge, solution)
        })
        .await
        .unwrap();
        json!({"challenge": solution.0, "solution": solution.1})
    }
    pub async fn order(&self, id: &str) -> Value {
        self.request(reqwest::Method::GET, &format!("/v1/orders/{id}"), None)
            .await
            .ok()
    }
    /// Polls once a second, as the storefront page does (well within the limits).
    pub async fn wait_status(&self, id: &str, status: &str, seconds: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            let order = self.order(id).await;
            if order["status"] == status {
                return order;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for order {id} {status}: {order}"
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

/// A client that dials a storefront's host (`<store>.stor.localhost:<port>`) on
/// loopback, so requests carry the storefront's own Host, as a browser's would.
pub fn storefront_client(storefront: &str) -> reqwest::Client {
    let url = reqwest::Url::parse(storefront).unwrap();
    let host = url.host_str().unwrap().to_string();
    let port = url.port().unwrap();
    reqwest::Client::builder()
        .no_proxy()
        .resolve(&host, SocketAddr::from(([127, 0, 0, 1], port)))
        .build()
        .unwrap()
}

// ------------------------------------------------------------------ the merchant

/// A network the Wallet reads, with the assets it watches there.
#[derive(Clone, serde::Serialize)]
pub struct Network {
    pub chain: String,
    pub endpoint: String,
    pub assets: Vec<String>,
}

/// Keeps `projects.json` as a host would.
#[derive(Default)]
pub struct Accounts {
    stored: Mutex<Vec<String>>,
}
impl wallet::ffi::AccountStore for Accounts {
    fn record(&self, public_json: String) -> bool {
        self.stored.lock().unwrap().push(public_json);
        true
    }
}

/// A Wallet restored from the merchant's words, with account 0 and nothing else.
/// Blocking: use it inside [`blocking`].
pub fn restored_wallet() -> Arc<Wallet> {
    // SAFETY: set before the Wallet core reads the environment, by every test alike.
    unsafe { std::env::set_var("PAYROOF_WALLET_LOCAL_DEVELOPMENT", "1") };
    assert!(wallet::ffi::local_development_enabled());
    let wallet = Wallet::create(MERCHANT_MNEMONIC.into(), PIN.into()).expect("wallet");
    wallet.unlock(PIN.into()).expect("unlock");
    assert_eq!(wallet.add_project("Main".into(), Some(0)).unwrap(), 0);
    wallet
}

pub fn parse(text: &str) -> Value {
    serde_json::from_str(text).expect("json")
}

/// Connects account 0 to the project `shop` on `origin`. Blocking.
pub fn connect_project(wallet: &Wallet, origin: &str, mode: &str, chains: &[Network]) -> Value {
    connect_account(wallet, 0, origin, mode, chains)
}

/// Connects the account `slot` to its project `shop` on `origin`. Blocking.
pub fn connect_account(
    wallet: &Wallet,
    slot: u32,
    origin: &str,
    mode: &str,
    chains: &[Network],
) -> Value {
    let request = json!({"origin": origin, "name": PROJECT, "slot": slot, "mode": mode,
                         "chains": chains});
    let answer = parse(
        &wallet
            .connect_project(request.to_string(), Arc::new(Accounts::default()))
            .expect("connect"),
    );
    assert_eq!(answer["outcome"], "connected", "{answer}");
    answer
}

/// A wallet with its connected project, as a host drives it. Every method blocks: use them
/// inside [`blocking`].
#[derive(Clone)]
pub struct Books {
    pub wallet: Arc<Wallet>,
    pub origin: String,
    pub id: String,
    pub chains: Vec<Network>,
}
impl Books {
    /// Reads the paid addresses to their end; returns the project's summary.
    pub fn sync(&self) -> Value {
        loop {
            let page = parse(
                &self
                    .wallet
                    .project_sync(self.origin.clone(), self.id.clone())
                    .expect("sync"),
            );
            if page["more"] != true {
                assert_eq!(page["project"]["blocked"], Value::Null, "{page}");
                return page["project"].clone();
            }
        }
    }

    /// Reads balances from the chains: of the `known` addresses, or of `all` ever issued.
    pub fn check(&self, kind: &str) -> Value {
        let chains: Vec<Value> = self
            .chains
            .iter()
            .map(|n| json!({"chain": n.chain, "assets": n.assets}))
            .collect();
        let request = json!({"kind": kind, "chains": chains});
        self.wallet
            .check_start(self.origin.clone(), self.id.clone(), request.to_string())
            .expect("check_start");
        let endpoints: Value = self
            .chains
            .iter()
            .map(|n| (n.chain.clone(), json!(n.endpoint)))
            .collect::<serde_json::Map<_, _>>()
            .into();
        for _ in 0..200 {
            let progress = parse(
                &self
                    .wallet
                    .check_step(
                        self.origin.clone(),
                        self.id.clone(),
                        kind.into(),
                        endpoints.to_string(),
                    )
                    .expect("check_step"),
            );
            assert_eq!(progress["errors"], json!([]), "{progress}");
            if progress["finished"] == true {
                return progress;
            }
        }
        panic!("the check did not finish");
    }

    /// The non-zero cached totals, by asset ID; every one complete.
    pub fn totals(&self) -> std::collections::BTreeMap<String, u128> {
        let totals = parse(
            &self
                .wallet
                .project_balances(self.origin.clone(), self.id.clone())
                .expect("balances"),
        );
        totals
            .as_array()
            .unwrap()
            .iter()
            .inspect(|t| assert_eq!(t["missing"], false, "{totals}"))
            .filter(|t| t["total"] != "0")
            .map(|t| {
                (
                    t["asset"].as_str().unwrap().to_string(),
                    t["total"].as_str().unwrap().parse().unwrap(),
                )
            })
            .collect()
    }
}

/// The merchant's Wallet: account 0 connected to the Payroof project, and its store.
pub struct Merchant {
    pub books: Books,
    /// The account's first address: its Receive address, and for deposit contracts the
    /// merchant that collects them.
    pub receive: String,
    pub storefront: String,
    pub store: stortop::stores::StoreId,
}
impl Merchant {
    /// Wallet → Payroof project (`mode`: `bip32` or `create2`) → Stor store (`shop`), then
    /// the first sync with these USD rates on the Tokens tab and `catalog` (else the sample
    /// products Stor wrote).
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        payroof: &str,
        stor: &str,
        app: &stortop::App,
        memory: &Memory,
        chains: Vec<Network>,
        mode: &'static str,
        rates: &[(&str, &str)],
        catalog: Option<Vec<Vec<String>>>,
    ) -> Merchant {
        let (p, s, n) = (payroof.to_string(), stor.to_string(), chains.clone());
        let (wallet, id, created, receive) = blocking(move || {
            let wallet = restored_wallet();
            // As the app does for a new account: its first Receive address.
            let receive = parse(&wallet.address(0, Some(0)).unwrap());
            let connected = connect_project(&wallet, &p, mode, &n);
            assert_eq!(connected["recovered"], false, "{connected}");
            let id = connected["project"]["id"].as_str().unwrap().to_string();
            let created = parse(
                &wallet
                    .create_store(p, id.clone(), s, "shop".into(), format!("mem:{SHEET}"))
                    .expect("create store"),
            );
            (wallet, id, created, receive)
        })
        .await;
        let storefront = created["url"].as_str().unwrap().to_string();
        let store: String = sqlx::query_scalar("SELECT id FROM stores WHERE slug='shop'")
            .fetch_one(&app.db)
            .await
            .unwrap();
        for (asset, rate) in rates {
            memory.set_rate(asset, rate);
        }
        if let Some(catalog) = catalog {
            memory.replace_rows("Products", catalog);
            // Stor's sample posts name its sample products.
            memory.replace_rows("Posts", Vec::new());
        }
        let merchant = Merchant {
            books: Books {
                wallet,
                origin: payroof.into(),
                id,
                chains,
            },
            receive: receive["address"].as_str().unwrap().to_ascii_lowercase(),
            storefront,
            store: stortop::stores::StoreId(store),
        };
        merchant.sync_store(app).await;
        merchant
    }
    pub async fn sync_store(&self, app: &stortop::App) {
        stortop::source::sync(app, &self.store).await.expect("sync");
    }
}

/// A row of the Products tab: goods with a delivery of `code-<sku>`. Each order gets an
/// address of its own.
pub fn product(sku: &str, price: &str, stock: u32) -> Vec<String> {
    let role = &stortop::source::sheet::PRODUCTS;
    let mut row = vec![String::new(); role.columns.len()];
    for (column, value) in [
        ("SKU", sku.to_string()),
        ("Show", "true".into()),
        ("Title", format!("The {sku}")),
        ("Type", "goods".into()),
        ("Price", price.into()),
        ("Stock", stock.to_string()),
        ("Description", format!("A test {sku}")),
        ("Delivery", format!("code-{sku}")),
        ("Address", "order".into()),
    ] {
        row[role.place(column)] = value;
    }
    row
}

/// A Stor webhook as Payroof would sign it, for the tests that forge or replay one.
pub struct Hook {
    pub url: String,
    pub secret: [u8; 32],
    pub project_id: String,
}
impl Hook {
    pub async fn of(app: &stortop::App, stor: &str, store: &stortop::stores::StoreId) -> Hook {
        use sqlx::Row;
        let r = sqlx::query(
            "SELECT id,hook_id,project_id,webhook_ciphertext FROM connections
             WHERE store_id=? AND status='active'",
        )
        .bind(&store.0)
        .fetch_one(&app.db)
        .await
        .unwrap();
        let connection: String = r.get("id");
        let secret = stortop::crypto::open(
            &STOR_MASTER,
            stortop::payroof::client::aad(store, &connection, "webhook").as_bytes(),
            r.get("webhook_ciphertext"),
        )
        .unwrap();
        let secret = stortop::payroof::signature::decode_webhook_secret(
            std::str::from_utf8(&secret).unwrap(),
        )
        .unwrap();
        Hook {
            url: format!("{stor}/v1/webhooks/{}", r.get::<String, _>("hook_id")),
            secret,
            project_id: r.get("project_id"),
        }
    }
    /// Posts `body` with Payroof's headers; `timestamp` defaults to now.
    pub async fn post(
        &self,
        id: &str,
        body: &str,
        timestamp: Option<i64>,
        signature: Option<String>,
    ) -> u16 {
        let timestamp = timestamp.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
        });
        let signature = signature.unwrap_or_else(|| {
            stortop::payroof::signature::sign_webhook(&self.secret, timestamp, body.as_bytes())
        });
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(&self.url)
            .header("content-type", "application/json")
            .header("payroof-id", id)
            .header("payroof-timestamp", timestamp.to_string())
            .header("payroof-signature", signature)
            .body(body.to_string())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }
}

// ------------------------------------------------------------------ sending

/// Remembers every state the Wallet core asks the host to keep for a send in progress.
#[derive(Default)]
pub struct Journal {
    pub states: Mutex<Vec<String>>,
}
impl wallet::ffi::SendJournal for Journal {
    fn record(&self, state_json: String) -> bool {
        self.states.lock().unwrap().push(state_json);
        true
    }
}

/// Confirms the reviewed plan and calls `send_round` until the run is finished. Blocking:
/// use it inside [`blocking`]. Returns the last progress.
pub fn run_send(wallet: &Wallet, journal: Arc<Journal>) -> Value {
    wallet.send_confirm(true).expect("confirm");
    for _ in 0..600 {
        let progress: Value =
            serde_json::from_str(&wallet.send_round(journal.clone()).expect("send_round")).unwrap();
        if progress["finished"] == true {
            return progress;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("the send did not finish");
}
