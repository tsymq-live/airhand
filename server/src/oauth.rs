//! 第三方 OAuth2 登录（Google / GitHub / 微信开放平台网站应用扫码 `qrconnect`）。

use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::settings::{OAuthProviderConfig, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthProvider {
    Google,
    Github,
    Wechat,
}

impl OAuthProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            OAuthProvider::Google => "google",
            OAuthProvider::Github => "github",
            OAuthProvider::Wechat => "wechat",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "google" => Some(OAuthProvider::Google),
            "github" => Some(OAuthProvider::Github),
            "wechat" => Some(OAuthProvider::Wechat),
            _ => None,
        }
    }

    pub fn config<'a>(self, s: &'a Settings) -> &'a OAuthProviderConfig {
        match self {
            OAuthProvider::Google => &s.oauth_google,
            OAuthProvider::Github => &s.oauth_github,
            OAuthProvider::Wechat => &s.oauth_wechat,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OAuthProfile {
    pub provider: OAuthProvider,
    pub provider_uid: String,
    pub username: String,
    pub email: String,
    pub avatar_url: String,
}

pub fn build_http_client() -> Result<Client> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder()
        .use_rustls_tls()
        .timeout(Duration::from_secs(15))
        .user_agent("airhand-server/0.4.1")
        .build()
        .context("failed to initialize OAuth HTTP client")
}

/// 生成第三方授权跳转 URL。
pub fn authorization_url(
    provider: OAuthProvider,
    cfg: &OAuthProviderConfig,
    redirect_uri: &str,
    state: &str,
) -> Result<String> {
    anyhow::ensure!(
        cfg.is_configured(),
        "{} OAuth is not enabled or missing credentials",
        provider.as_str()
    );
    match provider {
        OAuthProvider::Google => {
            let mut u = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
            u.query_pairs_mut()
                .append_pair("client_id", &cfg.client_id)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("response_type", "code")
                .append_pair("scope", "openid email profile")
                .append_pair("state", state);
            Ok(u.into())
        }
        OAuthProvider::Github => {
            let mut u = Url::parse("https://github.com/login/oauth/authorize")?;
            u.query_pairs_mut()
                .append_pair("client_id", &cfg.client_id)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("scope", "read:user user:email")
                .append_pair("state", state);
            Ok(u.into())
        }
        OAuthProvider::Wechat => {
            let mut u = Url::parse("https://open.weixin.qq.com/connect/qrconnect")?;
            u.query_pairs_mut()
                .append_pair("appid", &cfg.client_id)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("response_type", "code")
                .append_pair("scope", "snsapi_login")
                .append_pair("state", state);
            u.set_fragment(Some("wechat_redirect"));
            Ok(u.into())
        }
    }
}

/// 使用回调 `code` 换取令牌并拉取标准化后的第三方用户信息。
pub async fn exchange_code(
    client: &Client,
    provider: OAuthProvider,
    cfg: &OAuthProviderConfig,
    redirect_uri: &str,
    code: &str,
) -> Result<OAuthProfile> {
    anyhow::ensure!(cfg.is_configured(), "OAuth provider disabled");
    match provider {
        OAuthProvider::Google => exchange_google(client, cfg, redirect_uri, code).await,
        OAuthProvider::Github => exchange_github(client, cfg, redirect_uri, code).await,
        OAuthProvider::Wechat => exchange_wechat(client, cfg, code).await,
    }
}

#[derive(Deserialize)]
struct GoogleTokenResp {
    access_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct GoogleUserInfo {
    sub: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    picture: String,
}

async fn exchange_google(
    client: &Client,
    cfg: &OAuthProviderConfig,
    redirect_uri: &str,
    code: &str,
) -> Result<OAuthProfile> {
    let token: GoogleTokenResp = client
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", code),
            ("client_id", cfg.client_id.as_str()),
            ("client_secret", cfg.client_secret.as_str()),
            ("redirect_uri", redirect_uri),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let Some(access_token) = token.access_token else {
        bail!(
            "Google token error: {} {}",
            token.error.unwrap_or_default(),
            token.error_description.unwrap_or_default()
        );
    };
    let info: GoogleUserInfo = client
        .get("https://openidconnect.googleapis.com/v1/userinfo")
        .bearer_auth(&access_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    anyhow::ensure!(!info.sub.is_empty(), "Google userinfo missing sub");
    let username = if !info.name.is_empty() {
        info.name
    } else if !info.email.is_empty() {
        info.email.clone()
    } else {
        format!("google_{}", &info.sub[..info.sub.len().min(8)])
    };
    Ok(OAuthProfile {
        provider: OAuthProvider::Google,
        provider_uid: info.sub,
        username,
        email: info.email,
        avatar_url: info.picture,
    })
}

#[derive(Deserialize)]
struct GithubTokenResp {
    access_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct GithubUser {
    id: u64,
    #[serde(default)]
    login: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    avatar_url: String,
}

#[derive(Deserialize)]
struct GithubEmail {
    email: String,
    primary: bool,
    verified: bool,
}

async fn exchange_github(
    client: &Client,
    cfg: &OAuthProviderConfig,
    redirect_uri: &str,
    code: &str,
) -> Result<OAuthProfile> {
    let token: GithubTokenResp = client
        .post("https://github.com/login/oauth/access_token")
        .header("Accept", "application/json")
        .form(&[
            ("client_id", cfg.client_id.as_str()),
            ("client_secret", cfg.client_secret.as_str()),
            ("code", code),
            ("redirect_uri", redirect_uri),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let Some(access_token) = token.access_token else {
        bail!(
            "GitHub token error: {} {}",
            token.error.unwrap_or_default(),
            token.error_description.unwrap_or_default()
        );
    };
    let user: GithubUser = client
        .get("https://api.github.com/user")
        .header("Accept", "application/vnd.github+json")
        .bearer_auth(&access_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut email = user.email.unwrap_or_default();
    if email.is_empty()
        && let Ok(resp) = client
            .get("https://api.github.com/user/emails")
            .header("Accept", "application/vnd.github+json")
            .bearer_auth(&access_token)
            .send()
            .await
        && let Ok(emails) = resp.json::<Vec<GithubEmail>>().await
    {
        email = emails
            .iter()
            .find(|e| e.primary && e.verified)
            .or_else(|| emails.iter().find(|e| e.verified))
            .map(|e| e.email.clone())
            .unwrap_or_default();
    }
    let username = if !user.login.is_empty() {
        user.login
    } else {
        format!("github_{}", user.id)
    };
    Ok(OAuthProfile {
        provider: OAuthProvider::Github,
        provider_uid: user.id.to_string(),
        username,
        email,
        avatar_url: user.avatar_url,
    })
}

#[derive(Deserialize)]
struct WechatTokenResp {
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    openid: String,
    #[serde(default)]
    unionid: Option<String>,
    #[serde(default)]
    errcode: Option<i64>,
    #[serde(default)]
    errmsg: Option<String>,
}

#[derive(Deserialize)]
struct WechatUserInfo {
    #[serde(default)]
    openid: String,
    #[serde(default)]
    unionid: Option<String>,
    #[serde(default)]
    nickname: String,
    #[serde(default)]
    headimgurl: String,
    #[serde(default)]
    errcode: Option<i64>,
    #[serde(default)]
    errmsg: Option<String>,
}

async fn exchange_wechat(
    client: &Client,
    cfg: &OAuthProviderConfig,
    code: &str,
) -> Result<OAuthProfile> {
    let token_url = Url::parse_with_params(
        "https://api.weixin.qq.com/sns/oauth2/access_token",
        &[
            ("appid", cfg.client_id.as_str()),
            ("secret", cfg.client_secret.as_str()),
            ("code", code),
            ("grant_type", "authorization_code"),
        ],
    )?;
    let token: WechatTokenResp = client
        .get(token_url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if token.errcode.is_some_and(|c| c != 0) || token.access_token.is_empty() {
        bail!(
            "WeChat token error ({:?}): {}",
            token.errcode,
            token.errmsg.unwrap_or_default()
        );
    }
    let info_url = Url::parse_with_params(
        "https://api.weixin.qq.com/sns/userinfo",
        &[
            ("access_token", token.access_token.as_str()),
            ("openid", token.openid.as_str()),
            ("lang", "zh_CN"),
        ],
    )?;
    let info: WechatUserInfo = client
        .get(info_url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if info.errcode.is_some_and(|c| c != 0) {
        bail!(
            "WeChat userinfo error ({:?}): {}",
            info.errcode,
            info.errmsg.unwrap_or_default()
        );
    }
    let uid = info
        .unionid
        .filter(|s| !s.is_empty())
        .or(token.unionid.filter(|s| !s.is_empty()))
        .or((!info.openid.is_empty()).then_some(info.openid))
        .unwrap_or(token.openid);
    anyhow::ensure!(!uid.is_empty(), "WeChat response missing openid/unionid");
    Ok(OAuthProfile {
        provider: OAuthProvider::Wechat,
        provider_uid: uid,
        username: info.nickname,
        email: String::new(),
        avatar_url: info.headimgurl,
    })
}
