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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Wants {
    pub privacy: bool,
    pub sessions: bool,
    pub virtual_count: usize,
    pub need_reload: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Idle,
    Wait,
    Enable,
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

#[derive(Debug, Default)]
pub(super) struct Plan {
    pub isolated: bool,
    headless: Option<Vec<Target>>,
    probing: Option<Instant>,
    physical_since: Option<Instant>,
    pruned_at: Option<Instant>,
    stale_since: Option<Instant>,
    plugged_since: Option<Instant>,
    probe_seen: Option<Vec<Target>>,
    retry_at: Option<Instant>,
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

    pub fn step(&mut self, wants: Wants, f: &Facts, now: Instant) -> Step {
        let wanted_virtual = wants.virtual_count.max(usize::from(wants.privacy));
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
        if f.physical_active {
            self.physical_since.get_or_insert(now);
        } else {
            self.physical_since = None;
        }
        if !f.physical_stale {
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
                if now < until && !f.physical_active {
                    return Step::Idle;
                }
                self.probing = None;
            }
            if wants.sessions && !f.physical_active {
                self.headless = Some(f.physical_connected.clone());
                return Step::Enable;
            }
            self.headless = None;
            return Step::Idle;
        }
        if !wants.sessions {
            return self.disable(now);
        }
        if f.physical_active {
            let since = self.physical_since.unwrap_or(now);
            return if now.saturating_duration_since(since) >= SETTLE {
                self.disable(now)
            } else {
                Step::Idle
            };
        }
        if f.physical_stale && f.virtual_connected > 0 {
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
                step
            }
            Some(_) => {
                self.plugged_since = None;
                Step::Idle
            }
            None => {
                self.headless = Some(f.physical_connected.clone());
                Step::Idle
            }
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
    };
    const PRIVACY: Wants = Wants {
        privacy: true,
        sessions: true,
        virtual_count: 0,
        need_reload: false,
    };
    const NOBODY: Wants = Wants {
        privacy: false,
        sessions: false,
        virtual_count: 0,
        need_reload: false,
    };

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
            privacy: false,
            sessions: true,
            virtual_count: 1,
            need_reload: false,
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
            privacy: false,
            sessions: true,
            virtual_count: 2,
            need_reload: true,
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
            sessions: true,
            virtual_count: 1,
            need_reload: false,
        };
        assert_eq!(p.step(both, &vfacts(true, 1, 1, true), t0), Step::Isolate);
        p.isolated = true;
        assert_eq!(p.step(both, &vfacts(true, 1, 1, false), t0), Step::Idle);

        let custom_only = Wants {
            privacy: false,
            sessions: true,
            virtual_count: 1,
            need_reload: false,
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
