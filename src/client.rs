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
fn shared_client(
    timeout: std::time::Duration,
) -> anyhow::Result<&'static reqwest::blocking::Client> {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    // One pooled client per process instead of a fresh one per call.
    // First caller wins the timeout; later overrides are ignored.
    if let Some(c) = CLIENT.get() {
        return Ok(c);
    }
    let built = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()?;
    Ok(CLIENT.get_or_init(|| built))
}

// Parse the response body as JSON; on failure include the first 200 chars of
// the raw body so non-JSON responses (HTML error pages, proxies) aren't swallowed.
#[cfg(feature = "client")]
fn parse_body(resp: reqwest::blocking::Response) -> Result<Value> {
    let text = resp.text()?;
    serde_json::from_str(&text).map_err(|e| {
        let preview: String = text.chars().take(200).collect();
        anyhow!(
            "invalid JSON response: {} (body starts with: {:?})",
            e,
            preview
        )
    })
}

#[cfg(feature = "client")]
pub fn call(
    url: &Option<String>,
    token: &Option<String>,
    tool: &str,
    args: Value,
) -> Result<Value> {
    let (url, token) = resolve(url, token)?;
    let client = shared_client(std::time::Duration::from_secs(300))?;
    let resp = client
        .post(format!("{}/tool/{}", url, tool))
        .bearer_auth(&token)
        .json(&args)
        .send()?;
    let status = resp.status();
    if !status.is_success() {
        anyhow::bail!("HTTP {}: {}", status, parse_body(resp)?);
    }
    parse_body(resp)
}

#[cfg(feature = "client")]
pub fn list(url: &Option<String>, token: &Option<String>) -> Result<Value> {
    let (url, token) = resolve(url, token)?;
    let client = shared_client(std::time::Duration::from_secs(30))?;
    let resp = client
        .get(format!("{}/health", url))
        .bearer_auth(&token)
        .send()?;
    let status = resp.status();
    if !status.is_success() {
        anyhow::bail!("HTTP {}: {}", status, parse_body(resp)?);
    }
    parse_body(resp)
}

#[cfg(not(feature = "client"))]
pub fn call(
    url: &Option<String>,
    token: &Option<String>,
    tool: &str,
    args: Value,
) -> Result<Value> {
    let _ = (url, token, tool, args);
    Err(anyhow!("built without the client feature; use curl: curl -X POST \"$TETHER_URL/tool/{}\" -H \"Authorization: Bearer $TETHER_TOKEN\" -d '<json>'", tool))
}

#[cfg(not(feature = "client"))]
pub fn list(url: &Option<String>, token: &Option<String>) -> Result<Value> {
    let _ = (url, token);
    Err(anyhow!("built without the client feature; use curl: curl \"$TETHER_URL/health\" -H \"Authorization: Bearer $TETHER_TOKEN\""))
}
