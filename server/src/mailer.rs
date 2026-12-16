use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use uuid::Uuid;

use crate::auth::validate_email;
use crate::settings::{SmtpConfig, SmtpSecurity};
use crate::store::{EmailLogEntry, NewEmailLog, Store};

const SMTP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_SMTP_RESPONSE_LINES: usize = 64;
const MAX_SMTP_LINE_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailPurpose {
    Register,
    Login,
    ResetPassword,
    VerifyEmail,
    Test,
    TicketNotify,
}

impl EmailPurpose {
    pub fn as_str(self) -> &'static str {
        match self {
            EmailPurpose::Register => "register",
            EmailPurpose::Login => "login",
            EmailPurpose::ResetPassword => "reset_password",
            EmailPurpose::VerifyEmail => "verify_email",
            EmailPurpose::Test => "test",
            EmailPurpose::TicketNotify => "ticket_notify",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "register" => Some(EmailPurpose::Register),
            "login" => Some(EmailPurpose::Login),
            "reset_password" => Some(EmailPurpose::ResetPassword),
            "verify_email" => Some(EmailPurpose::VerifyEmail),
            "test" => Some(EmailPurpose::Test),
            "ticket_notify" => Some(EmailPurpose::TicketNotify),
            _ => None,
        }
    }
}

pub fn is_zh_lang(lang: Option<&str>) -> bool {
    lang.is_some_and(|l| l.trim().to_ascii_lowercase().starts_with("zh"))
}

pub fn build_code_email(
    purpose: EmailPurpose,
    code: &str,
    ttl_mins: u64,
    lang: Option<&str>,
) -> (String, String, String) {
    let zh = is_zh_lang(lang);
    let (subject, heading, intro, ignore_note) = if zh {
        match purpose {
            EmailPurpose::Register => (
                "Airhand Plus 注册邮箱验证码".to_string(),
                "验证你的注册邮箱",
                "你正在注册 Airhand Plus 账号，请使用下方 6 位数字验证码完成验证：",
                "如果不是你本人发起的注册操作，请直接忽略此邮件。",
            ),
            EmailPurpose::Login => (
                "Airhand Plus 登录安全验证码".to_string(),
                "登录安全验证",
                "你正在登录 Airhand Plus 账号，请输入下方 6 位数字验证码继续：",
                "如果不是你本人正在登录，请立即修改账号密码并检查登录设备。",
            ),
            EmailPurpose::ResetPassword => (
                "Airhand Plus 重置密码验证码".to_string(),
                "找回 / 重置密码",
                "我们收到了重置你 Airhand Plus 账号密码的请求，请使用下方验证码完成操作：",
                "如果不是你本人发起的密码重置，请忽略此邮件，你的密码不会被更改。",
            ),
            EmailPurpose::VerifyEmail | EmailPurpose::Test | EmailPurpose::TicketNotify => (
                "Airhand Plus 邮箱绑定验证码".to_string(),
                "绑定并验证邮箱",
                "你正在为 Airhand Plus 账号验证邮箱地址，请输入下方 6 位数字验证码：",
                "如果不是你本人操作，请忽略此邮件。",
            ),
        }
    } else {
        match purpose {
            EmailPurpose::Register => (
                "Airhand Plus Registration Verification Code".to_string(),
                "Verify your email address",
                "You are registering a new Airhand Plus account. Enter this 6-digit verification code to continue:",
                "If you did not request this registration, you can safely ignore this email.",
            ),
            EmailPurpose::Login => (
                "Airhand Plus Sign-in Verification Code".to_string(),
                "Sign-in verification",
                "Use this 6-digit verification code to complete signing in to your Airhand Plus account:",
                "If you did not try to sign in, we recommend changing your password immediately.",
            ),
            EmailPurpose::ResetPassword => (
                "Airhand Plus Password Reset Code".to_string(),
                "Reset your password",
                "We received a request to reset your Airhand Plus password. Enter this 6-digit code to set a new password:",
                "If you did not request a password reset, you can safely ignore this email.",
            ),
            EmailPurpose::VerifyEmail | EmailPurpose::Test | EmailPurpose::TicketNotify => (
                "Airhand Plus Email Verification Code".to_string(),
                "Verify your email address",
                "Use this 6-digit verification code to verify your Airhand Plus account email:",
                "If you did not initiate this request, you can safely ignore this email.",
            ),
        }
    };

    let ttl_line = if zh {
        format!("验证码将在 {ttl_mins} 分钟后失效，切勿转发或告知他人。")
    } else {
        format!("This code expires in {ttl_mins} minutes. Do not share it with anyone.")
    };

    let text = format!(
        "{heading}\n\n{intro}\n\n    {code}\n\n{ttl_line}\n{ignore_note}\n\n— Airhand Plus"
    );

    let html = render_html_card(
        heading,
        intro,
        &format!(
            r#"<div style="margin:24px 0;padding:18px 20px;background:#ecfdf5;border:1px solid #a7f3d0;border-radius:12px;text-align:center;">
  <span style="font-family:ui-monospace,SFMono-Regular,Menlo,Monaco,Consolas,monospace;font-size:30px;font-weight:700;letter-spacing:8px;color:#065f46;">{}</span>
</div>"#,
            html_escape(code)
        ),
        &ttl_line,
        ignore_note,
    );

    (subject, text, html)
}

pub fn build_test_email(cfg: &SmtpConfig, lang: Option<&str>) -> (String, String, String) {
    let zh = is_zh_lang(lang);
    let security = match cfg.security {
        SmtpSecurity::Tls => "SSL/TLS",
        SmtpSecurity::Starttls => "STARTTLS",
        SmtpSecurity::None => "Plain",
    };
    if zh {
        let subject = "Airhand Plus SMTP 发信测试".to_string();
        let heading = "SMTP 发信配置测试成功";
        let intro = "如果你收到了这封邮件，说明 Airhand Plus 管理后台的发信邮箱配置已经可以正常工作。";
        let detail = format!("SMTP 服务器：{}:{}（{}）", cfg.host, cfg.port, security);
        let footer = "这是一封来自 Airhand Plus 管理后台的测试邮件。";
        let text = format!("{heading}\n\n{intro}\n{detail}\n\n{footer}\n— Airhand Plus");
        let html = render_html_card(
            heading,
            intro,
            &format!(
                r#"<div style="margin:20px 0;padding:14px 16px;background:#f8fafc;border:1px solid #e2e8f0;border-radius:10px;font-size:13px;color:#334155;">{}</div>"#,
                html_escape(&detail)
            ),
            footer,
            "",
        );
        (subject, text, html)
    } else {
        let subject = "Airhand Plus SMTP Test Email".to_string();
        let heading = "SMTP configuration is working";
        let intro =
            "If you received this message, your Airhand Plus outgoing SMTP settings are configured properly.";
        let detail = format!("SMTP Server: {}:{} ({})", cfg.host, cfg.port, security);
        let footer = "This is a test email sent from the Airhand Plus admin console.";
        let text = format!("{heading}\n\n{intro}\n{detail}\n\n{footer}\n— Airhand Plus");
        let html = render_html_card(
            heading,
            intro,
            &format!(
                r#"<div style="margin:20px 0;padding:14px 16px;background:#f8fafc;border:1px solid #e2e8f0;border-radius:10px;font-size:13px;color:#334155;">{}</div>"#,
                html_escape(&detail)
            ),
            footer,
            "",
        );
        (subject, text, html)
    }
}

fn sanitize_http_portal_link(portal_url: Option<&str>, suffix: &str) -> Option<String> {
    let base = portal_url?.trim().trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return None;
    }
    if base.chars().any(char::is_control) || base.chars().any(char::is_whitespace) {
        return None;
    }
    Some(format!("{base}{suffix}"))
}

fn ticket_preview_snippet(raw: &str) -> String {
    let collapsed: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = String::new();
    for (i, ch) in collapsed.chars().enumerate() {
        if i >= 240 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

pub fn build_ticket_admin_email(
    ticket_no: i64,
    subject: &str,
    category: &str,
    username: &str,
    preview: &str,
    is_new: bool,
    portal_url: Option<&str>,
    lang: Option<&str>,
) -> (String, String, String) {
    let zh = is_zh_lang(lang);
    let clean_preview = ticket_preview_snippet(preview);
    let link = sanitize_http_portal_link(portal_url, "/manage/admin/tickets");
    if zh {
        let mail_subject = if is_new {
            format!("[Airhand Plus 工单 #{ticket_no}] 新建工单：{subject}")
        } else {
            format!("[Airhand Plus 工单 #{ticket_no}] 用户新回复：{subject}")
        };
        let heading = if is_new {
            format!("收到新工单 #{ticket_no}")
        } else {
            format!("工单 #{ticket_no} 有新回复")
        };
        let intro = format!("用户 @{username}（分类：{category}）提交了消息：{subject}");
        let mut center = format!(
            r#"<div style="margin:18px 0;padding:14px 16px;background:#f8fafc;border:1px solid #e2e8f0;border-radius:10px;font-size:13px;line-height:1.6;color:#334155;">{}</div>"#,
            html_escape(if clean_preview.is_empty() {
                "（附带图片附件）"
            } else {
                &clean_preview
            })
        );
        let mut text = format!("{heading}\n\n{intro}\n\n{clean_preview}");
        if let Some(url) = &link {
            center.push_str(&format!(
                r#"<div style="margin:16px 0 18px;"><a href="{}" style="display:inline-block;padding:10px 18px;background:#10b981;color:#ffffff;text-decoration:none;border-radius:8px;font-size:13px;font-weight:600;">前往管理后台处理</a></div>"#,
                html_escape(url)
            ));
            text.push_str(&format!("\n\n管理后台：{url}"));
        }
        let note = "请在 Airhand Plus 管理后台的「客服工单」页面回复该用户。";
        text.push_str(&format!("\n\n{note}\n— Airhand Plus"));
        let html = render_html_card(&heading, &intro, &center, note, "");
        (mail_subject, text, html)
    } else {
        let mail_subject = if is_new {
            format!("[Airhand Plus Ticket #{ticket_no}] New ticket: {subject}")
        } else {
            format!("[Airhand Plus Ticket #{ticket_no}] New user reply: {subject}")
        };
        let heading = if is_new {
            format!("New support ticket #{ticket_no}")
        } else {
            format!("New user reply on ticket #{ticket_no}")
        };
        let intro = format!("User @{username} (category: {category}) posted a message: {subject}");
        let mut center = format!(
            r#"<div style="margin:18px 0;padding:14px 16px;background:#f8fafc;border:1px solid #e2e8f0;border-radius:10px;font-size:13px;line-height:1.6;color:#334155;">{}</div>"#,
            html_escape(if clean_preview.is_empty() {
                "(Image attachment)"
            } else {
                &clean_preview
            })
        );
        let mut text = format!("{heading}\n\n{intro}\n\n{clean_preview}");
        if let Some(url) = &link {
            center.push_str(&format!(
                r#"<div style="margin:16px 0 18px;"><a href="{}" style="display:inline-block;padding:10px 18px;background:#10b981;color:#ffffff;text-decoration:none;border-radius:8px;font-size:13px;font-weight:600;">Open Admin Tickets</a></div>"#,
                html_escape(url)
            ));
            text.push_str(&format!("\n\nAdmin Portal: {url}"));
        }
        let note = "Reply directly from the Support Tickets view in the Airhand Plus admin console.";
        text.push_str(&format!("\n\n{note}\n— Airhand Plus"));
        let html = render_html_card(&heading, &intro, &center, note, "");
        (mail_subject, text, html)
    }
}

pub fn build_ticket_user_reply_email(
    ticket_no: i64,
    subject: &str,
    admin_name: &str,
    preview: &str,
    status: &str,
    portal_url: Option<&str>,
    lang: Option<&str>,
) -> (String, String, String) {
    let zh = is_zh_lang(lang);
    let clean_preview = ticket_preview_snippet(preview);
    let link = sanitize_http_portal_link(portal_url, "/manage/account/tickets");
    if zh {
        let status_zh = match status {
            "open" => "待处理",
            "in_progress" => "处理中",
            "waiting_user" => "等待您的回复",
            "resolved" => "已解决",
            "closed" => "已关闭",
            _ => status,
        };
        let mail_subject = format!("[Airhand Plus 工单 #{ticket_no}] 开发者回复了您的反馈：{subject}");
        let heading = format!("工单 #{ticket_no} 有新回复");
        let intro = format!("{admin_name} 回复了您的工单「{subject}」（当前状态：{status_zh}）：");
        let mut center = format!(
            r#"<div style="margin:18px 0;padding:14px 16px;background:#ecfdf5;border:1px solid #a7f3d0;border-radius:10px;font-size:13px;line-height:1.6;color:#065f46;">{}</div>"#,
            html_escape(if clean_preview.is_empty() {
                "（附带图片附件）"
            } else {
                &clean_preview
            })
        );
        let mut text = format!("{heading}\n\n{intro}\n\n{clean_preview}");
        if let Some(url) = &link {
            center.push_str(&format!(
                r#"<div style="margin:16px 0 18px;"><a href="{}" style="display:inline-block;padding:10px 18px;background:#10b981;color:#ffffff;text-decoration:none;border-radius:8px;font-size:13px;font-weight:600;">查看工单详情</a></div>"#,
                html_escape(url)
            ));
            text.push_str(&format!("\n\n查看详情：{url}"));
        }
        let note = "您也可以直接在 Airhand Plus 客户端首页的「问题反馈」中查看完整对话并继续回复。";
        text.push_str(&format!("\n\n{note}\n— Airhand Plus"));
        let html = render_html_card(&heading, &intro, &center, note, "");
        (mail_subject, text, html)
    } else {
        let status_en = match status {
            "open" => "Open",
            "in_progress" => "In Progress",
            "waiting_user" => "Waiting for your reply",
            "resolved" => "Resolved",
            "closed" => "Closed",
            _ => status,
        };
        let mail_subject = format!("[Airhand Plus Ticket #{ticket_no}] Developer replied: {subject}");
        let heading = format!("New reply on ticket #{ticket_no}");
        let intro = format!("{admin_name} replied to your ticket \"{subject}\" (status: {status_en}):");
        let mut center = format!(
            r#"<div style="margin:18px 0;padding:14px 16px;background:#ecfdf5;border:1px solid #a7f3d0;border-radius:10px;font-size:13px;line-height:1.6;color:#065f46;">{}</div>"#,
            html_escape(if clean_preview.is_empty() {
                "(Image attachment)"
            } else {
                &clean_preview
            })
        );
        let mut text = format!("{heading}\n\n{intro}\n\n{clean_preview}");
        if let Some(url) = &link {
            center.push_str(&format!(
                r#"<div style="margin:16px 0 18px;"><a href="{}" style="display:inline-block;padding:10px 18px;background:#10b981;color:#ffffff;text-decoration:none;border-radius:8px;font-size:13px;font-weight:600;">View Ticket Thread</a></div>"#,
                html_escape(url)
            ));
            text.push_str(&format!("\n\nView thread: {url}"));
        }
        let note = "You can also view the full conversation and reply directly in Airhand Plus under Feedback.";
        text.push_str(&format!("\n\n{note}\n— Airhand Plus"));
        let html = render_html_card(&heading, &intro, &center, note, "");
        (mail_subject, text, html)
    }
}

fn render_html_card(
    heading: &str,
    intro: &str,
    center_html: &str,
    note_a: &str,
    note_b: &str,
) -> String {
    let extra = if note_b.is_empty() {
        String::new()
    } else {
        format!(
            r#"<p style="margin:8px 0 0;font-size:13px;line-height:1.6;color:#64748b;">{}</p>"#,
            html_escape(note_b)
        )
    };
    format!(
        r#"<!doctype html>
<html>
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"></head>
<body style="margin:0;padding:24px 16px;background:#f4f7f5;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#111827;">
  <div style="max-width:520px;margin:0 auto;background:#ffffff;border:1px solid #e5e7eb;border-radius:14px;overflow:hidden;box-shadow:0 2px 8px rgba(0,0,0,0.04);">
    <div style="height:4px;background:#10b981;"></div>
    <div style="padding:28px 28px 24px;">
      <div style="font-size:13px;font-weight:700;letter-spacing:0.4px;color:#059669;margin-bottom:10px;">Airhand Plus</div>
      <h1 style="margin:0 0 12px;font-size:20px;line-height:1.35;color:#111827;">{heading}</h1>
      <p style="margin:0;font-size:14px;line-height:1.65;color:#374151;">{intro}</p>
      {center_html}
      <p style="margin:0;font-size:13px;line-height:1.6;color:#475569;">{note_a}</p>
      {extra}
    </div>
    <div style="padding:14px 28px;background:#f9fafb;border-top:1px solid #f1f5f9;font-size:12px;color:#94a3b8;">
      Sent automatically by Airhand Plus
    </div>
  </div>
</body>
</html>"#,
        heading = html_escape(heading),
        intro = html_escape(intro),
        center_html = center_html,
        note_a = html_escape(note_a),
        extra = extra,
    )
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

pub struct EmailDispatch<'a> {
    pub purpose: EmailPurpose,
    pub to_email: &'a str,
    pub subject: &'a str,
    pub text_body: &'a str,
    pub html_body: &'a str,
    pub user_id: Option<String>,
    pub username: String,
    pub ip: String,
}

pub async fn send_and_log(
    store: &Store,
    cfg: &SmtpConfig,
    req: EmailDispatch<'_>,
) -> std::result::Result<EmailLogEntry, Box<(EmailLogEntry, anyhow::Error)>> {
    let EmailDispatch {
        purpose,
        to_email,
        subject,
        text_body,
        html_body,
        user_id,
        username,
        ip,
    } = req;
    let start = Instant::now();
    let res = send_smtp_email(cfg, to_email, subject, text_body, html_body).await;
    let duration_ms = start.elapsed().as_millis() as u64;

    let (status, error_message) = match &res {
        Ok(()) => ("sent".to_string(), String::new()),
        Err(e) => ("failed".to_string(), format!("{e:#}")),
    };

    let log_entry = store
        .write_email_log(NewEmailLog {
            purpose: purpose.as_str().to_string(),
            to_email: to_email.trim().to_string(),
            from_email: cfg.from_email.trim().to_string(),
            subject: subject.trim().to_string(),
            status,
            error_message,
            user_id,
            username,
            ip,
            smtp_host: cfg.host.trim().to_string(),
            duration_ms,
        })
        .await
        .unwrap_or_else(|e| EmailLogEntry {
            id: 0,
            created_at: crate::store::now_secs(),
            purpose: purpose.as_str().to_string(),
            to_email: to_email.trim().to_string(),
            from_email: cfg.from_email.trim().to_string(),
            subject: subject.trim().to_string(),
            status: if res.is_ok() {
                "sent".into()
            } else {
                "failed".into()
            },
            error_message: format!("failed to persist log: {e:?}"),
            user_id: None,
            username: String::new(),
            ip: String::new(),
            smtp_host: cfg.host.trim().to_string(),
            duration_ms: duration_ms as i64,
        });

    match res {
        Ok(()) => Ok(log_entry),
        Err(e) => Err(Box::new((log_entry, e))),
    }
}

pub async fn send_smtp_email(
    cfg: &SmtpConfig,
    to_email: &str,
    subject: &str,
    text_body: &str,
    html_body: &str,
) -> Result<()> {
    let host = cfg.host.trim();
    let from_email = cfg.from_email.trim();
    let to_email = to_email.trim();
    anyhow::ensure!(
        !host.is_empty() && !has_crlf_or_nul(host) && !host.chars().any(char::is_whitespace),
        "invalid SMTP host"
    );
    anyhow::ensure!(cfg.port > 0, "invalid SMTP port");
    validate_email(from_email).map_err(|m| anyhow::anyhow!("invalid sender email: {m}"))?;
    validate_email(to_email).map_err(|m| anyhow::anyhow!("invalid recipient email: {m}"))?;
    anyhow::ensure!(
        !has_crlf_or_nul(&cfg.from_name) && !has_crlf_or_nul(subject),
        "email header contains invalid characters"
    );

    tokio::time::timeout(
        SMTP_TIMEOUT,
        send_smtp_inner(cfg, host, from_email, to_email, subject, text_body, html_body),
    )
    .await
    .context("SMTP operation timed out")?
}

fn has_crlf_or_nul(s: &str) -> bool {
    s.contains('\r') || s.contains('\n') || s.contains('\0')
}

enum SmtpStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for SmtpStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            SmtpStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            SmtpStream::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for SmtpStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            SmtpStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            SmtpStream::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            SmtpStream::Plain(s) => Pin::new(s).poll_flush(cx),
            SmtpStream::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            SmtpStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            SmtpStream::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

fn build_tls_connector() -> Result<TlsConnector> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

pub(crate) fn is_allowed_smtp_ip(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => !(v4.is_broadcast() || v4.is_link_local()),
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            (segs[0] & 0xffc0) != 0xfe80
        }
    }
}

async fn resolve_allowed_smtp_addrs(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    if let Ok(ip) = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
        .parse::<IpAddr>()
    {
        anyhow::ensure!(
            is_allowed_smtp_ip(ip),
            "SMTP host address is not allowed"
        );
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .with_context(|| format!("failed to resolve SMTP host {host}:{port}"))?
        .collect();
    anyhow::ensure!(
        !resolved.is_empty(),
        "SMTP host {host}:{port} resolved to no addresses"
    );
    let allowed: Vec<SocketAddr> = resolved
        .into_iter()
        .filter(|addr| is_allowed_smtp_ip(addr.ip()))
        .collect();
    anyhow::ensure!(
        !allowed.is_empty(),
        "SMTP host resolved only to disallowed addresses"
    );
    Ok(allowed)
}

async fn send_smtp_inner(
    cfg: &SmtpConfig,
    host: &str,
    from_email: &str,
    to_email: &str,
    subject: &str,
    text_body: &str,
    html_body: &str,
) -> Result<()> {
    let addrs = resolve_allowed_smtp_addrs(host, cfg.port).await?;
    let mut last_err = None;
    let mut connected = None;
    for addr in addrs {
        match TcpStream::connect(addr).await {
            Ok(s) => {
                connected = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = match connected {
        Some(s) => s,
        None => {
            let err = last_err
                .map(anyhow::Error::new)
                .unwrap_or_else(|| anyhow::anyhow!("no reachable SMTP address"));
            return Err(err).with_context(|| {
                format!("failed to connect to SMTP server {host}:{}", cfg.port)
            });
        }
    };
    let _ = tcp.set_nodelay(true);
    let peer_ip = tcp.peer_addr().ok().map(|a| a.ip().to_canonical());

    let has_creds = !cfg.username.trim().is_empty() || !cfg.password.is_empty();
    if has_creds
        && cfg.security == SmtpSecurity::None
        && !peer_ip.is_some_and(|ip| ip.is_loopback())
    {
        bail!("refusing to send SMTP credentials without TLS/STARTTLS to non-loopback host");
    }

    let ehlo_domain = from_email
        .split_once('@')
        .map(|(_, d)| d)
        .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'))
        .unwrap_or("airhand.local");

    let mut reader = match cfg.security {
        SmtpSecurity::Tls => {
            let connector = build_tls_connector()?;
            let sni = ServerName::try_from(host.to_string())
                .map_err(|_| anyhow::anyhow!("invalid SMTP TLS server name: {host}"))?;
            let tls_stream = connector
                .connect(sni, tcp)
                .await
                .context("SMTP TLS handshake failed")?;
            BufReader::new(SmtpStream::Tls(Box::new(tls_stream)))
        }
        SmtpSecurity::Starttls | SmtpSecurity::None => BufReader::new(SmtpStream::Plain(tcp)),
    };

    expect_code(&mut reader, 220, "greeting").await?;

    let mut ehlo_lines = send_ehlo(&mut reader, ehlo_domain).await?;

    if cfg.security == SmtpSecurity::Starttls {
        let supports_starttls = ehlo_lines.iter().any(|l| {
            let upper = l.trim().to_ascii_uppercase();
            upper == "STARTTLS" || upper.starts_with("STARTTLS ")
        });
        anyhow::ensure!(supports_starttls, "SMTP server does not advertise STARTTLS");

        write_cmd(&mut reader, "STARTTLS").await?;
        expect_code(&mut reader, 220, "STARTTLS").await?;
        anyhow::ensure!(
            reader.buffer().is_empty(),
            "SMTP server sent unexpected pipelined data before STARTTLS"
        );

        let plain_stream = match reader.into_inner() {
            SmtpStream::Plain(s) => s,
            SmtpStream::Tls(_) => bail!("unexpected TLS stream before STARTTLS"),
        };
        let connector = build_tls_connector()?;
        let sni = ServerName::try_from(host.to_string())
            .map_err(|_| anyhow::anyhow!("invalid SMTP STARTTLS server name: {host}"))?;
        let tls_stream = connector
            .connect(sni, plain_stream)
            .await
            .context("SMTP STARTTLS handshake failed")?;
        reader = BufReader::new(SmtpStream::Tls(Box::new(tls_stream)));
        ehlo_lines = send_ehlo(&mut reader, ehlo_domain).await?;
    }

    if has_creds {
        let user = cfg.username.trim();
        let pass = &cfg.password;
        let auth_mechs = parse_auth_mechanisms(&ehlo_lines);
        if auth_mechs.iter().any(|m| m == "PLAIN") || auth_mechs.is_empty() {
            let mut plain_raw = Vec::with_capacity(user.len() + pass.len() + 2);
            plain_raw.push(0);
            plain_raw.extend_from_slice(user.as_bytes());
            plain_raw.push(0);
            plain_raw.extend_from_slice(pass.as_bytes());
            let encoded = BASE64.encode(&plain_raw);
            write_cmd(&mut reader, &format!("AUTH PLAIN {encoded}")).await?;
            expect_code(&mut reader, 235, "AUTH PLAIN").await?;
        } else if auth_mechs.iter().any(|m| m == "LOGIN") {
            write_cmd(&mut reader, "AUTH LOGIN").await?;
            expect_code(&mut reader, 334, "AUTH LOGIN").await?;
            write_cmd(&mut reader, &BASE64.encode(user.as_bytes())).await?;
            expect_code(&mut reader, 334, "AUTH LOGIN username").await?;
            write_cmd(&mut reader, &BASE64.encode(pass.as_bytes())).await?;
            expect_code(&mut reader, 235, "AUTH LOGIN password").await?;
        } else {
            bail!(
                "SMTP server does not support AUTH PLAIN or AUTH LOGIN (advertised: {})",
                auth_mechs.join(", ")
            );
        }
    }

    write_cmd(&mut reader, &format!("MAIL FROM:<{from_email}>")).await?;
    expect_code(&mut reader, 250, "MAIL FROM").await?;

    write_cmd(&mut reader, &format!("RCPT TO:<{to_email}>")).await?;
    let (rcpt_code, rcpt_msg) = read_smtp_response(&mut reader).await?;
    if rcpt_code != 250 && rcpt_code != 251 {
        bail!("SMTP RCPT TO rejected ({rcpt_code}): {}", rcpt_msg.join(" | "));
    }

    write_cmd(&mut reader, "DATA").await?;
    expect_code(&mut reader, 354, "DATA").await?;

    let mime = build_mime_message(
        from_email,
        &cfg.from_name,
        to_email,
        subject,
        text_body,
        html_body,
        ehlo_domain,
    );
    let stuffed = dot_stuff_crlf(&mime);
    reader
        .get_mut()
        .write_all(stuffed.as_bytes())
        .await
        .context("failed to write SMTP message body")?;
    reader
        .get_mut()
        .write_all(b"\r\n.\r\n")
        .await
        .context("failed to write SMTP DATA terminator")?;
    reader.get_mut().flush().await?;
    expect_code(&mut reader, 250, "DATA body").await?;

    let _ = write_cmd(&mut reader, "QUIT").await;
    let _ = reader.get_mut().shutdown().await;
    Ok(())
}

async fn write_cmd(reader: &mut BufReader<SmtpStream>, cmd: &str) -> Result<()> {
    let mut line = String::with_capacity(cmd.len() + 2);
    line.push_str(cmd);
    line.push_str("\r\n");
    reader
        .get_mut()
        .write_all(line.as_bytes())
        .await
        .context("failed writing SMTP command")?;
    reader.get_mut().flush().await?;
    Ok(())
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>> {
    let mut out = Vec::with_capacity(256);
    loop {
        let buf = reader
            .fill_buf()
            .await
            .context("failed reading SMTP response")?;
        if buf.is_empty() {
            if out.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if out.len() + take > max_bytes {
                bail!("SMTP response line exceeded max length");
            }
            out.extend_from_slice(&buf[..take]);
            reader.consume(take);
            break;
        }
        let avail = buf.len();
        if out.len() + avail > max_bytes {
            bail!("SMTP response line exceeded max length");
        }
        out.extend_from_slice(buf);
        reader.consume(avail);
    }
    Ok(Some(String::from_utf8_lossy(&out).into_owned()))
}

async fn read_smtp_response(reader: &mut BufReader<SmtpStream>) -> Result<(u16, Vec<String>)> {
    let mut lines = Vec::new();
    let mut code: Option<u16> = None;
    for _ in 0..MAX_SMTP_RESPONSE_LINES {
        let Some(raw) = read_bounded_line(reader, MAX_SMTP_LINE_BYTES).await? else {
            bail!("unexpected EOF from SMTP server");
        };
        let line = raw.trim_end_matches(['\r', '\n']);
        if line.len() < 3 || !line.as_bytes()[..3].iter().all(|b| b.is_ascii_digit()) {
            bail!("malformed SMTP response line: {line}");
        }
        let line_code: u16 = line[..3].parse()?;
        if let Some(prev) = code {
            anyhow::ensure!(prev == line_code, "mismatched multiline SMTP code");
        } else {
            code = Some(line_code);
        }
        let sep = line.as_bytes().get(3).copied();
        let text = if line.len() > 4 {
            line[4..].to_string()
        } else {
            String::new()
        };
        lines.push(text);
        match sep {
            Some(b'-') => continue,
            Some(b' ') | None => return Ok((line_code, lines)),
            Some(other) => bail!("unexpected SMTP separator byte {other}"),
        }
    }
    bail!("SMTP multiline response exceeded {MAX_SMTP_RESPONSE_LINES} lines")
}

async fn expect_code(
    reader: &mut BufReader<SmtpStream>,
    expected: u16,
    stage: &str,
) -> Result<Vec<String>> {
    let (code, lines) = read_smtp_response(reader).await?;
    if code != expected {
        let detail = lines.join(" | ");
        bail!("SMTP {stage} rejected with {code}: {detail}");
    }
    Ok(lines)
}

async fn send_ehlo(reader: &mut BufReader<SmtpStream>, domain: &str) -> Result<Vec<String>> {
    write_cmd(reader, &format!("EHLO {domain}")).await?;
    let (code, lines) = read_smtp_response(reader).await?;
    if code == 250 {
        return Ok(lines);
    }
    write_cmd(reader, &format!("HELO {domain}")).await?;
    expect_code(reader, 250, "HELO").await
}

fn parse_auth_mechanisms(ehlo_lines: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for line in ehlo_lines {
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        if let Some(rest) = upper
            .strip_prefix("AUTH ")
            .or_else(|| upper.strip_prefix("AUTH="))
        {
            for tok in rest.split_whitespace() {
                if !tok.is_empty() && !out.iter().any(|x| x == tok) {
                    out.push(tok.to_string());
                }
            }
        }
    }
    out
}

fn format_rfc2047_utf8(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let mut words = Vec::new();
    let mut start = 0;
    while start < s.len() {
        let mut end = (start + 39).min(s.len());
        while end > start && !s.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            end = s[start..]
                .char_indices()
                .nth(1)
                .map_or(s.len(), |(idx, _)| start + idx);
        }
        words.push(format!(
            "=?UTF-8?B?{}?=",
            BASE64.encode(&s.as_bytes()[start..end])
        ));
        start = end;
    }
    words.join("\r\n ")
}

fn format_from_header(from_email: &str, from_name: &str) -> String {
    let name = from_name.trim();
    if name.is_empty() {
        format!("<{from_email}>")
    } else if name.is_ascii() {
        let clean = name.replace(['"', '\\'], "");
        format!("\"{clean}\" <{from_email}>")
    } else {
        format!("{} <{from_email}>", format_rfc2047_utf8(name))
    }
}

fn wrap_base64_76(bytes: &[u8]) -> String {
    let encoded = BASE64.encode(bytes);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 38 + 4);
    let mut i = 0;
    while i < encoded.len() {
        let end = (i + 76).min(encoded.len());
        out.push_str(&encoded[i..end]);
        out.push_str("\r\n");
        i = end;
    }
    out
}

fn build_mime_message(
    from_email: &str,
    from_name: &str,
    to_email: &str,
    subject: &str,
    text_body: &str,
    html_body: &str,
    domain: &str,
) -> String {
    let boundary = format!("----=_Airhand_{}", Uuid::new_v4().simple());
    let msg_id = format!("<{}@{domain}>", Uuid::new_v4().simple());
    let date = format_rfc2822_utc(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64),
    );
    let from_hdr = format_from_header(from_email, from_name);
    let subj_hdr = format_rfc2047_utf8(subject.trim());
    let text_b64 = wrap_base64_76(text_body.as_bytes());
    let html_b64 = wrap_base64_76(html_body.as_bytes());

    format!(
        "Date: {date}\r\n\
From: {from_hdr}\r\n\
To: <{to_email}>\r\n\
Subject: {subj_hdr}\r\n\
Message-ID: {msg_id}\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\
\r\n\
--{boundary}\r\n\
Content-Type: text/plain; charset=UTF-8\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
{text_b64}\
--{boundary}\r\n\
Content-Type: text/html; charset=UTF-8\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
{html_b64}\
--{boundary}--\r\n"
    )
}

fn dot_stuff_crlf(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len() + 32);
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            out.push_str("\r\n");
        }
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
    }
    out
}

pub fn format_rfc2822_utc(unix_secs: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let dow = days.rem_euclid(7) as usize;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if month <= 2 { 1 } else { 0 };

    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} +0000",
        DAYS[dow],
        day,
        MONTHS[(month - 1) as usize],
        year,
        hour,
        minute,
        second
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn spawn_mock_smtp(
        auth_mode: Option<&'static str>,
        reject_rcpt: bool,
    ) -> (u16, tokio::sync::oneshot::Receiver<Vec<String>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let mut r = BufReader::new(stream);
            let _ = r.get_mut().write_all(b"220 mock.smtp ESMTP\r\n").await;
            let mut transcript = Vec::new();
            let mut line = String::new();
            let mut in_data = false;
            let mut data_buf = String::new();
            let mut expect_login_user = false;
            let mut expect_login_pass = false;

            loop {
                line.clear();
                let Ok(n) = r.read_line(&mut line).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if in_data {
                    if trimmed == "." {
                        in_data = false;
                        transcript.push(format!("DATA_BODY:{data_buf}"));
                        let _ = r.get_mut().write_all(b"250 2.0.0 OK queued\r\n").await;
                    } else {
                        let unstuffed = trimmed.strip_prefix('.').unwrap_or(trimmed);
                        data_buf.push_str(unstuffed);
                        data_buf.push('\n');
                    }
                    continue;
                }

                transcript.push(trimmed.to_string());
                if expect_login_user {
                    expect_login_user = false;
                    expect_login_pass = true;
                    let _ = r.get_mut().write_all(b"334 UGFzc3dvcmQ6\r\n").await;
                    continue;
                }
                if expect_login_pass {
                    expect_login_pass = false;
                    let _ = r.get_mut().write_all(b"235 2.7.0 Auth OK\r\n").await;
                    continue;
                }

                let upper = trimmed.to_ascii_uppercase();
                if upper.starts_with("EHLO ") {
                    let mut resp = String::from("250-mock.smtp greets you\r\n");
                    if let Some(mech) = auth_mode {
                        resp.push_str(&format!("250-AUTH {mech}\r\n"));
                    }
                    resp.push_str("250 SIZE 10485760\r\n");
                    let _ = r.get_mut().write_all(resp.as_bytes()).await;
                } else if upper.starts_with("AUTH PLAIN ") {
                    let _ = r.get_mut().write_all(b"235 2.7.0 Auth OK\r\n").await;
                } else if upper == "AUTH LOGIN" {
                    expect_login_user = true;
                    let _ = r.get_mut().write_all(b"334 VXNlcm5hbWU6\r\n").await;
                } else if upper.starts_with("MAIL FROM:") {
                    let _ = r.get_mut().write_all(b"250 2.1.0 OK\r\n").await;
                } else if upper.starts_with("RCPT TO:") {
                    if reject_rcpt {
                        let _ = r
                            .get_mut()
                            .write_all(b"550 5.1.1 User unknown\r\n")
                            .await;
                    } else {
                        let _ = r.get_mut().write_all(b"250 2.1.5 OK\r\n").await;
                    }
                } else if upper == "DATA" {
                    in_data = true;
                    let _ = r
                        .get_mut()
                        .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                        .await;
                } else if upper == "QUIT" {
                    let _ = r.get_mut().write_all(b"221 Bye\r\n").await;
                    break;
                } else {
                    let _ = r.get_mut().write_all(b"500 Unknown command\r\n").await;
                }
            }
            let _ = tx.send(transcript);
        });
        (port, rx)
    }

    #[test]
    fn rfc2822_date_and_code_subject_safety() {
        assert_eq!(format_rfc2822_utc(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(
            format_rfc2822_utc(1_700_000_000),
            "Tue, 14 Nov 2023 22:13:20 +0000"
        );
        let (subj, text, html) =
            build_code_email(EmailPurpose::Register, "123456", 10, Some("zh-CN"));
        assert!(!subj.contains("123456"));
        assert!(text.contains("123456"));
        assert!(html.contains("123456"));

        let stuffed = dot_stuff_crlf("hello\r\n.dotline\r\nok");
        assert_eq!(stuffed, "hello\r\n..dotline\r\nok");
    }

    #[tokio::test]
    async fn smtp_client_supports_plain_auth_login_and_error_logging() {
        let (port, rx) = spawn_mock_smtp(None, false).await;
        let cfg = SmtpConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            port,
            security: SmtpSecurity::None,
            username: String::new(),
            password: String::new(),
            from_email: "noreply@example.com".into(),
            from_name: "Airhand 测试".into(),
        };
        send_smtp_email(&cfg, "user@example.com", "测试标题", "hello", "<p>hi</p>")
            .await
            .unwrap();
        let tr = rx.await.unwrap();
        assert!(tr.iter().any(|l| l == "MAIL FROM:<noreply@example.com>"));
        assert!(tr.iter().any(|l| l == "RCPT TO:<user@example.com>"));
        assert!(tr.iter().any(|l| l.starts_with("DATA_BODY:")));

        let (port, rx) = spawn_mock_smtp(Some("PLAIN LOGIN"), false).await;
        let cfg_plain = SmtpConfig {
            port,
            username: "bot@example.com".into(),
            password: "secret".into(),
            ..cfg.clone()
        };
        send_smtp_email(&cfg_plain, "u@example.com", "Subj", "body", "<p>body</p>")
            .await
            .unwrap();
        let tr = rx.await.unwrap();
        let expected_plain = format!(
            "AUTH PLAIN {}",
            BASE64.encode(b"\0bot@example.com\0secret")
        );
        assert!(tr.iter().any(|l| l == &expected_plain));

        let (port, rx) = spawn_mock_smtp(Some("LOGIN"), false).await;
        let cfg_login = SmtpConfig {
            port,
            ..cfg_plain.clone()
        };
        send_smtp_email(&cfg_login, "u@example.com", "Subj", "body", "<p>body</p>")
            .await
            .unwrap();
        let tr = rx.await.unwrap();
        assert!(tr.iter().any(|l| l == "AUTH LOGIN"));
        assert!(tr.iter().any(|l| l == &BASE64.encode(b"bot@example.com")));
        assert!(tr.iter().any(|l| l == &BASE64.encode(b"secret")));

        let (port, _rx) = spawn_mock_smtp(None, true).await;
        let cfg_reject = SmtpConfig {
            port,
            ..cfg.clone()
        };
        let store = Store::open(None, Default::default()).unwrap();
        let err_res = send_and_log(
            &store,
            &cfg_reject,
            EmailDispatch {
                purpose: EmailPurpose::Test,
                to_email: "bad@example.com",
                subject: "Test",
                text_body: "hello",
                html_body: "<p>hello</p>",
                user_id: None,
                username: "admin".into(),
                ip: "127.0.0.1".into(),
            },
        )
        .await;
        let (log_entry, _) = *err_res.unwrap_err();
        assert_eq!(log_entry.status, "failed");
        assert!(log_entry.error_message.contains("550"));
    }

    #[tokio::test]
    async fn rfc2047_chunks_and_ssrf_and_bounded_line_guards() {
        let subj = "测试中文邮件主题非常长用于验证编码词长度分割是否符合标准".repeat(3);
        let encoded = format_rfc2047_utf8(&subj);
        for word in encoded.split("\r\n ") {
            assert!(word.len() <= 75, "RFC2047 word too long: {}", word.len());
            assert!(word.starts_with("=?UTF-8?B?") && word.ends_with("?="));
        }

        assert!(!is_allowed_smtp_ip("169.254.169.254".parse().unwrap()));
        assert!(!is_allowed_smtp_ip("fe80::1".parse().unwrap()));
        assert!(!is_allowed_smtp_ip("0.0.0.0".parse().unwrap()));
        assert!(!is_allowed_smtp_ip("224.0.0.1".parse().unwrap()));
        assert!(is_allowed_smtp_ip("127.0.0.1".parse().unwrap()));
        assert!(is_allowed_smtp_ip("1.1.1.1".parse().unwrap()));

        let oversized = vec![b'A'; MAX_SMTP_LINE_BYTES + 128];
        let mut reader = tokio::io::BufReader::new(std::io::Cursor::new(oversized));
        assert!(read_bounded_line(&mut reader, MAX_SMTP_LINE_BYTES).await.is_err());
    }

    #[test]
    fn ticket_notification_emails_escape_html_and_link_safely() {
        let (subj, text, html) = build_ticket_admin_email(
            1005,
            "Screen <blink>issue</blink>",
            "connection",
            "alice",
            "Failed to connect\nwith code",
            true,
            Some("https://portal.example.com/"),
            Some("zh-CN"),
        );
        assert!(subj.contains("#1005"));
        assert!(text.contains("https://portal.example.com/manage/admin/tickets"));
        assert!(html.contains("&lt;blink&gt;issue&lt;/blink&gt;"));
        assert!(html.contains("https://portal.example.com/manage/admin/tickets"));

        let (_s2, t2, h2) = build_ticket_user_reply_email(
            1005,
            "Connection fix",
            "Support",
            "Please update client",
            "waiting_user",
            Some("javascript:alert(1)"),
            Some("en"),
        );
        assert!(!t2.contains("javascript:"));
        assert!(!h2.contains("javascript:"));
        assert!(h2.contains("Waiting for your reply"));
    }
}
