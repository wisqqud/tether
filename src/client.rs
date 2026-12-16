// CLI client: calls a running bridge over HTTP. Works from any machine the
// agent has shell on; falls back to plain curl instructions when the `client`
// feature is disabled.

use anyhow::{anyhow, Result};
use serde_json::Value;

fn resolve(url: &Option<String>, token: &Option<String>) -> Result<(String, String)> {
    let url = url
        .clone()
        .or_else(|| std::env::var("TETHER_URL").ok())
        .ok_or_else(|| anyhow!("no URL: pass --url or set TETHER_URL"))?;
    let token = token
        .clone()
        .or_else(|| std::env::var("TETHER_TOKEN").ok())
        .ok_or_else(|| anyhow!("no token: pass --token or set TETHER_TOKEN"))?;
    Ok((url.trim_end_matches('/').to_string(), token))
}

#[cfg(feature = "client")]
pub fn call(url: &Option<String>, token: &Option<String>, tool: &str, args: Value) -> Result<Value> {
    let (url, token) = resolve(url, token)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()?;
    let resp = client
        .post(format!("{}/tool/{}", url, tool))
        .bearer_auth(&token)
        .json(&args)
        .send()?;
    let status = resp.status();
    let body: Value = resp.json().unwrap_or(Value::Null);
    if !status.is_success() {
        anyhow::bail!("HTTP {}: {}", status, body);
    }
    Ok(body)
}

#[cfg(feature = "client")]
pub fn list(url: &Option<String>, token: &Option<String>) -> Result<Value> {
    let (url, token) = resolve(url, token)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let resp = client
        .get(format!("{}/health", url))
        .bearer_auth(&token)
        .send()?;
    let status = resp.status();
    let body: Value = resp.json().unwrap_or(Value::Null);
    if !status.is_success() {
        anyhow::bail!("HTTP {}: {}", status, body);
    }
    Ok(body)
}

#[cfg(not(feature = "client"))]
pub fn call(url: &Option<String>, token: &Option<String>, tool: &str, args: Value) -> Result<Value> {
    let _ = (url, token, tool, args);
    Err(anyhow!("built without the client feature; use curl: curl -X POST \"$TETHER_URL/tool/{}\" -H \"Authorization: Bearer $TETHER_TOKEN\" -d '<json>'", tool))
}

#[cfg(not(feature = "client"))]
pub fn list(url: &Option<String>, token: &Option<String>) -> Result<Value> {
    let _ = (url, token);
    Err(anyhow!("built without the client feature; use curl: curl \"$TETHER_URL/health\" -H \"Authorization: Bearer $TETHER_TOKEN\""))
}
