use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use rusqlite::Connection;

pub const SCHEMA_VERSION: i64 = 14;

pub fn open_and_migrate(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let db = Connection::open(path)?;
    migrate(&db, true)?;
    Ok(db)
}

pub fn open_memory() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    migrate(&db, false)?;
    Ok(db)
}

fn migrate(db: &Connection, wal: bool) -> Result<()> {
    db.busy_timeout(Duration::from_secs(5))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        bail!("database schema {version} is newer than this server");
    }
    db.execute_batch("PRAGMA foreign_keys = ON;")?;
    if wal {
        db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
    }
    if version < 1 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            CREATE TABLE fixed_codes (code INTEGER PRIMARY KEY, secret_hash BLOB NOT NULL, last_seen INTEGER NOT NULL);
            CREATE INDEX fixed_codes_last_seen ON fixed_codes (last_seen);
            PRAGMA user_version = 1; COMMIT;",
        )?;
    }
    if version < 2 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            ALTER TABLE fixed_codes ADD COLUMN prev_hash BLOB;
            CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);
            PRAGMA user_version = 2; COMMIT;",
        )?;
    }
    if version < 3 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            CREATE TABLE retired_codes (code INTEGER PRIMARY KEY, retired_at INTEGER NOT NULL);
            CREATE INDEX retired_codes_retired_at ON retired_codes (retired_at);
            PRAGMA user_version = 3; COMMIT;",
        )?;
    }
    if version < 4 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            CREATE TABLE users (
                id TEXT PRIMARY KEY,
                username TEXT NOT NULL UNIQUE COLLATE NOCASE,
                display_name TEXT NOT NULL DEFAULT '',
                email TEXT NOT NULL DEFAULT '',
                password_hash TEXT,
                role TEXT NOT NULL DEFAULT 'user',
                disabled INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                last_login_at INTEGER
            );

            CREATE TABLE oauth_identities (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                provider TEXT NOT NULL,
                provider_uid TEXT NOT NULL,
                provider_username TEXT NOT NULL DEFAULT '',
                provider_email TEXT NOT NULL DEFAULT '',
                avatar_url TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                UNIQUE(provider, provider_uid)
            );
            CREATE INDEX oauth_identities_user ON oauth_identities (user_id);

            CREATE TABLE user_sessions (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                token_hash BLOB NOT NULL UNIQUE,
                client_type TEXT NOT NULL,
                client_name TEXT NOT NULL DEFAULT '',
                ip TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                last_used_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );
            CREATE INDEX user_sessions_user ON user_sessions (user_id);
            CREATE INDEX user_sessions_expires ON user_sessions (expires_at);

            CREATE TABLE invite_codes (
                code TEXT PRIMARY KEY,
                created_by TEXT REFERENCES users(id) ON DELETE SET NULL,
                max_uses INTEGER NOT NULL DEFAULT 1,
                used_count INTEGER NOT NULL DEFAULT 0,
                expires_at INTEGER,
                note TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );

            CREATE TABLE device_groups (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                UNIQUE(user_id, name)
            );

            CREATE TABLE account_devices (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                group_id TEXT REFERENCES device_groups(id) ON DELETE SET NULL,
                device_token_hash BLOB NOT NULL UNIQUE,
                code INTEGER NOT NULL DEFAULT 0,
                hostname TEXT NOT NULL DEFAULT '',
                os TEXT NOT NULL DEFAULT '',
                alias TEXT NOT NULL DEFAULT '',
                host_key TEXT NOT NULL DEFAULT '',
                prefs_json TEXT NOT NULL DEFAULT '{}',
                created_at INTEGER NOT NULL,
                last_seen_at INTEGER NOT NULL
            );
            CREATE INDEX account_devices_user ON account_devices (user_id);
            CREATE INDEX account_devices_code ON account_devices (code);

            CREATE TABLE saved_devices (
                id TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                group_id TEXT REFERENCES device_groups(id) ON DELETE SET NULL,
                code INTEGER NOT NULL,
                alias TEXT NOT NULL DEFAULT '',
                host_name TEXT NOT NULL DEFAULT '',
                host_os TEXT NOT NULL DEFAULT '',
                host_key TEXT NOT NULL DEFAULT '',
                resume_token BLOB,
                prefs_json TEXT NOT NULL DEFAULT '{}',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                UNIQUE(user_id, code)
            );
            CREATE INDEX saved_devices_user ON saved_devices (user_id);

            CREATE TABLE settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE audit_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at INTEGER NOT NULL,
                actor_user_id TEXT,
                actor_username TEXT NOT NULL DEFAULT '',
                action TEXT NOT NULL,
                target TEXT NOT NULL DEFAULT '',
                ip TEXT NOT NULL DEFAULT '',
                detail TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX audit_logs_created ON audit_logs (created_at DESC);

            CREATE TABLE connection_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                host_code INTEGER NOT NULL,
                host_device_id TEXT,
                host_user_id TEXT,
                host_name TEXT NOT NULL DEFAULT '',
                controller_user_id TEXT,
                controller_name TEXT NOT NULL DEFAULT '',
                controller_ip TEXT NOT NULL DEFAULT '',
                same_account INTEGER NOT NULL DEFAULT 0,
                guest_throttled INTEGER NOT NULL DEFAULT 0,
                started_at INTEGER NOT NULL,
                ended_at INTEGER,
                relay_bytes INTEGER NOT NULL DEFAULT 0,
                file_bytes INTEGER NOT NULL DEFAULT 0,
                end_reason TEXT
            );
            CREATE INDEX connection_logs_started ON connection_logs (started_at DESC);
            CREATE INDEX connection_logs_host_user ON connection_logs (host_user_id, started_at DESC);
            CREATE INDEX connection_logs_ctrl_user ON connection_logs (controller_user_id, started_at DESC);

            PRAGMA user_version = 4;
            COMMIT;",
        )?;
    }
    if version < 5 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            CREATE INDEX IF NOT EXISTS audit_logs_action_created ON audit_logs (action, created_at DESC);
            CREATE INDEX IF NOT EXISTS audit_logs_actor_created ON audit_logs (actor_username, created_at DESC);
            CREATE INDEX IF NOT EXISTS audit_logs_ip_created ON audit_logs (ip, created_at DESC);
            CREATE INDEX IF NOT EXISTS connection_logs_code_started ON connection_logs (host_code, started_at DESC);
            CREATE INDEX IF NOT EXISTS connection_logs_ip_started ON connection_logs (controller_ip, started_at DESC);
            CREATE INDEX IF NOT EXISTS connection_logs_reason_started ON connection_logs (end_reason, started_at DESC);
            CREATE INDEX IF NOT EXISTS users_role_disabled_created ON users (role, disabled, created_at DESC);
            PRAGMA user_version = 5;
            COMMIT;",
        )?;
    }
    if version < 6 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            CREATE TABLE relay_nodes (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                region TEXT NOT NULL DEFAULT '',
                public_addr TEXT NOT NULL DEFAULT '',
                cert_fp TEXT NOT NULL DEFAULT '',
                token_hash BLOB NOT NULL UNIQUE,
                weight INTEGER NOT NULL DEFAULT 100,
                max_bandwidth_mbps INTEGER NOT NULL DEFAULT 0,
                max_sessions INTEGER NOT NULL DEFAULT 500,
                draining INTEGER NOT NULL DEFAULT 0,
                disabled INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'offline',
                version TEXT NOT NULL DEFAULT '',
                last_heartbeat_at INTEGER,
                created_at INTEGER NOT NULL
            );
            ALTER TABLE account_devices ADD COLUMN preferred_node_id TEXT REFERENCES relay_nodes(id) ON DELETE SET NULL;
            ALTER TABLE saved_devices ADD COLUMN preferred_node_id TEXT REFERENCES relay_nodes(id) ON DELETE SET NULL;
            ALTER TABLE connection_logs ADD COLUMN relay_node_id TEXT;
            ALTER TABLE connection_logs ADD COLUMN relay_node_name TEXT NOT NULL DEFAULT '';
            CREATE INDEX IF NOT EXISTS connection_logs_node_started ON connection_logs (relay_node_id, started_at DESC);
            PRAGMA user_version = 6;
            COMMIT;",
        )?;
    }
    if version < 7 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            ALTER TABLE users ADD COLUMN email_verified INTEGER NOT NULL DEFAULT 0;
            CREATE INDEX IF NOT EXISTS users_email ON users (email COLLATE NOCASE);

            CREATE TABLE email_verification_codes (
                id TEXT PRIMARY KEY,
                purpose TEXT NOT NULL,
                email TEXT NOT NULL COLLATE NOCASE,
                user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
                code_hash BLOB NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                ip TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL,
                used_at INTEGER
            );
            CREATE INDEX email_codes_lookup ON email_verification_codes (purpose, email COLLATE NOCASE, created_at DESC);
            CREATE INDEX email_codes_expires ON email_verification_codes (expires_at);

            CREATE TABLE email_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at INTEGER NOT NULL,
                purpose TEXT NOT NULL,
                to_email TEXT NOT NULL,
                from_email TEXT NOT NULL DEFAULT '',
                subject TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL,
                error_message TEXT NOT NULL DEFAULT '',
                user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
                username TEXT NOT NULL DEFAULT '',
                ip TEXT NOT NULL DEFAULT '',
                smtp_host TEXT NOT NULL DEFAULT '',
                duration_ms INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX email_logs_created ON email_logs (created_at DESC);
            CREATE INDEX email_logs_status_created ON email_logs (status, created_at DESC);
            CREATE INDEX email_logs_purpose_created ON email_logs (purpose, created_at DESC);
            CREATE INDEX email_logs_to_created ON email_logs (to_email COLLATE NOCASE, created_at DESC);

            PRAGMA user_version = 7;
            COMMIT;",
        )?;
    }
    if version < 8 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            ALTER TABLE account_devices ADD COLUMN machine_id TEXT NOT NULL DEFAULT '';
            CREATE INDEX IF NOT EXISTS account_devices_user_machine ON account_devices (user_id, machine_id);
            CREATE INDEX IF NOT EXISTS account_devices_user_host_key ON account_devices (user_id, host_key COLLATE NOCASE);
            PRAGMA user_version = 8;
            COMMIT;",
        )?;
    }
    if version < 9 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            CREATE INDEX IF NOT EXISTS connection_logs_session_id ON connection_logs (session_id);
            PRAGMA user_version = 9;
            COMMIT;",
        )?;
    }
    if version < 10 {
        db.execute_batch(
            r#"BEGIN IMMEDIATE;
            CREATE TABLE subscription_plans (
                id TEXT PRIMARY KEY,
                slug TEXT NOT NULL UNIQUE COLLATE NOCASE,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                badge TEXT NOT NULL DEFAULT '',
                price_cents INTEGER NOT NULL DEFAULT 0,
                currency TEXT NOT NULL DEFAULT 'CNY',
                billing_period TEXT NOT NULL DEFAULT 'monthly',
                duration_days INTEGER,
                max_owned_devices INTEGER,
                max_relay_kbps INTEGER,
                file_limit_mode TEXT NOT NULL DEFAULT 'inherit',
                file_limit_bytes INTEGER,
                max_concurrent_sessions INTEGER,
                features_json TEXT NOT NULL DEFAULT '[]',
                sort_order INTEGER NOT NULL DEFAULT 0,
                enabled INTEGER NOT NULL DEFAULT 1,
                is_default INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX subscription_plans_sort ON subscription_plans (sort_order ASC, created_at ASC);

            CREATE TABLE user_subscriptions (
                user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
                plan_id TEXT NOT NULL REFERENCES subscription_plans(id) ON DELETE RESTRICT,
                status TEXT NOT NULL DEFAULT 'active',
                started_at INTEGER NOT NULL,
                expires_at INTEGER,
                assigned_by TEXT REFERENCES users(id) ON DELETE SET NULL,
                note TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX user_subscriptions_plan ON user_subscriptions (plan_id);
            CREATE INDEX user_subscriptions_expires ON user_subscriptions (expires_at);

            CREATE TABLE subscription_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at INTEGER NOT NULL,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                plan_id TEXT REFERENCES subscription_plans(id) ON DELETE SET NULL,
                plan_name TEXT NOT NULL DEFAULT '',
                action TEXT NOT NULL,
                previous_plan_id TEXT,
                previous_plan_name TEXT NOT NULL DEFAULT '',
                expires_at INTEGER,
                actor_user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
                actor_username TEXT NOT NULL DEFAULT '',
                note TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX subscription_events_user_created ON subscription_events (user_id, created_at DESC, id DESC);

            ALTER TABLE invite_codes ADD COLUMN plan_id TEXT REFERENCES subscription_plans(id) ON DELETE SET NULL;
            ALTER TABLE invite_codes ADD COLUMN plan_duration_days INTEGER;
            CREATE INDEX invite_codes_plan ON invite_codes (plan_id);

            INSERT INTO subscription_plans (
                id, slug, name, description, badge, price_cents, currency,
                billing_period, duration_days, max_owned_devices, max_relay_kbps,
                file_limit_mode, file_limit_bytes, max_concurrent_sessions,
                features_json, sort_order, enabled, is_default, created_at, updated_at
            ) VALUES (
                'plan_default_free',
                'free',
                '免费版',
                '系统默认基础套餐，管理员可随时编辑配额与权益内容。',
                '',
                0,
                'CNY',
                'free',
                NULL,
                100,
                NULL,
                'inherit',
                NULL,
                NULL,
                '[{"label":"端到端加密远程协助","value":"包含","included":true},{"label":"多平台桌面与移动端互联","value":"包含","included":true},{"label":"设备云端分组与同步","value":"最多 100 台","included":true}]',
                0,
                1,
                1,
                CAST(strftime('%s','now') AS INTEGER),
                CAST(strftime('%s','now') AS INTEGER)
            );

            PRAGMA user_version = 10;
            COMMIT;"#,
        )?;
    }
    if version < 11 {
        db.execute_batch(
            r#"BEGIN IMMEDIATE;
            CREATE TABLE support_tickets (
                id TEXT PRIMARY KEY,
                ticket_no INTEGER NOT NULL UNIQUE,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                category TEXT NOT NULL DEFAULT 'other',
                status TEXT NOT NULL DEFAULT 'open',
                priority TEXT NOT NULL DEFAULT 'normal',
                subject TEXT NOT NULL,
                client_platform TEXT NOT NULL DEFAULT '',
                client_version TEXT NOT NULL DEFAULT '',
                client_os TEXT NOT NULL DEFAULT '',
                diagnostics_json TEXT NOT NULL DEFAULT '',
                diagnostics_log TEXT NOT NULL DEFAULT '',
                last_message_at INTEGER NOT NULL,
                last_reply_by TEXT NOT NULL DEFAULT 'user',
                user_unread INTEGER NOT NULL DEFAULT 0,
                admin_unread INTEGER NOT NULL DEFAULT 1,
                closed_at INTEGER,
                closed_by TEXT REFERENCES users(id) ON DELETE SET NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX support_tickets_user_updated ON support_tickets (user_id, last_message_at DESC);
            CREATE INDEX support_tickets_status_updated ON support_tickets (status, last_message_at DESC);
            CREATE INDEX support_tickets_admin_unread ON support_tickets (admin_unread, last_message_at DESC);

            CREATE TABLE support_ticket_messages (
                id TEXT PRIMARY KEY,
                ticket_id TEXT NOT NULL REFERENCES support_tickets(id) ON DELETE CASCADE,
                sender_id TEXT REFERENCES users(id) ON DELETE SET NULL,
                sender_role TEXT NOT NULL,
                sender_name TEXT NOT NULL DEFAULT '',
                body TEXT NOT NULL DEFAULT '',
                is_internal INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX support_ticket_messages_ticket_created ON support_ticket_messages (ticket_id, created_at ASC, id ASC);

            CREATE TABLE support_ticket_attachments (
                id TEXT PRIMARY KEY,
                ticket_id TEXT NOT NULL REFERENCES support_tickets(id) ON DELETE CASCADE,
                message_id TEXT NOT NULL REFERENCES support_ticket_messages(id) ON DELETE CASCADE,
                filename TEXT NOT NULL DEFAULT '',
                mime_type TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                data BLOB NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX support_ticket_attachments_message ON support_ticket_attachments (message_id, created_at ASC);
            CREATE INDEX support_ticket_attachments_ticket ON support_ticket_attachments (ticket_id);

            PRAGMA user_version = 11;
            COMMIT;"#,
        )?;
    }
    if version < 12 {
        db.execute_batch(
            r#"BEGIN IMMEDIATE;
            CREATE TABLE payment_orders (
                out_trade_no TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                plan_id TEXT NOT NULL REFERENCES subscription_plans(id) ON DELETE RESTRICT,
                plan_name TEXT NOT NULL,
                total_amount_cents INTEGER NOT NULL CHECK (total_amount_cents > 0),
                status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'paid', 'closed', 'refunded')),
                alipay_trade_no TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                paid_at INTEGER
            );
            CREATE INDEX payment_orders_user_created ON payment_orders (user_id, created_at DESC);
            CREATE INDEX payment_orders_pending ON payment_orders (status, updated_at);
            CREATE TABLE payment_notifications (
                notify_id TEXT PRIMARY KEY,
                out_trade_no TEXT NOT NULL REFERENCES payment_orders(out_trade_no) ON DELETE CASCADE,
                trade_status TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            PRAGMA user_version = 12;
            COMMIT;"#,
        )?;
    }
    if version < 13 {
        db.execute_batch(
            r#"BEGIN IMMEDIATE;
            CREATE TABLE payment_refunds (
                out_request_no TEXT PRIMARY KEY,
                out_trade_no TEXT NOT NULL UNIQUE REFERENCES payment_orders(out_trade_no) ON DELETE CASCADE,
                refund_amount_cents INTEGER NOT NULL CHECK (refund_amount_cents > 0),
                status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'success', 'failed')),
                alipay_refund_no TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            PRAGMA user_version = 13;
            COMMIT;"#,
        )?;
    }
    if version < 14 {
        db.execute_batch(
            "BEGIN IMMEDIATE;
            ALTER TABLE account_devices ADD COLUMN wake_json TEXT NOT NULL DEFAULT '[]';
            PRAGMA user_version = 14;
            COMMIT;",
        )?;
    }
    Ok(())
}
