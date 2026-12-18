//! Wayland 桌面共享策略。门户凭证属于已配对的公钥，不属于 IP、控制码或设备名称。
//! 和配对记录一起保存（权限 0600），不进 HostView、日志或控制端协议。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use airhand_link::secure::hex;
use anyhow::Result;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};
use super::edit;

fn enabled(doc: &DocumentMut) -> bool {
    doc.get("security").and_then(|s| s.get("remember_wayland"))
        .and_then(Item::as_bool).unwrap_or(false)
}

const VIEW: &str = "wayland_view_token";
const CAST: &str = "wayland_cast_token";
const DESKTOP: &str = "wayland_desktop_token";
type Slot = (String, &'static str);
static ACTIVE: LazyLock<Mutex<HashMap<Slot, u64>>> = LazyLock::new(Default::default);

// 切换模式时清除，重新打开也不能接受上一次弹窗的迟到答复。
pub(super) fn clear(doc: &mut DocumentMut) {
    if let Some(arr) = doc.get_mut("paired").and_then(Item::as_array_of_tables_mut) {
        for paired in arr.iter_mut() {
            for field in [VIEW, CAST, DESKTOP] {
                paired.remove(field);
            }
        }
    }
    ACTIVE.lock().unwrap().clear();
}

fn matches(t: &Table, key: &str) -> bool {
    t.get("key")
        .and_then(Item::as_str)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(key))
}

fn valid(token: &&str) -> bool {
    !token.is_empty() && token.len() <= 4096 && !token.contains('\0')
}

/// 配对码刷新等操作会重建整个数组。只保留还在列表中的控制端的授权。
pub(super) fn keep_grants(doc: &DocumentMut, new: &mut ArrayOfTables) {
    if !enabled(doc) {
        return;
    }
    ACTIVE
        .lock()
        .unwrap()
        .retain(|(key, _), _| new.iter().any(|t| matches(t, key)));
    let Some(old) = doc.get("paired").and_then(Item::as_array_of_tables) else {
        return;
    };
    for t in new.iter_mut() {
        if let Some(prev) = old.iter().find(|p| matches(p, t["key"].as_str().unwrap())) {
            for field in [VIEW, CAST, DESKTOP] {
                if let Some(token) = prev.get(field).and_then(Item::as_str).filter(valid) {
                    t[field] = value(token);
                }
            }
        }
    }
}

/// 令牌只能用一次。取出时就在配置锁内删除，Start 成功后仅最新请求能写回或撤销。
pub struct Grant {
    slot: Slot,
    id: u64,
    pub token: Option<String>,
}

impl Grant {
    pub fn take(key: &[u8; 32], view_only: bool, desktop: bool) -> Result<Option<Self>> {
        let mut result = None;
        edit(|doc| {
            result = Self::take_from(doc, key, view_only, desktop);
            Ok(())
        })?;
        Ok(result)
    }

    fn take_from(
        doc: &mut DocumentMut,
        key: &[u8; 32],
        view_only: bool,
        desktop: bool,
    ) -> Option<Self> {
        // 控制模式因没有 RemoteDesktop 降级到 ScreenCast 时也不能借用仅观看的授权。
        let field = if view_only {
            VIEW
        } else if desktop {
            DESKTOP
        } else {
            CAST
        };
        let key = hex(key);
        let paired = entry(doc, &key)?;
        let token = paired
            .remove(field)
            .and_then(|v| v.as_str().filter(valid).map(str::to_owned));
        let slot = (key, field);
        let id = rand::random();
        ACTIVE.lock().unwrap().insert(slot.clone(), id);
        Some(Self { slot, id, token })
    }

    pub fn replace(&self, token: Option<&str>) -> Result<()> {
        edit(|doc| {
            self.replace_in(doc, token);
            Ok(())
        })
    }

    fn replace_in(&self, doc: &mut DocumentMut, token: Option<&str>) {
        if ACTIVE.lock().unwrap().get(&self.slot) == Some(&self.id)
            && let Some(paired) = entry(doc, &self.slot.0)
        {
            let field = self.slot.1;
            if let Some(token) = token.filter(valid) {
                paired[field] = value(token);
            } else {
                paired.remove(field);
            }
        }
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap();
        if active.get(&self.slot) == Some(&self.id) {
            active.remove(&self.slot);
        }
    }
}

fn entry<'a>(doc: &'a mut DocumentMut, key: &str) -> Option<&'a mut Table> {
    if !enabled(doc) {
        return None;
    }
    doc.get_mut("paired")?
        .as_array_of_tables_mut()?
        .iter_mut()
        .find(|t| matches(t, key))
}
