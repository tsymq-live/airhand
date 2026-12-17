use std::time::{Duration, Instant};

pub(super) type Target = (i64, u32);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Facts {
    pub enabled: bool,
    pub virtual_connected: usize,
    pub virtual_active: usize,
    pub physical_active: bool,
    pub physical_stale: bool,
    pub physical_connected: Vec<Target>,
}

/// 会话实际列出的 DXGI 输出。只用来补屏，不用来撤下本机显示器。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Capture {
    /// 正常有屏，或没有足够的新鲜证据。以 Windows 的显示设置为准。
    #[default]
    Other,
    /// 连续多次成功枚举，桌面上一个输出也没有。
    Empty,
    /// 唯一能采集到的输出是补屏的虚拟显示器。
    VirtualOnly,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Wants {
    pub privacy: bool,
    pub sessions: bool,
    pub virtual_count: usize,
    pub need_reload: bool,
    pub capture: Capture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Idle,
    Wait,
    Enable,
    /// 驱动已经报告了虚拟显示器，但没有活动路径：尝试把它接到空桌面上
    Attach,
    Disable,
    Extend,
    Isolate,
    Restore,
    Prune,
    Backoff,
}

pub(super) const SETTLE: Duration = Duration::from_secs(2);
pub(super) const PROBE: Duration = Duration::from_secs(8);
pub(super) const PRUNE_RETRY: Duration = Duration::from_secs(5);
pub(super) const STALE_SETTLE: Duration = Duration::from_secs(2);
pub(super) const RETRY: Duration = Duration::from_secs(2);
/// 补屏启用失败时不要每轮都重新探测 GPU、调用 SetupAPI。
const ENABLE_RETRY: Duration = Duration::from_secs(3);
/// 给 Windows 时间挂载显示器，也给会话开头的 15 秒等待留出重试的时间。
const FILL_WAIT: Duration = Duration::from_secs(8);
/// 同一台机器上所有会话共用这个间隔，重连不能触发连续的设备重启。
const RESTART_GAP: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub(super) struct Plan {
    pub isolated: bool,
    headless: Option<Vec<Target>>,
    probing: Option<Instant>,
    physical_since: Option<Instant>,
    /// 上次为补屏改显示拓扑的时刻（撤下拔掉的显示器，或把虚拟屏接到空桌面）
    pruned_at: Option<Instant>,
    stale_since: Option<Instant>,
    plugged_since: Option<Instant>,
    probe_seen: Option<Vec<Target>>,
    retry_at: Option<Instant>,
    enable_retry_at: Option<Instant>,
    /// 补屏设备启用着、桌面却一直是空的。从发现无屏开始算，而不是从上次启用算。
    missing_since: Option<Instant>,
    restart_at: Option<Instant>,
}

impl Plan {
    pub fn new(isolated: bool) -> Self {
        Self {
            isolated,
            ..Self::default()
        }
    }

    pub fn disable_failed(&mut self, now: Instant) {
        self.retry_at = Some(now + RETRY);
        if self.probing.take().is_some() {
            self.headless = self.probe_seen.take();
        }
    }

    fn disable(&self, now: Instant) -> Step {
        if self.retry_at.is_some_and(|t| now < t) {
            Step::Backoff
        } else {
            Step::Disable
        }
    }

    /// SetupAPI 即使返回成功，下一轮也可能仍是 Code 22。看到设备真的启用了才取消退避。
    pub fn fill_attempted(&mut self, now: Instant) {
        self.enable_retry_at = Some(now + ENABLE_RETRY);
    }

    fn enable_fill(&self, now: Instant) -> Step {
        if self.enable_retry_at.is_some_and(|t| now < t) {
            Step::Backoff
        } else {
            Step::Enable
        }
    }

    fn wait_for_fill(&mut self, now: Instant) -> Step {
        let since = *self.missing_since.get_or_insert(now);
        if now.saturating_duration_since(since) < FILL_WAIT
            || self.restart_at.is_some_and(|t| now < t)
        {
            return Step::Wait;
        }
        let step = self.disable(now);
        if step == Step::Disable {
            self.restart_at = Some(now + RESTART_GAP);
            self.missing_since = None;
        }
        step
    }

    /// CCD 查询失败不等于桌面是空的。只有设备状态已知、会话确实无屏时才补屏。
    /// 没有拓扑不能做隔离、扩展或撤屏；也不能打断给新接上的本机屏预留的探测时间。
    pub fn without_topology(&mut self, wants: Wants, enabled: bool, now: Instant) -> Option<Step> {
        if enabled {
            self.enable_retry_at = None;
        }
        if self.isolated || wants.privacy || wants.virtual_count > 0 {
            self.missing_since = None;
            return None;
        }
        if !wants.sessions || wants.capture != Capture::Empty {
            self.missing_since = None;
            return (enabled && !wants.sessions).then(|| self.disable(now));
        }
        if enabled {
            return Some(self.wait_for_fill(now));
        }
        self.missing_since = None;
        if self.probing.is_some_and(|until| now < until) {
            return None;
        }
        // 不能把未知的已连接屏幕当成零块，否则查询恢复时会误判成新插入。
        self.headless = None;
        self.probing = None;
        self.pruned_at = None;
        Some(self.enable_fill(now))
    }

    pub fn step(&mut self, wants: Wants, f: &Facts, now: Instant) -> Step {
        let wanted_virtual = wants.virtual_count.max(usize::from(wants.privacy));
        if f.enabled {
            self.enable_retry_at = None;
        }
        // CCD 还列着本机屏、DXGI 却持续无屏：允许补一块，但绝不据此撤下任何物理路径。
        // 补上后若 DXGI 仍然只看得到它，也不能因为同一条残留路径马上又停用。
        let fill =
            wants.sessions && !wants.privacy && wants.virtual_count == 0 && !self.isolated;
        let empty = fill && wants.capture == Capture::Empty;
        let only_virtual =
            fill && f.enabled && f.virtual_active > 0 && wants.capture == Capture::VirtualOnly;
        let physical = f.physical_active && !empty && !only_virtual;
        let missing = empty && f.enabled && f.virtual_active == 0;
        if !missing {
            self.missing_since = None;
        }
        if f.physical_stale && !f.physical_active {
            let since = *self.stale_since.get_or_insert(now);
            if !wants.privacy
                && !self.isolated
                && wants.virtual_count == 0
                && now.saturating_duration_since(since) < STALE_SETTLE
            {
                return Step::Idle;
            }
        } else {
            self.stale_since = None;
        }
        if physical || (!f.enabled && f.physical_active) {
            self.physical_since.get_or_insert(now);
        } else {
            self.physical_since = None;
        }
        if !f.physical_stale && !missing {
            self.pruned_at = None;
        }
        if wants.privacy {
            self.headless = None;
            self.probing = None;
            if !f.enabled {
                return Step::Enable;
            }
            if wants.need_reload {
                return self.disable(now);
            }
            if f.virtual_connected < wanted_virtual {
                return Step::Wait;
            }
            if !self.isolated || f.virtual_active < wanted_virtual || f.physical_active {
                return Step::Isolate;
            }
            return Step::Idle;
        }
        if !f.enabled {
            self.retry_at = None;
            self.plugged_since = None;
            self.probe_seen = None;
        }
        if self.isolated {
            return if f.enabled {
                self.disable(now)
            } else {
                Step::Restore
            };
        }
        if wants.virtual_count > 0 {
            self.headless = None;
            self.probing = None;
            if !f.enabled {
                return Step::Enable;
            }
            if wants.need_reload {
                return self.disable(now);
            }
            if f.virtual_connected < wants.virtual_count {
                return Step::Wait;
            }
            if f.virtual_active < wants.virtual_count {
                return Step::Extend;
            }
            if f.physical_stale && !f.physical_active {
                let due = self
                    .pruned_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= PRUNE_RETRY);
                if due {
                    self.pruned_at = Some(now);
                    return Step::Prune;
                }
            }
            return Step::Idle;
        }
        if !f.enabled {
            if let Some(until) = self.probing {
                if now < until && !physical {
                    return Step::Idle;
                }
                self.probing = None;
            }
            if wants.sessions && !physical {
                // 恢复过程中刚接上本机屏时，DXGI 的空列表可能比这次 CCD 查询旧。先等它追上。
                if f.physical_active
                    && self
                        .physical_since
                        .is_some_and(|t| now.saturating_duration_since(t) < SETTLE)
                {
                    return Step::Idle;
                }
                self.headless = Some(f.physical_connected.clone());
                return self.enable_fill(now);
            }
            self.headless = None;
            return Step::Idle;
        }
        if !wants.sessions {
            return self.disable(now);
        }
        if physical {
            let since = self.physical_since.unwrap_or(now);
            return if now.saturating_duration_since(since) >= SETTLE {
                self.disable(now)
            } else {
                Step::Idle
            };
        }
        if f.physical_stale && !f.physical_active && f.virtual_connected > 0 {
            let due = self
                .pruned_at
                .is_none_or(|t| now.saturating_duration_since(t) >= PRUNE_RETRY);
            if due {
                self.pruned_at = Some(now);
                return Step::Prune;
            }
        }
        match &self.headless {
            Some(seen) if f.physical_connected.iter().any(|t| !seen.contains(t)) => {
                let since = *self.plugged_since.get_or_insert(now);
                if now.saturating_duration_since(since) < SETTLE {
                    return Step::Idle;
                }
                let step = self.disable(now);
                if step == Step::Disable {
                    self.probing = Some(now + PROBE);
                    self.probe_seen = self.headless.take();
                }
                return step;
            }
            Some(_) => {
                self.plugged_since = None;
            }
            None => {
                self.headless = Some(f.physical_connected.clone());
            }
        }
        if missing {
            let step = self.wait_for_fill(now);
            // Windows 可能记着“断开此显示器”。能看到虚拟输出时，先尝试接上它，不急着重启驱动。
            if step == Step::Wait
                && f.virtual_connected > 0
                && !f.physical_active
                && !f.physical_stale
                && self.pruned_at.is_none()
            {
                self.pruned_at = Some(now);
                return Step::Attach;
            }
            step
        } else {
            Step::Idle
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: Target = (1, 7);

    fn facts(enabled: bool, virtual_active: bool, physical_active: bool) -> Facts {
        Facts {
            enabled,
            virtual_connected: usize::from(enabled),
            virtual_active: usize::from(virtual_active),
            physical_active,
            physical_stale: false,
            physical_connected: if physical_active {
                vec![MONITOR]
            } else {
                vec![]
            },
        }
    }

    fn vfacts(
        enabled: bool,
        virtual_connected: usize,
        virtual_active: usize,
        physical_active: bool,
    ) -> Facts {
        Facts {
            enabled,
            virtual_connected,
            virtual_active,
            physical_active,
            physical_stale: false,
            physical_connected: if physical_active {
                vec![MONITOR]
            } else {
                vec![]
            },
        }
    }

    const SESSION: Wants = Wants {
        privacy: false,
        sessions: true,
        virtual_count: 0,
        need_reload: false,
        capture: Capture::Other,
    };
    const PRIVACY: Wants = Wants {
        privacy: true,
        ..SESSION
    };
    const NOBODY: Wants = Wants {
        sessions: false,
        ..SESSION
    };
    const EMPTY: Wants = Wants {
        capture: Capture::Empty,
        ..SESSION
    };

    #[test]
    fn reconnect_with_no_topology_uses_the_device_state() {
        let mut p = Plan::default();
        let t = Instant::now();
        let off = Facts::default();
        let on = facts(true, true, false);
        assert_eq!(p.step(SESSION, &off, t), Step::Enable);
        assert_eq!(p.step(SESSION, &on, t), Step::Idle);
        assert_eq!(p.step(NOBODY, &on, t), Step::Disable);
        let t = t + Duration::from_secs(13 * 60);
        // Code 22，CCD 一直失败。只有会话也确认持续无屏才启用，不能因为一次查询失败就改桌面。
        assert_eq!(p.without_topology(SESSION, false, t), None);
        assert_eq!(p.without_topology(EMPTY, false, t), Some(Step::Enable));
        p.fill_attempted(t);
        assert_eq!(p.without_topology(EMPTY, false, t), Some(Step::Backoff));
        assert_eq!(p.step(EMPTY, &off, t), Step::Backoff);
        let t = t + ENABLE_RETRY;
        assert_eq!(p.without_topology(EMPTY, false, t), Some(Step::Enable));
        assert_eq!(p.without_topology(EMPTY, true, t), Some(Step::Wait));
        // CCD 恢复，原本就接着的本机屏不算新插入，不能打断刚补上的画面。
        let on = Facts {
            physical_connected: vec![MONITOR],
            ..on
        };
        assert_eq!(p.step(SESSION, &on, t), Step::Idle);
        assert_eq!(p.step(SESSION, &on, t + SETTLE), Step::Idle);
        assert_eq!(p.without_topology(SESSION, true, t + FILL_WAIT), None);
        assert_eq!(
            p.without_topology(NOBODY, true, t + FILL_WAIT),
            Some(Step::Disable)
        );
    }

    #[test]
    fn inactive_fill_attaches_before_restarting_and_rechecks_demand() {
        let mut p = Plan::default();
        let t = Instant::now();
        let off = Facts::default();
        let pending = Facts {
            enabled: true,
            ..Facts::default()
        };
        let connected = facts(true, false, false);
        assert_eq!(p.step(EMPTY, &off, t), Step::Enable);
        assert_eq!(p.step(EMPTY, &pending, t), Step::Wait);
        assert_eq!(p.step(EMPTY, &connected, t), Step::Attach);
        assert_eq!(p.step(EMPTY, &connected, t + SETTLE), Step::Wait);
        // 接上来过一次，后来又没了：从再次无屏开始算，不沿用第一次启用的时刻。
        assert_eq!(
            p.step(EMPTY, &facts(true, true, false), t + SETTLE),
            Step::Idle
        );
        let t = t + FILL_WAIT;
        assert_eq!(p.step(EMPTY, &pending, t), Step::Wait);
        let t = t + FILL_WAIT;
        assert_eq!(p.step(EMPTY, &pending, t), Step::Disable);
        assert_eq!(p.step(NOBODY, &off, t), Step::Idle);
        assert_eq!(p.step(SESSION, &facts(false, false, true), t), Step::Idle);
        assert_eq!(p.step(EMPTY, &off, t), Step::Enable);
        // CCD 继续报错、刚发生重连都不能绕开设备级的冷却时间。
        assert_eq!(p.without_topology(EMPTY, true, t), Some(Step::Wait));
        assert_eq!(p.step(EMPTY, &pending, t + FILL_WAIT), Step::Wait);
        assert_eq!(
            p.without_topology(EMPTY, true, t + RESTART_GAP),
            Some(Step::Disable)
        );
    }

    #[test]
    fn a_stale_active_path_cannot_remove_the_only_capturable_display() {
        let mut p = Plan::default();
        let t = Instant::now();
        let local = facts(false, false, true);
        let both = facts(true, true, true);
        assert_eq!(p.step(SESSION, &local, t), Step::Idle);
        assert_eq!(p.step(EMPTY, &local, t), Step::Idle);
        let t = t + SETTLE;
        assert_eq!(p.step(EMPTY, &local, t), Step::Enable);
        let only_virtual = Wants {
            capture: Capture::VirtualOnly,
            ..SESSION
        };
        assert_eq!(p.step(only_virtual, &both, t), Step::Idle);
        let t = t + FILL_WAIT;
        assert_eq!(p.step(only_virtual, &both, t), Step::Idle);
        assert_eq!(p.step(SESSION, &both, t), Step::Idle);
        assert_eq!(p.step(SESSION, &both, t + SETTLE), Step::Disable);
    }

    #[test]
    fn no_fill_recovery_during_privacy_extension_or_hotplug_probe() {
        let t = Instant::now();
        for wants in [
            Wants {
                privacy: true,
                ..EMPTY
            },
            Wants {
                virtual_count: 1,
                ..EMPTY
            },
        ] {
            let mut p = Plan::default();
            assert_eq!(p.without_topology(wants, false, t), None);
            assert_eq!(p.without_topology(wants, true, t + FILL_WAIT), None);
        }
        assert_eq!(Plan::new(true).without_topology(EMPTY, false, t), None);
        let mut p = Plan::default();
        let plugged = Facts {
            physical_connected: vec![MONITOR],
            ..facts(true, true, false)
        };
        assert_eq!(p.step(SESSION, &Facts::default(), t), Step::Enable);
        assert_eq!(p.step(SESSION, &plugged, t), Step::Idle);
        let t = t + SETTLE;
        assert_eq!(p.step(SESSION, &plugged, t), Step::Disable);
        assert_eq!(p.without_topology(EMPTY, false, t), None);
        assert_eq!(
            p.without_topology(EMPTY, false, t + PROBE),
            Some(Step::Enable)
        );
    }

    #[test]
    fn fills_in_while_the_monitor_is_off() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        assert_eq!(p.step(SESSION, &facts(false, false, true), t0), Step::Idle);
        assert_eq!(
            p.step(SESSION, &facts(false, false, false), t0),
            Step::Enable
        );
        let waiting = Facts {
            enabled: true,
            ..Facts::default()
        };
        assert_eq!(p.step(SESSION, &waiting, t0), Step::Idle);
        assert_eq!(p.step(SESSION, &facts(true, true, false), t0), Step::Idle);
        assert_eq!(p.step(SESSION, &facts(true, true, true), t0), Step::Idle);
        assert_eq!(
            p.step(SESSION, &facts(true, true, true), t0 + SETTLE),
            Step::Disable
        );
        assert_eq!(
            p.step(SESSION, &facts(false, false, true), t0 + SETTLE),
            Step::Idle
        );
        assert_eq!(p.step(NOBODY, &facts(false, false, false), t0), Step::Idle);
        assert_eq!(p.step(NOBODY, &facts(true, true, false), t0), Step::Disable);
    }

    #[test]
    fn a_new_monitor_gets_one_try() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        assert_eq!(
            p.step(SESSION, &facts(false, false, false), t0),
            Step::Enable
        );
        assert_eq!(p.step(SESSION, &facts(true, true, false), t0), Step::Idle);
        let plugged = Facts {
            physical_connected: vec![MONITOR],
            ..facts(true, true, false)
        };
        assert_eq!(p.step(SESSION, &plugged, t0), Step::Idle);
        let t1 = t0 + SETTLE;
        assert_eq!(p.step(SESSION, &plugged, t1), Step::Disable);
        let disabled = Facts {
            physical_connected: vec![MONITOR],
            ..facts(false, false, false)
        };
        assert_eq!(p.step(SESSION, &disabled, t1), Step::Idle);
        assert_eq!(p.step(SESSION, &disabled, t1 + PROBE), Step::Enable);
        let enabled = Facts {
            physical_connected: vec![MONITOR],
            ..facts(true, true, false)
        };
        assert_eq!(p.step(SESSION, &enabled, t1 + PROBE), Step::Idle);
        assert_eq!(
            p.step(SESSION, &facts(true, true, false), t1 + PROBE),
            Step::Idle
        );
    }

    #[test]
    fn a_failed_disable_is_retried() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        assert_eq!(
            p.step(SESSION, &facts(false, false, false), t0),
            Step::Enable
        );
        assert_eq!(p.step(SESSION, &facts(true, true, false), t0), Step::Idle);
        let plugged = Facts {
            physical_connected: vec![MONITOR],
            ..facts(true, true, false)
        };
        assert_eq!(p.step(SESSION, &plugged, t0), Step::Idle);
        let t1 = t0 + SETTLE;
        assert_eq!(p.step(SESSION, &plugged, t1), Step::Disable);
        p.disable_failed(t1);
        assert_eq!(p.step(SESSION, &plugged, t1), Step::Backoff);
        assert_eq!(p.step(SESSION, &plugged, t1 + RETRY), Step::Disable);
        p.disable_failed(t1 + RETRY);
        let back = Facts {
            physical_connected: vec![MONITOR],
            ..facts(true, true, true)
        };
        let t2 = t1 + RETRY;
        assert_eq!(p.step(SESSION, &back, t2), Step::Idle);
        assert_eq!(p.step(SESSION, &back, t2 + SETTLE), Step::Disable);
        p.disable_failed(t2 + SETTLE);
        assert_eq!(p.step(SESSION, &back, t2 + SETTLE), Step::Backoff);
        assert_eq!(p.step(SESSION, &back, t2 + SETTLE + RETRY), Step::Disable);
        let off = Facts {
            physical_connected: vec![MONITOR],
            ..facts(false, false, true)
        };
        assert_eq!(p.step(SESSION, &off, t2 + SETTLE + RETRY), Step::Idle);
    }

    #[test]
    fn privacy_isolates_and_restores() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        assert_eq!(
            p.step(PRIVACY, &facts(false, false, true), t0),
            Step::Enable
        );
        let waiting = Facts {
            enabled: true,
            virtual_connected: 0,
            ..facts(true, false, true)
        };
        assert_eq!(p.step(PRIVACY, &waiting, t0), Step::Wait);
        assert_eq!(p.step(PRIVACY, &facts(true, true, true), t0), Step::Isolate);
        p.isolated = true;
        assert_eq!(p.step(PRIVACY, &facts(true, true, false), t0), Step::Idle);
        assert_eq!(p.step(PRIVACY, &facts(true, true, true), t0), Step::Isolate);
        assert_eq!(p.step(NOBODY, &facts(true, true, false), t0), Step::Disable);
        assert_eq!(
            p.step(NOBODY, &facts(false, false, true), t0),
            Step::Restore
        );
        p.isolated = false;
        assert_eq!(p.step(NOBODY, &facts(false, false, true), t0), Step::Idle);
    }

    #[test]
    fn an_unplugged_monitor_left_on_the_desktop() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        let unplugged = |enabled: bool, virtual_active: bool| Facts {
            physical_stale: true,
            ..facts(enabled, virtual_active, false)
        };
        assert_eq!(p.step(SESSION, &unplugged(false, false), t0), Step::Idle);
        let t1 = t0 + STALE_SETTLE;
        assert_eq!(p.step(SESSION, &unplugged(false, false), t1), Step::Enable);
        let waiting = Facts {
            enabled: true,
            physical_stale: true,
            ..Facts::default()
        };
        assert_eq!(p.step(SESSION, &waiting, t1), Step::Idle);
        assert_eq!(p.step(SESSION, &unplugged(true, true), t1), Step::Prune);
        assert_eq!(p.step(SESSION, &unplugged(true, true), t1), Step::Idle);
        assert_eq!(
            p.step(SESSION, &unplugged(true, true), t1 + PRUNE_RETRY),
            Step::Prune
        );
        assert_eq!(p.step(SESSION, &facts(true, true, false), t1), Step::Idle);
        let plugged = Facts {
            physical_connected: vec![MONITOR],
            ..facts(true, true, false)
        };
        assert_eq!(p.step(SESSION, &plugged, t1), Step::Idle);
        assert_eq!(p.step(SESSION, &plugged, t1 + SETTLE), Step::Disable);
        let mut p = Plan::default();
        assert_eq!(p.step(SESSION, &unplugged(false, false), t0), Step::Idle);
        assert_eq!(p.step(SESSION, &facts(false, false, true), t0), Step::Idle);
        assert_eq!(p.step(SESSION, &unplugged(false, false), t1), Step::Idle);
        let mut p = Plan::default();
        assert_eq!(p.step(NOBODY, &unplugged(true, true), t1), Step::Idle);
        assert_eq!(
            p.step(NOBODY, &unplugged(true, true), t1 + STALE_SETTLE),
            Step::Disable
        );
    }

    #[test]
    fn privacy_while_filling_in() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        assert_eq!(
            p.step(SESSION, &facts(false, false, false), t0),
            Step::Enable
        );
        assert_eq!(
            p.step(PRIVACY, &facts(true, true, false), t0),
            Step::Isolate
        );
        p.isolated = true;
        assert_eq!(p.step(PRIVACY, &facts(true, true, false), t0), Step::Idle);
        assert_eq!(
            p.step(SESSION, &facts(true, true, false), t0),
            Step::Disable
        );
        assert_eq!(
            p.step(SESSION, &facts(false, false, false), t0),
            Step::Restore
        );
        p.isolated = false;
        assert_eq!(
            p.step(SESSION, &facts(false, false, false), t0),
            Step::Enable
        );
    }

    #[test]
    fn custom_virtual_display_extends_and_disables() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        let v1 = Wants {
            virtual_count: 1,
            ..SESSION
        };
        assert_eq!(p.step(v1, &vfacts(false, 0, 0, true), t0), Step::Enable);
        assert_eq!(p.step(v1, &vfacts(true, 0, 0, true), t0), Step::Wait);
        assert_eq!(p.step(v1, &vfacts(true, 1, 0, true), t0), Step::Extend);
        assert_eq!(p.step(v1, &vfacts(true, 1, 1, true), t0), Step::Idle);
        assert_eq!(p.step(SESSION, &vfacts(true, 1, 1, true), t0), Step::Idle);
        assert_eq!(
            p.step(SESSION, &vfacts(true, 1, 1, true), t0 + SETTLE),
            Step::Disable
        );
    }

    #[test]
    fn custom_virtual_display_reloads_when_count_or_mode_changes() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        let reload = Wants {
            virtual_count: 2,
            need_reload: true,
            ..SESSION
        };
        assert_eq!(p.step(reload, &vfacts(true, 1, 1, true), t0), Step::Disable);
        assert_eq!(p.step(reload, &vfacts(false, 0, 0, true), t0), Step::Enable);
        let ready = Wants {
            need_reload: false,
            ..reload
        };
        assert_eq!(p.step(ready, &vfacts(true, 1, 0, true), t0), Step::Wait);
        assert_eq!(p.step(ready, &vfacts(true, 2, 1, true), t0), Step::Extend);
        assert_eq!(p.step(ready, &vfacts(true, 2, 2, true), t0), Step::Idle);
    }

    #[test]
    fn exiting_privacy_with_custom_virtual_restores_before_re_enabling() {
        let mut p = Plan::default();
        let t0 = Instant::now();
        let both = Wants {
            privacy: true,
            virtual_count: 1,
            ..SESSION
        };
        assert_eq!(p.step(both, &vfacts(true, 1, 1, true), t0), Step::Isolate);
        p.isolated = true;
        assert_eq!(p.step(both, &vfacts(true, 1, 1, false), t0), Step::Idle);

        let custom_only = Wants {
            privacy: false,
            virtual_count: 1,
            ..SESSION
        };
        assert_eq!(
            p.step(custom_only, &vfacts(true, 1, 1, false), t0),
            Step::Disable
        );
        assert_eq!(
            p.step(custom_only, &vfacts(false, 0, 0, false), t0),
            Step::Restore
        );
        p.isolated = false;
        assert_eq!(
            p.step(custom_only, &vfacts(false, 0, 0, true), t0),
            Step::Enable
        );
        assert_eq!(
            p.step(custom_only, &vfacts(true, 1, 0, true), t0),
            Step::Extend
        );
        assert_eq!(
            p.step(custom_only, &vfacts(true, 1, 1, true), t0),
            Step::Idle
        );
    }
}
