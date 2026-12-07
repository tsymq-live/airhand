use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use tracing::{debug, warn};

use super::HttpState;

const DEFAULT_GITHUB_REPO: &str = "tsymq-live/airhand";
const CACHE_OK_TTL: Duration = Duration::from_secs(15 * 60);
const CACHE_ERR_TTL: Duration = Duration::from_secs(2 * 60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_ASSETS: usize = 50;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseAsset {
    pub name: String,
    pub size: u64,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LatestReleaseResponse {
    pub repo: String,
    pub tag_name: Option<String>,
    pub name: Option<String>,
    pub published_at: Option<String>,
    pub release_url: String,
    pub fallback_url: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone)]
pub struct CachedRelease {
    pub fetched_at: Instant,
    pub ok: bool,
    pub payload: LatestReleaseResponse,
}

pub fn configured_repo() -> Option<String> {
    match std::env::var("AIRHAND_GITHUB_REPO") {
        Ok(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Some(DEFAULT_GITHUB_REPO.to_string())
            } else if matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "off" | "disabled" | "none"
            ) {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Err(_) => Some(DEFAULT_GITHUB_REPO.to_string()),
    }
}

pub fn fallback_release(repo: &str) -> LatestReleaseResponse {
    let fallback_url = format!("https://github.com/{repo}/releases");
    LatestReleaseResponse {
        repo: repo.to_string(),
        tag_name: None,
        name: None,
        published_at: None,
        release_url: fallback_url.clone(),
        fallback_url,
        assets: Vec::new(),
    }
}

pub fn parse_github_release(repo: &str, body: &serde_json::Value) -> Option<LatestReleaseResponse> {
    let tag_name = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)?;
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let published_at = body
        .get("published_at")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let fallback_url = format!("https://github.com/{repo}/releases");
    let release_url = body
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.starts_with("https://"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("{fallback_url}/tag/{tag_name}"));

    let mut assets = Vec::new();
    if let Some(arr) = body.get("assets").and_then(|v| v.as_array()) {
        for item in arr {
            if assets.len() >= MAX_ASSETS {
                break;
            }
            let Some(name) = item
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(download_url) = item
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| s.starts_with("https://"))
            else {
                continue;
            };
            let size = item.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
            assets.push(ReleaseAsset {
                name: name.to_string(),
                size,
                download_url: download_url.to_string(),
            });
        }
    }

    Some(LatestReleaseResponse {
        repo: repo.to_string(),
        tag_name: Some(tag_name),
        name,
        published_at,
        release_url,
        fallback_url,
        assets,
    })
}

async fn fetch_github_release(client: &reqwest::Client, repo: &str) -> Option<LatestReleaseResponse> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = match client
        .get(&url)
        .header("accept", "application/vnd.github+json")
        .timeout(FETCH_TIMEOUT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            debug!("failed to fetch latest release from {url}: {e}");
            return None;
        }
    };
    if !resp.status().is_success() {
        debug!("GitHub releases API returned status {} for {url}", resp.status());
        return None;
    }
    let body: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            warn!("failed to decode GitHub releases JSON from {url}: {e}");
            return None;
        }
    };
    parse_github_release(repo, &body)
}

pub async fn latest(State(state): State<HttpState>) -> Json<LatestReleaseResponse> {
    let Some(repo) = configured_repo() else {
        return Json(fallback_release(DEFAULT_GITHUB_REPO));
    };

    {
        let guard = state.release_cache.read().await;
        if let Some(cached) = guard.as_ref()
            && cached.payload.repo == repo
        {
            let ttl = if cached.ok { CACHE_OK_TTL } else { CACHE_ERR_TTL };
            if cached.fetched_at.elapsed() < ttl {
                return Json(cached.payload.clone());
            }
        }
    }

    let _refresh_guard = state.release_refresh_lock.lock().await;
    {
        let guard = state.release_cache.read().await;
        if let Some(cached) = guard.as_ref()
            && cached.payload.repo == repo
        {
            let ttl = if cached.ok { CACHE_OK_TTL } else { CACHE_ERR_TTL };
            if cached.fetched_at.elapsed() < ttl {
                return Json(cached.payload.clone());
            }
        }
    }

    let fetched = fetch_github_release(&state.http_client, &repo).await;
    let ok = fetched.is_some();
    let payload = fetched.unwrap_or_else(|| fallback_release(&repo));

    {
        let mut guard = state.release_cache.write().await;
        *guard = Some(CachedRelease {
            fetched_at: Instant::now(),
            ok,
            payload: payload.clone(),
        });
    }

    Json(payload)
}
