use std::collections::{HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::validate_email;
use crate::store::{Store, StoreError, StoreResult, VerifiedUser, now_secs, resolve_user_badge_tx};

pub const MIN_SUBJECT_CHARS: usize = 2;
pub const MAX_SUBJECT_CHARS: usize = 120;
pub const MAX_BODY_CHARS: usize = 8000;
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 3;
pub const MAX_ATTACHMENTS_PER_TICKET: i64 = 20;
pub const MAX_ATTACHMENT_BYTES: usize = 524_288;
pub const MAX_DIAGNOSTICS_JSON_BYTES: usize = 16 * 1024;
pub const MAX_DIAGNOSTICS_LOG_BYTES: usize = 64 * 1024;
pub const MAX_ACTIVE_TICKETS_PER_USER: i64 = 20;
pub const RATE_WINDOW_SECS: i64 = 600;
pub const MAX_TICKET_CREATES_PER_WINDOW: i64 = 5;
pub const MAX_USER_REPLIES_PER_WINDOW: i64 = 20;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketAttachmentInput {
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketAttachmentView {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketMessageView {
    pub id: String,
    pub ticket_id: String,
    pub sender_id: Option<String>,
    pub sender_role: String,
    pub sender_name: String,
    pub body: String,
    pub is_internal: bool,
    pub created_at: i64,
    pub attachments: Vec<TicketAttachmentView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketSummary {
    pub id: String,
    pub ticket_no: i64,
    pub category: String,
    pub status: String,
    pub priority: String,
    pub subject: String,
    pub client_platform: String,
    pub client_version: String,
    pub client_os: String,
    pub has_diagnostics: bool,
    pub last_message_at: i64,
    pub last_message_preview: String,
    pub last_reply_by: String,
    pub user_unread: i64,
    pub closed_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketDetail {
    #[serde(flatten)]
    pub summary: TicketSummary,
    pub diagnostics_json: String,
    pub diagnostics_log: String,
    pub messages: Vec<TicketMessageView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketListResponse {
    pub tickets: Vec<TicketSummary>,
    pub total: usize,
    pub unread_count: i64,
    pub open_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketUnreadSummary {
    pub unread_count: i64,
    pub open_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketReplyResult {
    pub ticket: TicketSummary,
    pub message: TicketMessageView,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketStats {
    pub open: i64,
    pub in_progress: i64,
    pub waiting_user: i64,
    pub resolved: i64,
    pub closed: i64,
    pub unread: i64,
    pub active: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminTicketSummary {
    pub id: String,
    pub ticket_no: i64,
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    pub email: String,
    pub plan_name: String,
    pub plan_badge: String,
    pub category: String,
    pub status: String,
    pub priority: String,
    pub subject: String,
    pub client_platform: String,
    pub client_version: String,
    pub client_os: String,
    pub has_diagnostics: bool,
    pub last_message_at: i64,
    pub last_message_preview: String,
    pub last_reply_by: String,
    pub user_unread: i64,
    pub admin_unread: i64,
    pub closed_at: Option<i64>,
    pub closed_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminTicketDetail {
    #[serde(flatten)]
    pub summary: AdminTicketSummary,
    pub diagnostics_json: String,
    pub diagnostics_log: String,
    pub messages: Vec<TicketMessageView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminTicketListResponse {
    pub tickets: Vec<AdminTicketSummary>,
    pub total: usize,
    pub stats: TicketStats,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminTicketReplyResult {
    pub ticket: AdminTicketSummary,
    pub message: TicketMessageView,
    pub stats: TicketStats,
}

#[derive(Debug, Clone)]
pub struct TicketAttachmentBlob {
    pub filename: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CreateTicketParams {
    pub category: String,
    pub subject: String,
    pub body: String,
    pub client_platform: String,
    pub client_version: String,
    pub client_os: String,
    pub diagnostics_json: String,
    pub diagnostics_log: String,
    pub attachments: Vec<TicketAttachmentInput>,
}

#[derive(Debug, Clone)]
pub struct ReplyTicketParams {
    pub body: String,
    pub attachments: Vec<TicketAttachmentInput>,
}

#[derive(Debug, Clone)]
pub struct AdminReplyTicketParams {
    pub body: String,
    pub is_internal: bool,
    pub status: Option<String>,
    pub attachments: Vec<TicketAttachmentInput>,
}

#[derive(Debug, Clone, Default)]
pub struct TicketListFilter {
    pub status: Option<String>,
    pub query: Option<String>,
    pub limit: Option<usize>,
    pub offset: usize,
}

#[derive(Debug, Clone, Default)]
pub struct AdminTicketListFilter {
    pub status: Option<String>,
    pub category: Option<String>,
    pub priority: Option<String>,
    pub unread_only: bool,
    pub query: Option<String>,
    pub limit: Option<usize>,
    pub offset: usize,
}

#[derive(Debug, Clone, Default)]
pub struct AdminUpdateTicketParams {
    pub status: Option<String>,
    pub priority: Option<String>,
    pub category: Option<String>,
}

struct PreparedAttachment {
    filename: String,
    mime_type: &'static str,
    data: Vec<u8>,
}

pub fn validate_category(raw: &str) -> StoreResult<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "connection" => Ok("connection"),
        "display_input" => Ok("display_input"),
        "account_billing" => Ok("account_billing"),
        "feature" => Ok("feature"),
        "other" => Ok("other"),
        _ => Err(StoreError::BadRequest(
            "invalid_ticket_category",
            "category must be connection, display_input, account_billing, feature, or other".into(),
        )),
    }
}

pub fn validate_status(raw: &str) -> StoreResult<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "open" => Ok("open"),
        "in_progress" => Ok("in_progress"),
        "waiting_user" => Ok("waiting_user"),
        "resolved" => Ok("resolved"),
        "closed" => Ok("closed"),
        _ => Err(StoreError::BadRequest(
            "invalid_ticket_status",
            "status must be open, in_progress, waiting_user, resolved, or closed".into(),
        )),
    }
}

pub fn validate_priority(raw: &str) -> StoreResult<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "low" => Ok("low"),
        "normal" => Ok("normal"),
        "high" => Ok("high"),
        "urgent" => Ok("urgent"),
        _ => Err(StoreError::BadRequest(
            "invalid_ticket_priority",
            "priority must be low, normal, high, or urgent".into(),
        )),
    }
}

fn validate_subject(raw: &str) -> StoreResult<String> {
    let cleaned: String = raw
        .replace(['\r', '\n', '\0'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let count = cleaned.chars().count();
    if !(MIN_SUBJECT_CHARS..=MAX_SUBJECT_CHARS).contains(&count) {
        return Err(StoreError::BadRequest(
            "invalid_ticket_subject",
            format!("subject must be {MIN_SUBJECT_CHARS}..={MAX_SUBJECT_CHARS} characters"),
        ));
    }
    Ok(cleaned)
}

fn validate_body(raw: &str, allow_empty: bool) -> StoreResult<String> {
    let cleaned = raw.replace('\0', "").trim().to_string();
    let count = cleaned.chars().count();
    if count == 0 {
        if allow_empty {
            return Ok(cleaned);
        }
        return Err(StoreError::BadRequest(
            "invalid_ticket_body",
            "message body cannot be empty".into(),
        ));
    }
    if count > MAX_BODY_CHARS {
        return Err(StoreError::BadRequest(
            "invalid_ticket_body",
            format!("message body must be at most {MAX_BODY_CHARS} characters"),
        ));
    }
    Ok(cleaned)
}

fn clean_meta_field(raw: &str, max_chars: usize) -> String {
    raw.replace(['\0', '\r', '\n'], " ")
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

fn redact_secret_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input.replace('\0', "");
    // Iteratively mask Bearer tokens
    while let Some(idx) = find_ascii_case_insensitive(&rest, "bearer ") {
        let after = idx + 7;
        out.push_str(&rest[..after]);
        out.push_str("[REDACTED]");
        let mut end = after;
        let bytes = rest.as_bytes();
        while end < bytes.len()
            && !matches!(
                bytes[end],
                b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b',' | b';' | b')'
            )
        {
            end += 1;
        }
        rest = rest[end..].to_string();
    }
    out.push_str(&rest);

    // Mask key=value or "key":"value" patterns line by line
    let mut final_out = String::with_capacity(out.len());
    for line in out.split_inclusive('\n') {
        final_out.push_str(&redact_line_kv(line));
    }
    final_out
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let n_len = needle.len();
    if n_len == 0 || haystack.len() < n_len {
        return None;
    }
    let needle_b = needle.as_bytes();
    let hay_b = haystack.as_bytes();
    for i in 0..=hay_b.len() - n_len {
        if haystack.is_char_boundary(i)
            && haystack.is_char_boundary(i + n_len)
            && hay_b[i..i + n_len].eq_ignore_ascii_case(needle_b)
        {
            return Some(i);
        }
    }
    None
}

fn redact_line_kv(line: &str) -> String {
    let mut current = line.to_string();
    for key in ["password", "token", "secret", "authorization"] {
        let mut rebuilt = String::with_capacity(current.len());
        let mut cursor = 0;
        let bytes = current.as_bytes();
        while cursor < bytes.len() {
            if let Some(rel) = find_ascii_case_insensitive(&current[cursor..], key) {
                let start = cursor + rel;
                let key_end = start + key.len();
                let prev_ok = start == 0
                    || !bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b'_';
                if !prev_ok {
                    rebuilt.push_str(&current[cursor..key_end]);
                    cursor = key_end;
                    continue;
                }
                let mut pos = key_end;
                if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
                    pos += 1;
                }
                while pos < bytes.len() && bytes[pos] == b' ' {
                    pos += 1;
                }
                if pos < bytes.len() && matches!(bytes[pos], b'=' | b':') {
                    pos += 1;
                    while pos < bytes.len() && bytes[pos] == b' ' {
                        pos += 1;
                    }
                    let quoted = pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'');
                    if quoted {
                        let q = bytes[pos];
                        pos += 1;
                        rebuilt.push_str(&current[cursor..pos]);
                        rebuilt.push_str("[REDACTED]");
                        while pos < bytes.len() && bytes[pos] != q && bytes[pos] != b'\n' {
                            pos += 1;
                        }
                        cursor = pos;
                    } else {
                        rebuilt.push_str(&current[cursor..pos]);
                        rebuilt.push_str("[REDACTED]");
                        while pos < bytes.len()
                            && !matches!(
                                bytes[pos],
                                b' ' | b'\t' | b'\r' | b'\n' | b',' | b';' | b'&' | b'"' | b'\''
                            )
                        {
                            pos += 1;
                        }
                        cursor = pos;
                    }
                    continue;
                }
                rebuilt.push_str(&current[cursor..key_end]);
                cursor = key_end;
            } else {
                rebuilt.push_str(&current[cursor..]);
                cursor = bytes.len();
            }
        }
        current = rebuilt;
    }
    current
}

fn sanitize_diagnostics_json(raw: &str) -> StoreResult<String> {
    let cleaned = raw.replace('\0', "").trim().to_string();
    if cleaned.len() > MAX_DIAGNOSTICS_JSON_BYTES {
        return Err(StoreError::BadRequest(
            "diagnostics_too_large",
            format!("diagnostics JSON must be at most {MAX_DIAGNOSTICS_JSON_BYTES} bytes"),
        ));
    }
    Ok(cleaned)
}

pub fn sanitize_diagnostics_log(raw: &str) -> String {
    let redacted = redact_secret_tokens(raw.trim());
    if redacted.is_empty() {
        return String::new();
    }
    if redacted.len() <= MAX_DIAGNOSTICS_LOG_BYTES {
        return redacted;
    }
    let prefix = "[truncated]\n";
    let keep = MAX_DIAGNOSTICS_LOG_BYTES.saturating_sub(prefix.len());
    let mut start = redacted.len().saturating_sub(keep);
    while start < redacted.len() && !redacted.is_char_boundary(start) {
        start += 1;
    }
    format!("{prefix}{}", &redacted[start..])
}

fn detect_image_magic(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("image/png", "png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(("image/gif", "gif"));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    None
}

fn sanitize_attachment_filename(raw: Option<&str>, fallback_ext: &str) -> String {
    let base = raw
        .unwrap_or("")
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '\'' | '<' | '>' | '?' | '*' | '|' | ':'))
        .collect::<String>();
    let trimmed: String = base.trim().chars().take(80).collect();
    if trimmed.is_empty() {
        format!("image.{fallback_ext}")
    } else {
        trimmed
    }
}

fn prepare_attachments(inputs: Vec<TicketAttachmentInput>) -> StoreResult<Vec<PreparedAttachment>> {
    if inputs.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(StoreError::BadRequest(
            "too_many_attachments",
            format!("at most {MAX_ATTACHMENTS_PER_MESSAGE} attachments per message"),
        ));
    }
    let mut out = Vec::with_capacity(inputs.len());
    for item in inputs {
        let _declared_mime = item.mime_type.as_deref();
        let mut b64 = item.data_base64.trim();
        if let Some(rest) = b64.strip_prefix("data:")
            && let Some((_meta, payload)) = rest.split_once(";base64,")
        {
            b64 = payload.trim();
        }
        let compact: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        if compact.is_empty() {
            return Err(StoreError::BadRequest(
                "invalid_attachment",
                "attachment data is empty".into(),
            ));
        }
        // Reject wildly oversized base64 strings before decoding
        if compact.len() > MAX_ATTACHMENT_BYTES * 2 {
            return Err(StoreError::BadRequest(
                "attachment_too_large",
                format!("attachment exceeds {MAX_ATTACHMENT_BYTES} bytes limit"),
            ));
        }
        let decoded = BASE64.decode(compact.as_bytes()).map_err(|_| {
            StoreError::BadRequest("invalid_attachment", "invalid base64 attachment data".into())
        })?;
        if decoded.is_empty() {
            return Err(StoreError::BadRequest(
                "invalid_attachment",
                "attachment data is empty".into(),
            ));
        }
        if decoded.len() > MAX_ATTACHMENT_BYTES {
            return Err(StoreError::BadRequest(
                "attachment_too_large",
                format!("attachment exceeds {MAX_ATTACHMENT_BYTES} bytes limit"),
            ));
        }
        let (mime_type, ext) = detect_image_magic(&decoded).ok_or_else(|| {
            StoreError::BadRequest(
                "unsupported_attachment_type",
                "only PNG, JPEG, GIF, and WebP images are supported".into(),
            )
        })?;
        let filename = sanitize_attachment_filename(item.filename.as_deref(), ext);
        out.push(PreparedAttachment {
            filename,
            mime_type,
            data: decoded,
        });
    }
    Ok(out)
}

fn make_preview(raw: &str) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (i, ch) in collapsed.chars().enumerate() {
        if i >= 120 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn sender_display_name(u: &VerifiedUser) -> String {
    let d = u.display_name.trim();
    if d.is_empty() {
        u.username.clone()
    } else {
        d.to_string()
    }
}

fn load_attachments_by_message(
    conn: &Connection,
    ticket_id: &str,
) -> StoreResult<HashMap<String, Vec<TicketAttachmentView>>> {
    let mut stmt = conn.prepare(
        "SELECT id, message_id, filename, mime_type, size_bytes, created_at
         FROM support_ticket_attachments
         WHERE ticket_id = ?1
         ORDER BY created_at ASC, id ASC",
    )?;
    let mut map: HashMap<String, Vec<TicketAttachmentView>> = HashMap::new();
    let rows = stmt.query_map([ticket_id], |r| {
        Ok((
            r.get::<_, String>(1)?,
            TicketAttachmentView {
                id: r.get(0)?,
                filename: r.get(2)?,
                mime_type: r.get(3)?,
                size_bytes: r.get(4)?,
                created_at: r.get(5)?,
            },
        ))
    })?;
    for row in rows {
        let (msg_id, att) = row?;
        map.entry(msg_id).or_default().push(att);
    }
    Ok(map)
}

fn load_messages(
    conn: &Connection,
    ticket_id: &str,
    include_internal: bool,
) -> StoreResult<Vec<TicketMessageView>> {
    let mut att_map = load_attachments_by_message(conn, ticket_id)?;
    let sql = if include_internal {
        "SELECT id, ticket_id, sender_id, sender_role, sender_name, body, is_internal, created_at
         FROM support_ticket_messages
         WHERE ticket_id = ?1
         ORDER BY created_at ASC, id ASC"
    } else {
        "SELECT id, ticket_id, sender_id, sender_role, sender_name, body, is_internal, created_at
         FROM support_ticket_messages
         WHERE ticket_id = ?1 AND is_internal = 0
         ORDER BY created_at ASC, id ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let mut out = Vec::new();
    let rows = stmt.query_map([ticket_id], |r| {
        let id: String = r.get(0)?;
        Ok(TicketMessageView {
            id,
            ticket_id: r.get(1)?,
            sender_id: r.get(2)?,
            sender_role: r.get(3)?,
            sender_name: r.get(4)?,
            body: r.get(5)?,
            is_internal: r.get::<_, i64>(6)? != 0,
            created_at: r.get(7)?,
            attachments: Vec::new(),
        })
    })?;
    for row in rows {
        let mut msg = row?;
        if let Some(atts) = att_map.remove(&msg.id) {
            msg.attachments = atts;
        }
        out.push(msg);
    }
    Ok(out)
}

fn latest_public_preview(conn: &Connection, ticket_id: &str) -> StoreResult<String> {
    let body: Option<String> = conn
        .query_row(
            "SELECT body FROM support_ticket_messages
             WHERE ticket_id = ?1 AND is_internal = 0
             ORDER BY created_at DESC, id DESC
             LIMIT 1",
            [ticket_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(body.map(|b| make_preview(&b)).unwrap_or_default())
}

fn fetch_user_ticket_summary(conn: &Connection, ticket_id: &str) -> StoreResult<TicketSummary> {
    let row = conn
        .query_row(
            "SELECT id, ticket_no, category, status, priority, subject,
                    client_platform, client_version, client_os,
                    (length(diagnostics_json) > 0 OR length(diagnostics_log) > 0),
                    last_message_at, last_reply_by, user_unread, closed_at, created_at, updated_at
             FROM support_tickets
             WHERE id = ?1",
            [ticket_id],
            |r| {
                Ok(TicketSummary {
                    id: r.get(0)?,
                    ticket_no: r.get(1)?,
                    category: r.get(2)?,
                    status: r.get(3)?,
                    priority: r.get(4)?,
                    subject: r.get(5)?,
                    client_platform: r.get(6)?,
                    client_version: r.get(7)?,
                    client_os: r.get(8)?,
                    has_diagnostics: r.get::<_, i64>(9)? != 0,
                    last_message_at: r.get(10)?,
                    last_message_preview: String::new(),
                    last_reply_by: r.get(11)?,
                    user_unread: r.get(12)?,
                    closed_at: r.get(13)?,
                    created_at: r.get(14)?,
                    updated_at: r.get(15)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("not_found", "ticket not found".into()))?;
    let mut summary = row;
    summary.last_message_preview = latest_public_preview(conn, &summary.id)?;
    Ok(summary)
}

fn compute_ticket_stats_tx(conn: &Connection) -> StoreResult<TicketStats> {
    let mut stats = TicketStats::default();
    let mut stmt = conn.prepare(
        "SELECT status, COUNT(*), COALESCE(SUM(CASE WHEN admin_unread > 0 THEN 1 ELSE 0 END), 0)
         FROM support_tickets
         GROUP BY status",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
    })?;
    for row in rows {
        let (st, cnt, unread) = row?;
        stats.unread += unread;
        match st.as_str() {
            "open" => stats.open = cnt,
            "in_progress" => stats.in_progress = cnt,
            "waiting_user" => stats.waiting_user = cnt,
            "resolved" => stats.resolved = cnt,
            "closed" => stats.closed = cnt,
            _ => {}
        }
    }
    stats.active = stats.open + stats.in_progress + stats.waiting_user;
    Ok(stats)
}

fn fetch_admin_ticket_summary(
    conn: &Connection,
    ticket_id: &str,
    now: i64,
) -> StoreResult<(AdminTicketSummary, String, String)> {
    let row = conn
        .query_row(
            "SELECT t.id, t.ticket_no, t.user_id, u.username, u.display_name, u.email, u.role,
                    t.category, t.status, t.priority, t.subject,
                    t.client_platform, t.client_version, t.client_os,
                    t.diagnostics_json, t.diagnostics_log,
                    t.last_message_at, t.last_reply_by, t.user_unread, t.admin_unread,
                    t.closed_at, t.closed_by, t.created_at, t.updated_at
             FROM support_tickets t
             JOIN users u ON u.id = t.user_id
             WHERE t.id = ?1",
            [ticket_id],
            |r| {
                let diag_json: String = r.get(14)?;
                let diag_log: String = r.get(15)?;
                Ok((
                    r.get::<_, String>(6)?,
                    AdminTicketSummary {
                        id: r.get(0)?,
                        ticket_no: r.get(1)?,
                        user_id: r.get(2)?,
                        username: r.get(3)?,
                        display_name: r.get(4)?,
                        email: r.get(5)?,
                        plan_name: String::new(),
                        plan_badge: String::new(),
                        category: r.get(7)?,
                        status: r.get(8)?,
                        priority: r.get(9)?,
                        subject: r.get(10)?,
                        client_platform: r.get(11)?,
                        client_version: r.get(12)?,
                        client_os: r.get(13)?,
                        has_diagnostics: !diag_json.is_empty() || !diag_log.is_empty(),
                        last_message_at: r.get(16)?,
                        last_message_preview: String::new(),
                        last_reply_by: r.get(17)?,
                        user_unread: r.get(18)?,
                        admin_unread: r.get(19)?,
                        closed_at: r.get(20)?,
                        closed_by: r.get(21)?,
                        created_at: r.get(22)?,
                        updated_at: r.get(23)?,
                    },
                    diag_json,
                    diag_log,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("not_found", "ticket not found".into()))?;
    let (role, mut summary, diag_json, diag_log) = row;
    let badge = resolve_user_badge_tx(conn, &summary.user_id, &role, now)?;
    summary.plan_name = badge.plan_name;
    summary.plan_badge = badge.plan_badge;
    summary.last_message_preview = latest_public_preview(conn, &summary.id)?;
    Ok((summary, diag_json, diag_log))
}

fn insert_attachments_tx(
    conn: &Connection,
    ticket_id: &str,
    message_id: &str,
    now: i64,
    attachments: Vec<PreparedAttachment>,
) -> StoreResult<Vec<TicketAttachmentView>> {
    let mut views = Vec::with_capacity(attachments.len());
    for att in attachments {
        let id = Uuid::new_v4().to_string();
        let size_bytes = att.data.len() as i64;
        conn.execute(
            "INSERT INTO support_ticket_attachments
             (id, ticket_id, message_id, filename, mime_type, size_bytes, data, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                ticket_id,
                message_id,
                att.filename,
                att.mime_type,
                size_bytes,
                att.data,
                now
            ],
        )?;
        views.push(TicketAttachmentView {
            id,
            filename: att.filename,
            mime_type: att.mime_type.to_string(),
            size_bytes,
            created_at: now,
        });
    }
    Ok(views)
}

impl Store {
    pub async fn create_ticket(
        &self,
        user: VerifiedUser,
        params: CreateTicketParams,
    ) -> StoreResult<TicketDetail> {
        let category = validate_category(&params.category)?;
        let subject = validate_subject(&params.subject)?;
        let body = validate_body(&params.body, false)?;
        let client_platform = clean_meta_field(&params.client_platform, 64);
        let client_version = clean_meta_field(&params.client_version, 64);
        let client_os = clean_meta_field(&params.client_os, 64);
        let diagnostics_json = sanitize_diagnostics_json(&params.diagnostics_json)?;
        let diagnostics_log = sanitize_diagnostics_log(&params.diagnostics_log);
        let attachments = prepare_attachments(params.attachments)?;

        self.db_task(move |conn| {
            let now = now_secs();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

            let active_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM support_tickets
                 WHERE user_id = ?1 AND status NOT IN ('resolved', 'closed')",
                [&user.user_id],
                |r| r.get(0),
            )?;
            if active_count >= MAX_ACTIVE_TICKETS_PER_USER {
                return Err(StoreError::BadRequest(
                    "ticket_limit_reached",
                    format!("at most {MAX_ACTIVE_TICKETS_PER_USER} active tickets allowed"),
                ));
            }

            let window_start = now.saturating_sub(RATE_WINDOW_SECS);
            let recent_creates: i64 = tx.query_row(
                "SELECT COUNT(*) FROM support_tickets
                 WHERE user_id = ?1 AND created_at >= ?2",
                params![user.user_id, window_start],
                |r| r.get(0),
            )?;
            if recent_creates >= MAX_TICKET_CREATES_PER_WINDOW {
                return Err(StoreError::BadRequest(
                    "rate_limited",
                    "too many tickets created recently, please try again later".into(),
                ));
            }

            let ticket_no: i64 = tx.query_row(
                "SELECT COALESCE(MAX(ticket_no), 1000) + 1 FROM support_tickets",
                [],
                |r| r.get(0),
            )?;
            let ticket_id = Uuid::new_v4().to_string();
            let msg_id = Uuid::new_v4().to_string();
            let sender_name = sender_display_name(&user);
            let has_diagnostics = !diagnostics_json.is_empty() || !diagnostics_log.is_empty();

            tx.execute(
                "INSERT INTO support_tickets (
                    id, ticket_no, user_id, category, status, priority, subject,
                    client_platform, client_version, client_os,
                    diagnostics_json, diagnostics_log,
                    last_message_at, last_reply_by, user_unread, admin_unread,
                    closed_at, closed_by, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, 'open', 'normal', ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'user', 0, 1, NULL, NULL, ?11, ?11)",
                params![
                    ticket_id,
                    ticket_no,
                    user.user_id,
                    category,
                    subject,
                    client_platform,
                    client_version,
                    client_os,
                    diagnostics_json,
                    diagnostics_log,
                    now
                ],
            )?;

            tx.execute(
                "INSERT INTO support_ticket_messages
                 (id, ticket_id, sender_id, sender_role, sender_name, body, is_internal, created_at)
                 VALUES (?1, ?2, ?3, 'user', ?4, ?5, 0, ?6)",
                params![msg_id, ticket_id, user.user_id, sender_name, body, now],
            )?;

            let att_views = insert_attachments_tx(&tx, &ticket_id, &msg_id, now, attachments)?;
            tx.commit()?;

            let preview = make_preview(&body);
            Ok(TicketDetail {
                summary: TicketSummary {
                    id: ticket_id.clone(),
                    ticket_no,
                    category: category.to_string(),
                    status: "open".to_string(),
                    priority: "normal".to_string(),
                    subject,
                    client_platform,
                    client_version,
                    client_os,
                    has_diagnostics,
                    last_message_at: now,
                    last_message_preview: preview,
                    last_reply_by: "user".to_string(),
                    user_unread: 0,
                    closed_at: None,
                    created_at: now,
                    updated_at: now,
                },
                diagnostics_json,
                diagnostics_log,
                messages: vec![TicketMessageView {
                    id: msg_id,
                    ticket_id,
                    sender_id: Some(user.user_id),
                    sender_role: "user".to_string(),
                    sender_name,
                    body,
                    is_internal: false,
                    created_at: now,
                    attachments: att_views,
                }],
            })
        })
        .await
    }

    pub async fn get_user_ticket_summary(&self, user_id: String) -> StoreResult<TicketUnreadSummary> {
        self.db_task(move |conn| {
            let unread_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM support_tickets WHERE user_id = ?1 AND user_unread > 0",
                [&user_id],
                |r| r.get(0),
            )?;
            let open_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM support_tickets WHERE user_id = ?1 AND status NOT IN ('resolved', 'closed')",
                [&user_id],
                |r| r.get(0),
            )?;
            Ok(TicketUnreadSummary {
                unread_count,
                open_count,
            })
        })
        .await
    }

    pub async fn list_user_tickets(
        &self,
        user_id: String,
        filter: TicketListFilter,
    ) -> StoreResult<TicketListResponse> {
        self.db_task(move |conn| {
            let unread_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM support_tickets WHERE user_id = ?1 AND user_unread > 0",
                [&user_id],
                |r| r.get(0),
            )?;
            let open_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM support_tickets WHERE user_id = ?1 AND status NOT IN ('resolved', 'closed')",
                [&user_id],
                |r| r.get(0),
            )?;

            let mut stmt = conn.prepare(
                "SELECT t.id, t.ticket_no, t.category, t.status, t.priority, t.subject,
                        t.client_platform, t.client_version, t.client_os,
                        (length(t.diagnostics_json) > 0 OR length(t.diagnostics_log) > 0),
                        t.last_message_at,
                        COALESCE((
                            SELECT m.body FROM support_ticket_messages m
                            WHERE m.ticket_id = t.id AND m.is_internal = 0
                            ORDER BY m.created_at DESC, m.id DESC LIMIT 1
                        ), ''),
                        t.last_reply_by, t.user_unread, t.closed_at, t.created_at, t.updated_at
                 FROM support_tickets t
                 WHERE t.user_id = ?1
                 ORDER BY t.last_message_at DESC, t.created_at DESC",
            )?;
            let rows = stmt.query_map([&user_id], |r| {
                let raw_preview: String = r.get(11)?;
                Ok(TicketSummary {
                    id: r.get(0)?,
                    ticket_no: r.get(1)?,
                    category: r.get(2)?,
                    status: r.get(3)?,
                    priority: r.get(4)?,
                    subject: r.get(5)?,
                    client_platform: r.get(6)?,
                    client_version: r.get(7)?,
                    client_os: r.get(8)?,
                    has_diagnostics: r.get::<_, i64>(9)? != 0,
                    last_message_at: r.get(10)?,
                    last_message_preview: make_preview(&raw_preview),
                    last_reply_by: r.get(12)?,
                    user_unread: r.get(13)?,
                    closed_at: r.get(14)?,
                    created_at: r.get(15)?,
                    updated_at: r.get(16)?,
                })
            })?;

            let status_filter = filter.status.as_deref().map(str::trim);
            let q_lc = filter
                .query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);

            let mut matched = Vec::new();
            for row in rows {
                let item = row?;
                if let Some(st) = status_filter {
                    let ok = match st {
                        "all" | "" => true,
                        "active" => !matches!(item.status.as_str(), "resolved" | "closed"),
                        "resolved_or_closed" => matches!(item.status.as_str(), "resolved" | "closed"),
                        other => item.status == other,
                    };
                    if !ok {
                        continue;
                    }
                }
                if let Some(q) = &q_lc {
                    let no_str = item.ticket_no.to_string();
                    let matches_q = item.subject.to_ascii_lowercase().contains(q)
                        || item.last_message_preview.to_ascii_lowercase().contains(q)
                        || no_str.contains(q);
                    if !matches_q {
                        continue;
                    }
                }
                matched.push(item);
            }
            let total = matched.len();
            let limit = filter.limit.unwrap_or(50).clamp(1, 200);
            let tickets = matched
                .into_iter()
                .skip(filter.offset)
                .take(limit)
                .collect();

            Ok(TicketListResponse {
                tickets,
                total,
                unread_count,
                open_count,
            })
        })
        .await
    }

    pub async fn get_user_ticket_detail(
        &self,
        user_id: String,
        ticket_id: String,
    ) -> StoreResult<TicketDetail> {
        self.db_task(move |conn| {
            let row = conn
                .query_row(
                    "SELECT id, diagnostics_json, diagnostics_log FROM support_tickets WHERE id = ?1 AND user_id = ?2",
                    params![ticket_id, user_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("not_found", "ticket not found".into()))?;
            let (id, diagnostics_json, diagnostics_log) = row;
            let summary = fetch_user_ticket_summary(conn, &id)?;
            let messages = load_messages(conn, &id, false)?;
            Ok(TicketDetail {
                summary,
                diagnostics_json,
                diagnostics_log,
                messages,
            })
        })
        .await
    }

    pub async fn reply_user_ticket(
        &self,
        user: VerifiedUser,
        ticket_id: String,
        params: ReplyTicketParams,
    ) -> StoreResult<TicketReplyResult> {
        let attachments = prepare_attachments(params.attachments)?;
        let body = validate_body(&params.body, !attachments.is_empty())?;
        let attach_count = attachments.len() as i64;

        self.db_task(move |conn| {
            let now = now_secs();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur_status: String = tx
                .query_row(
                    "SELECT status FROM support_tickets WHERE id = ?1 AND user_id = ?2",
                    params![ticket_id, user.user_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("not_found", "ticket not found".into()))?;

            if cur_status == "closed" {
                return Err(StoreError::BadRequest(
                    "ticket_closed",
                    "ticket is closed; please create a new ticket or wait for support".into(),
                ));
            }

            let window_start = now.saturating_sub(RATE_WINDOW_SECS);
            let recent_replies: i64 = tx.query_row(
                "SELECT COUNT(*) FROM support_ticket_messages
                 WHERE sender_id = ?1 AND sender_role = 'user' AND created_at >= ?2",
                params![user.user_id, window_start],
                |r| r.get(0),
            )?;
            if recent_replies >= MAX_USER_REPLIES_PER_WINDOW {
                return Err(StoreError::BadRequest(
                    "rate_limited",
                    "too many ticket replies sent recently, please try again later".into(),
                ));
            }

            if attach_count > 0 {
                let existing_att: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM support_ticket_attachments WHERE ticket_id = ?1",
                    [&ticket_id],
                    |r| r.get(0),
                )?;
                if existing_att + attach_count > MAX_ATTACHMENTS_PER_TICKET {
                    return Err(StoreError::BadRequest(
                        "too_many_attachments",
                        format!("ticket attachment limit ({MAX_ATTACHMENTS_PER_TICKET}) exceeded"),
                    ));
                }
            }

            let next_status = if matches!(cur_status.as_str(), "waiting_user" | "resolved") {
                "open"
            } else {
                cur_status.as_str()
            };

            let msg_id = Uuid::new_v4().to_string();
            let sender_name = sender_display_name(&user);

            tx.execute(
                "INSERT INTO support_ticket_messages
                 (id, ticket_id, sender_id, sender_role, sender_name, body, is_internal, created_at)
                 VALUES (?1, ?2, ?3, 'user', ?4, ?5, 0, ?6)",
                params![msg_id, ticket_id, user.user_id, sender_name, body, now],
            )?;
            let att_views = insert_attachments_tx(&tx, &ticket_id, &msg_id, now, attachments)?;

            if next_status == "open" && cur_status != "open" {
                tx.execute(
                    "UPDATE support_tickets
                     SET status = 'open', closed_at = NULL, closed_by = NULL,
                         last_message_at = ?2, last_reply_by = 'user',
                         user_unread = 0, admin_unread = admin_unread + 1, updated_at = ?2
                     WHERE id = ?1",
                    params![ticket_id, now],
                )?;
            } else {
                tx.execute(
                    "UPDATE support_tickets
                     SET last_message_at = ?2, last_reply_by = 'user',
                         user_unread = 0, admin_unread = admin_unread + 1, updated_at = ?2
                     WHERE id = ?1",
                    params![ticket_id, now],
                )?;
            }

            tx.commit()?;

            let summary = fetch_user_ticket_summary(conn, &ticket_id)?;
            Ok(TicketReplyResult {
                ticket: summary,
                message: TicketMessageView {
                    id: msg_id,
                    ticket_id,
                    sender_id: Some(user.user_id),
                    sender_role: "user".to_string(),
                    sender_name,
                    body,
                    is_internal: false,
                    created_at: now,
                    attachments: att_views,
                },
            })
        })
        .await
    }

    pub async fn update_user_ticket_status(
        &self,
        user: VerifiedUser,
        ticket_id: String,
        status: String,
    ) -> StoreResult<TicketSummary> {
        let target = match status.trim().to_ascii_lowercase().as_str() {
            "resolved" => "resolved",
            "open" => "open",
            _ => {
                return Err(StoreError::BadRequest(
                    "invalid_ticket_status",
                    "users can only set ticket status to resolved or open".into(),
                ));
            }
        };

        self.db_task(move |conn| {
            let now = now_secs();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur_status: String = tx
                .query_row(
                    "SELECT status FROM support_tickets WHERE id = ?1 AND user_id = ?2",
                    params![ticket_id, user.user_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("not_found", "ticket not found".into()))?;

            if cur_status == "closed" && target == "open" {
                return Err(StoreError::BadRequest(
                    "ticket_closed",
                    "closed ticket cannot be reopened by user".into(),
                ));
            }

            if target == "resolved" {
                tx.execute(
                    "UPDATE support_tickets
                     SET status = 'resolved', closed_at = COALESCE(closed_at, ?2),
                         closed_by = COALESCE(closed_by, ?3), user_unread = 0, updated_at = ?2
                     WHERE id = ?1",
                    params![ticket_id, now, user.user_id],
                )?;
            } else {
                tx.execute(
                    "UPDATE support_tickets
                     SET status = 'open', closed_at = NULL, closed_by = NULL,
                         admin_unread = admin_unread + 1, updated_at = ?2
                     WHERE id = ?1",
                    params![ticket_id, now],
                )?;
            }
            tx.commit()?;
            fetch_user_ticket_summary(conn, &ticket_id)
        })
        .await
    }

    pub async fn mark_user_ticket_read(
        &self,
        user_id: String,
        ticket_id: String,
    ) -> StoreResult<i64> {
        self.db_task(move |conn| {
            let changed = conn.execute(
                "UPDATE support_tickets SET user_unread = 0 WHERE id = ?1 AND user_id = ?2",
                params![ticket_id, user_id],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound("not_found", "ticket not found".into()));
            }
            let unread_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM support_tickets WHERE user_id = ?1 AND user_unread > 0",
                [&user_id],
                |r| r.get(0),
            )?;
            Ok(unread_count)
        })
        .await
    }

    pub async fn get_ticket_attachment_for_user(
        &self,
        user_id: String,
        ticket_id: String,
        att_id: String,
    ) -> StoreResult<TicketAttachmentBlob> {
        self.db_task(move |conn| {
            conn.query_row(
                "SELECT a.filename, a.mime_type, a.data
                 FROM support_ticket_attachments a
                 JOIN support_tickets t ON t.id = a.ticket_id
                 JOIN support_ticket_messages m ON m.id = a.message_id
                 WHERE a.id = ?1 AND a.ticket_id = ?2 AND t.user_id = ?3 AND m.is_internal = 0",
                params![att_id, ticket_id, user_id],
                |r| {
                    Ok(TicketAttachmentBlob {
                        filename: r.get(0)?,
                        mime_type: r.get(1)?,
                        data: r.get(2)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("not_found", "attachment not found".into()))
        })
        .await
    }

    pub async fn get_admin_ticket_stats(&self) -> StoreResult<TicketStats> {
        self.db_task(|conn| compute_ticket_stats_tx(conn)).await
    }

    pub async fn list_admin_tickets(
        &self,
        filter: AdminTicketListFilter,
    ) -> StoreResult<AdminTicketListResponse> {
        self.db_task(move |conn| {
            let now = now_secs();
            let stats = compute_ticket_stats_tx(conn)?;
            let mut stmt = conn.prepare(
                "SELECT t.id, t.ticket_no, t.user_id, u.username, u.display_name, u.email, u.role,
                        t.category, t.status, t.priority, t.subject,
                        t.client_platform, t.client_version, t.client_os,
                        (length(t.diagnostics_json) > 0 OR length(t.diagnostics_log) > 0),
                        t.last_message_at,
                        COALESCE((
                            SELECT m.body FROM support_ticket_messages m
                            WHERE m.ticket_id = t.id AND m.is_internal = 0
                            ORDER BY m.created_at DESC, m.id DESC LIMIT 1
                        ), ''),
                        t.last_reply_by, t.user_unread, t.admin_unread,
                        t.closed_at, t.closed_by, t.created_at, t.updated_at
                 FROM support_tickets t
                 JOIN users u ON u.id = t.user_id
                 ORDER BY CASE WHEN t.admin_unread > 0 THEN 0 ELSE 1 END ASC,
                          t.last_message_at DESC, t.created_at DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                let raw_preview: String = r.get(16)?;
                Ok((
                    r.get::<_, String>(6)?,
                    AdminTicketSummary {
                        id: r.get(0)?,
                        ticket_no: r.get(1)?,
                        user_id: r.get(2)?,
                        username: r.get(3)?,
                        display_name: r.get(4)?,
                        email: r.get(5)?,
                        plan_name: String::new(),
                        plan_badge: String::new(),
                        category: r.get(7)?,
                        status: r.get(8)?,
                        priority: r.get(9)?,
                        subject: r.get(10)?,
                        client_platform: r.get(11)?,
                        client_version: r.get(12)?,
                        client_os: r.get(13)?,
                        has_diagnostics: r.get::<_, i64>(14)? != 0,
                        last_message_at: r.get(15)?,
                        last_message_preview: make_preview(&raw_preview),
                        last_reply_by: r.get(17)?,
                        user_unread: r.get(18)?,
                        admin_unread: r.get(19)?,
                        closed_at: r.get(20)?,
                        closed_by: r.get(21)?,
                        created_at: r.get(22)?,
                        updated_at: r.get(23)?,
                    },
                ))
            })?;

            let status_filter = filter.status.as_deref().map(str::trim);
            let category_filter = filter
                .category
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "all");
            let priority_filter = filter
                .priority
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "all");
            let q_lc = filter
                .query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);

            let mut matched_raw = Vec::new();
            for row in rows {
                let (role, item) = row?;
                if filter.unread_only && item.admin_unread == 0 {
                    continue;
                }
                if let Some(st) = status_filter {
                    let ok = match st {
                        "all" | "" => true,
                        "active" => !matches!(item.status.as_str(), "resolved" | "closed"),
                        other => item.status == other,
                    };
                    if !ok {
                        continue;
                    }
                }
                if let Some(cat) = category_filter
                    && item.category != cat
                {
                    continue;
                }
                if let Some(pri) = priority_filter
                    && item.priority != pri
                {
                    continue;
                }
                if let Some(q) = &q_lc {
                    let no_str = item.ticket_no.to_string();
                    let matches_q = item.subject.to_ascii_lowercase().contains(q)
                        || item.username.to_ascii_lowercase().contains(q)
                        || item.display_name.to_ascii_lowercase().contains(q)
                        || item.email.to_ascii_lowercase().contains(q)
                        || item.last_message_preview.to_ascii_lowercase().contains(q)
                        || no_str.contains(q);
                    if !matches_q {
                        continue;
                    }
                }
                matched_raw.push((role, item));
            }

            let total = matched_raw.len();
            let limit = filter.limit.unwrap_or(50).clamp(1, 200);
            let mut badge_cache: HashMap<String, (String, String)> = HashMap::new();
            let mut tickets = Vec::with_capacity(matched_raw.len().min(limit));
            for (role, mut item) in matched_raw.into_iter().skip(filter.offset).take(limit) {
                let (plan_name, plan_badge) = if let Some(cached) = badge_cache.get(&item.user_id) {
                    cached.clone()
                } else {
                    let badge = resolve_user_badge_tx(conn, &item.user_id, &role, now)?;
                    let pair = (badge.plan_name, badge.plan_badge);
                    badge_cache.insert(item.user_id.clone(), pair.clone());
                    pair
                };
                item.plan_name = plan_name;
                item.plan_badge = plan_badge;
                tickets.push(item);
            }

            Ok(AdminTicketListResponse {
                tickets,
                total,
                stats,
            })
        })
        .await
    }

    pub async fn get_admin_ticket_detail(&self, ticket_id: String) -> StoreResult<AdminTicketDetail> {
        self.db_task(move |conn| {
            let now = now_secs();
            let (summary, diagnostics_json, diagnostics_log) =
                fetch_admin_ticket_summary(conn, &ticket_id, now)?;
            let messages = load_messages(conn, &ticket_id, true)?;
            Ok(AdminTicketDetail {
                summary,
                diagnostics_json,
                diagnostics_log,
                messages,
            })
        })
        .await
    }

    pub async fn reply_admin_ticket(
        &self,
        admin: VerifiedUser,
        ticket_id: String,
        params: AdminReplyTicketParams,
    ) -> StoreResult<AdminTicketReplyResult> {
        let attachments = prepare_attachments(params.attachments)?;
        let body = validate_body(&params.body, !attachments.is_empty())?;
        let attach_count = attachments.len() as i64;
        let explicit_status = match params.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Some(validate_status(s)?.to_string()),
            None => None,
        };
        let is_internal = params.is_internal;

        self.db_task(move |conn| {
            let now = now_secs();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cur_status: String = tx
                .query_row(
                    "SELECT status FROM support_tickets WHERE id = ?1",
                    [&ticket_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("not_found", "ticket not found".into()))?;

            if attach_count > 0 {
                let existing_att: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM support_ticket_attachments WHERE ticket_id = ?1",
                    [&ticket_id],
                    |r| r.get(0),
                )?;
                if existing_att + attach_count > MAX_ATTACHMENTS_PER_TICKET {
                    return Err(StoreError::BadRequest(
                        "too_many_attachments",
                        format!("ticket attachment limit ({MAX_ATTACHMENTS_PER_TICKET}) exceeded"),
                    ));
                }
            }

            let msg_id = Uuid::new_v4().to_string();
            let sender_name = sender_display_name(&admin);
            tx.execute(
                "INSERT INTO support_ticket_messages
                 (id, ticket_id, sender_id, sender_role, sender_name, body, is_internal, created_at)
                 VALUES (?1, ?2, ?3, 'admin', ?4, ?5, ?6, ?7)",
                params![
                    msg_id,
                    ticket_id,
                    admin.user_id,
                    sender_name,
                    body,
                    if is_internal { 1 } else { 0 },
                    now
                ],
            )?;
            let att_views = insert_attachments_tx(&tx, &ticket_id, &msg_id, now, attachments)?;

            let next_status = if let Some(s) = explicit_status {
                s
            } else if !is_internal && cur_status == "open" {
                "waiting_user".to_string()
            } else {
                cur_status
            };
            let is_closing = matches!(next_status.as_str(), "resolved" | "closed");

            if is_internal {
                if is_closing {
                    tx.execute(
                        "UPDATE support_tickets
                         SET status = ?2, closed_at = COALESCE(closed_at, ?3),
                             closed_by = COALESCE(closed_by, ?4), admin_unread = 0, updated_at = ?3
                         WHERE id = ?1",
                        params![ticket_id, next_status, now, admin.user_id],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE support_tickets
                         SET status = ?2, closed_at = NULL, closed_by = NULL,
                             admin_unread = 0, updated_at = ?3
                         WHERE id = ?1",
                        params![ticket_id, next_status, now],
                    )?;
                }
            } else if is_closing {
                tx.execute(
                    "UPDATE support_tickets
                     SET status = ?2, closed_at = COALESCE(closed_at, ?3),
                         closed_by = COALESCE(closed_by, ?4),
                         last_message_at = ?3, last_reply_by = 'admin',
                         user_unread = user_unread + 1, admin_unread = 0, updated_at = ?3
                     WHERE id = ?1",
                    params![ticket_id, next_status, now, admin.user_id],
                )?;
            } else {
                tx.execute(
                    "UPDATE support_tickets
                     SET status = ?2, closed_at = NULL, closed_by = NULL,
                         last_message_at = ?3, last_reply_by = 'admin',
                         user_unread = user_unread + 1, admin_unread = 0, updated_at = ?3
                     WHERE id = ?1",
                    params![ticket_id, next_status, now],
                )?;
            }

            tx.commit()?;

            let (summary, _, _) = fetch_admin_ticket_summary(conn, &ticket_id, now)?;
            let stats = compute_ticket_stats_tx(conn)?;
            Ok(AdminTicketReplyResult {
                ticket: summary,
                message: TicketMessageView {
                    id: msg_id,
                    ticket_id,
                    sender_id: Some(admin.user_id),
                    sender_role: "admin".to_string(),
                    sender_name,
                    body,
                    is_internal,
                    created_at: now,
                    attachments: att_views,
                },
                stats,
            })
        })
        .await
    }

    pub async fn update_admin_ticket(
        &self,
        admin: VerifiedUser,
        ticket_id: String,
        params: AdminUpdateTicketParams,
    ) -> StoreResult<AdminTicketSummary> {
        let next_status = match params.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Some(validate_status(s)?.to_string()),
            None => None,
        };
        let next_priority = match params.priority.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Some(validate_priority(s)?.to_string()),
            None => None,
        };
        let next_category = match params.category.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Some(validate_category(s)?.to_string()),
            None => None,
        };

        self.db_task(move |conn| {
            let now = now_secs();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row = tx
                .query_row(
                    "SELECT status, priority, category, closed_at, closed_by
                     FROM support_tickets WHERE id = ?1",
                    [&ticket_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, Option<i64>>(3)?,
                            r.get::<_, Option<String>>(4)?,
                        ))
                    },
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("not_found", "ticket not found".into()))?;
            let (cur_status, cur_priority, cur_category, cur_closed_at, cur_closed_by) = row;

            let status = next_status.unwrap_or(cur_status);
            let priority = next_priority.unwrap_or(cur_priority);
            let category = next_category.unwrap_or(cur_category);
            let (closed_at, closed_by) = if matches!(status.as_str(), "resolved" | "closed") {
                (
                    Some(cur_closed_at.unwrap_or(now)),
                    Some(cur_closed_by.unwrap_or_else(|| admin.user_id.clone())),
                )
            } else {
                (None, None)
            };

            tx.execute(
                "UPDATE support_tickets
                 SET status = ?2, priority = ?3, category = ?4,
                     closed_at = ?5, closed_by = ?6, updated_at = ?7
                 WHERE id = ?1",
                params![ticket_id, status, priority, category, closed_at, closed_by, now],
            )?;
            tx.commit()?;

            Ok(fetch_admin_ticket_summary(conn, &ticket_id, now)?.0)
        })
        .await
    }

    pub async fn mark_admin_ticket_read(&self, ticket_id: String) -> StoreResult<TicketStats> {
        self.db_task(move |conn| {
            let changed = conn.execute(
                "UPDATE support_tickets SET admin_unread = 0 WHERE id = ?1",
                [&ticket_id],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound("not_found", "ticket not found".into()));
            }
            compute_ticket_stats_tx(conn)
        })
        .await
    }

    pub async fn delete_admin_ticket(&self, ticket_id: String) -> StoreResult<i64> {
        self.db_task(move |conn| {
            let ticket_no: i64 = conn
                .query_row(
                    "SELECT ticket_no FROM support_tickets WHERE id = ?1",
                    [&ticket_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("not_found", "ticket not found".into()))?;
            conn.execute("DELETE FROM support_tickets WHERE id = ?1", [&ticket_id])?;
            Ok(ticket_no)
        })
        .await
    }

    pub async fn get_ticket_attachment_for_admin(
        &self,
        ticket_id: String,
        att_id: String,
    ) -> StoreResult<TicketAttachmentBlob> {
        self.db_task(move |conn| {
            conn.query_row(
                "SELECT filename, mime_type, data
                 FROM support_ticket_attachments
                 WHERE id = ?1 AND ticket_id = ?2",
                params![att_id, ticket_id],
                |r| {
                    Ok(TicketAttachmentBlob {
                        filename: r.get(0)?,
                        mime_type: r.get(1)?,
                        data: r.get(2)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("not_found", "attachment not found".into()))
        })
        .await
    }

    pub async fn list_active_admin_emails(&self) -> StoreResult<Vec<String>> {
        self.db_task(|conn| {
            let mut stmt = conn.prepare(
                "SELECT email FROM users
                 WHERE role = 'admin' AND disabled = 0 AND email != ''
                 ORDER BY created_at ASC",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            for row in rows {
                let raw = row?;
                let trimmed = raw.trim().to_string();
                if trimmed.is_empty() || validate_email(&trimmed).is_err() {
                    continue;
                }
                let lower = trimmed.to_ascii_lowercase();
                if seen.insert(lower) {
                    out.push(trimmed);
                    if out.len() >= 5 {
                        break;
                    }
                }
            }
            Ok(out)
        })
        .await
    }

    pub async fn get_ticket_owner_email(
        &self,
        ticket_id: String,
    ) -> StoreResult<Option<(String, String, String)>> {
        self.db_task(move |conn| {
            let row = conn
                .query_row(
                    "SELECT u.id, u.username, u.email
                     FROM support_tickets t
                     JOIN users u ON u.id = t.user_id
                     WHERE t.id = ?1 AND u.disabled = 0",
                    [&ticket_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?;
            Ok(row.and_then(|(id, username, email)| {
                let trimmed = email.trim().to_string();
                if !trimmed.is_empty() && validate_email(&trimmed).is_ok() {
                    Some((id, username, trimmed))
                } else {
                    None
                }
            }))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_passwords_and_truncates_utf8_cleanly() {
        let raw = "2026-12-15 INFO auth header Authorization: Bearer secret_jwt_12345\n\
                   token=abc999&password=\"p@ss w0rd\" secret: mysecret";
        let out = redact_secret_tokens(raw);
        assert!(!out.contains("secret_jwt_12345"));
        assert!(!out.contains("abc999"));
        assert!(!out.contains("p@ss w0rd"));
        assert!(!out.contains("mysecret"));
        assert!(out.contains("[REDACTED]"));

        let long_zh = "日志中文内容测试。".repeat(8000);
        let truncated = sanitize_diagnostics_log(&long_zh);
        assert!(truncated.starts_with("[truncated]\n"));
        assert!(truncated.len() <= MAX_DIAGNOSTICS_LOG_BYTES);
    }

    #[test]
    fn magic_byte_detection_rejects_non_images() {
        assert_eq!(
            detect_image_magic(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0]),
            Some(("image/png", "png"))
        );
        assert_eq!(detect_image_magic(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(("image/jpeg", "jpg")));
        assert_eq!(detect_image_magic(b"GIF89a..."), Some(("image/gif", "gif")));
        assert_eq!(
            detect_image_magic(b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            Some(("image/webp", "webp"))
        );
        assert_eq!(detect_image_magic(b"<svg></svg>"), None);
        assert_eq!(detect_image_magic(b"<!doctype html>"), None);
    }
}
