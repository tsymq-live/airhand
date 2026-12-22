use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use tracing::{info, warn};

use super::block::Blocker;
use super::plan::{Capture, Plan, Step, Wants};
use super::{
    ActiveVirtual, HUB, Mode, device, fail, fail_all_pending_virtual, publish_virtual, saver,
    topology, vdd_path,
};
use crate::host::{capture, desktop, dpi_aware};

const BUSY: Duration = Duration::from_millis(500);
const WATCH: Duration = Duration::from_secs(1);
const IDLE: Duration = Duration::from_secs(30);
const APPEAR: Duration = Duration::from_secs(15);
const LOOK_TRIES: u32 = 10;
const MAX_FAILURES: u32 = 4;

pub(super) fn spawn() -> bool {
    if let Err(e) = std::thread::Builder::new()
        .name("airhand-virtual-display".into())
        .spawn(run)
    {
        warn!("can't start the virtual display manager: {e}");
        return false;
    }
    true
}

fn bump() {
    HUB.displays.send_modify(|g| *g = g.wrapping_add(1));
}

fn run() {
    info!("virtual display manager started");
    let mut plan = Plan::new(device::was_isolated());
    let mut blocker: Option<Blocker> = None;
    let mut enabled_at: Option<Instant> = None;
    let mut failures = 0u32;
    let mut extend_failures = 0u32;
    let mut look_failures = 0u32;
    let mut restore_failures = 0u32;
    let mut mode = Mode::default();
    let mut primary_scale = None;
    let mut mode_set = false;
    let mut written_count: usize = 0;
    let mut written_resolutions: Vec<(u32, u32)> = Vec::new();
    let mut mode_failed: HashMap<usize, (u32, u32)> = HashMap::new();
    let mut scale_errors = std::collections::HashSet::new();
    let mut last_slot_gen: HashMap<usize, u64> = HashMap::new();
    let mut slot_errors: HashMap<usize, String> = HashMap::new();
    let mut vdd_path_leased = false;
    loop {
        let now = Instant::now();
        let (privacy, sessions, capture, stopping, slot_reqs, slot_gens, scales, positions, screen, usable, live) = {
            let w = HUB.wants.lock().unwrap();
            let (slot_reqs, slot_gens) = if w.stopping {
                (BTreeMap::new(), BTreeMap::new())
            } else {
                (
                    w.active_virtual_slots(now),
                    w.active_virtual_slot_gens(now),
                )
            };
            (
                w.privacy(now) && !w.active_saver,
                w.sessions(now),
                w.capture(now),
                w.stopping,
                slot_reqs,
                slot_gens,
                w.virtuals.values().chain(w.linger_virtual.iter())
                    .filter_map(|sv| sv.scale.map(|scale| (sv.req_gen, scale)))
                    .collect::<HashMap<_, _>>(),
                w.virtuals.values().chain(w.linger_virtual.iter())
                    .filter_map(|sv| sv.position.map(|side| (sv.req_gen, side)))
                    .collect::<HashMap<_, _>>(),
                w.wants_saver(now),
                w.usable,
                !w.sessions.is_empty(),
            )
        };
        let (privacy, mut sessions, capture) = if stopping {
            (false, false, Capture::Other)
        } else {
            (privacy, sessions, capture)
        };
        if !privacy || !usable {
            blocker = None;
        }
        // 上一次隔离还没恢复完时先恢复。屏保自带消息循环，期间既不要求驱动也不执行任何 VDD 操作。
        if screen && (!usable || !plan.isolated) {
            let result = dpi_aware(saver::run);
            let mut w = HUB.wants.lock().unwrap();
            w.on = false;
            w.screen_only = false;
            if let Err(e) = result
                && w.wants_saver(Instant::now())
            {
                w.apply_fail_privacy(capture::wire_detail(&e));
            }
            super::publish(&w);
            super::publish_virtual();
            continue;
        }
        if !usable {
            if stopping {
                break;
            }
            wait(IDLE);
            continue;
        }
        if privacy && blocker.is_none() {
            match Blocker::start() {
                Ok(b) => blocker = Some(b),
                Err(e) => {
                    fail(capture::wire_detail(&e));
                    continue;
                }
            }
        }
        if blocker.as_ref().is_some_and(|b| !b.running()) {
            fail("the local input hooks stopped".into());
            continue;
        }
        desktop::follow();
        // Code 22 是设备状态，不依赖 CCD。无屏时即使 QueryDisplayConfig 一直失败也可以重新启用。
        let state = device::enabled();
        let enabled = state.as_ref().ok().copied();
        // 断线重连只保留已有的补屏。恢复过程中最后一个会话走了就不用再启用。
        if !live && enabled == Some(false) {
            sessions = false;
        }
        let facts = match state.and_then(topology::facts) {
            Ok(f) => {
                look_failures = 0;
                Some(f)
            }
            Err(e) => {
                look_failures += 1;
                if vdd_path_leased && enabled_at.is_some_and(|t| now.duration_since(t) >= APPEAR) {
                    device::release_vdd_path();
                    vdd_path_leased = false;
                }
                if look_failures == 1 {
                    tracing::warn!(?enabled, ?capture, "can't look at the displays: {e:#}");
                    let detail = crate::host::capture::wire_detail(&e);
                    {
                        let mut w = HUB.wants.lock().unwrap();
                        w.last_error = Some(detail);
                    }
                    crate::host::drivers::schedule_refresh();
                } else if look_failures.is_multiple_of(LOOK_TRIES) {
                    warn!(?enabled, ?capture, "can't look at the displays: {e:#}");
                }
                if enabled.is_none() && !device::usable() {
                    let mut w = HUB.wants.lock().unwrap();
                    w.set_usable(false);
                    super::publish(&w);
                    continue;
                }
                None
            }
        };
        // 查询显示设置、探测 GPU 都可能耗时。不能凭过期的无屏报告去改设备。
        if capture == Capture::Empty && !still_empty() {
            continue;
        }
        let virtual_count = slot_reqs.len();
        let wanted_count = virtual_count.max(usize::from(privacy)).max(1);
        let physical = facts.as_ref().is_some_and(|f| f.physical_active);
        if physical
            && !plan.isolated
            && let Some((m, scale)) = topology::primary_mode()
        {
            mode = m;
            primary_scale = scale;
        }
        if vdd_path_leased {
            let ready = facts
                .as_ref()
                .is_some_and(|f| f.enabled && f.virtual_connected >= wanted_count);
            let timed_out = enabled_at.is_some_and(|t| now.duration_since(t) >= APPEAR);
            if ready || enabled == Some(false) || timed_out {
                device::release_vdd_path();
                vdd_path_leased = false;
            }
        }
        // 隔离中不为新增分辨率重启驱动。屏幕数量变化仍走原有的拓扑处理。
        let defer_modes = privacy && plan.isolated;
        let need_reload = enabled == Some(true)
            && (virtual_count > 0 || privacy)
            && (written_count != wanted_count
                || (!defer_modes
                    && !vdd_path::resolutions_covered(
                        &written_resolutions,
                        slot_reqs.values().flatten().copied(),
                    )));
        scale_errors.retain(|slot| slot_gens.contains_key(slot));
        last_slot_gen.retain(|slot, _| slot_gens.contains_key(slot));
        mode_failed.retain(|slot, _| slot_gens.contains_key(slot));
        slot_errors.retain(|slot, _| slot_gens.contains_key(slot));
        for (&slot, &req_gen) in &slot_gens {
            if last_slot_gen.get(&slot) != Some(&req_gen) {
                mode_failed.remove(&slot);
                slot_errors.remove(&slot);
            }
        }
        let wants = Wants {
            privacy,
            sessions,
            virtual_count,
            need_reload,
            capture,
        };
        let step = if let Some(f) = &facts {
            plan.step(wants, f, now)
        } else if let Some(step) = enabled.and_then(|on| plan.without_topology(wants, on, now)) {
            step
        } else {
            if stopping {
                break;
            }
            wait(if look_failures < LOOK_TRIES {
                BUSY
            } else {
                Duration::from_secs(5)
            });
            continue;
        };
        let mut busy = true;
        match step {
            Step::Idle => {
                busy = false;
                failures = 0;
                extend_failures = 0;
                let mut next_active = BTreeMap::new();
                if facts.as_ref().is_some_and(|f| f.virtual_active > 0) {
                    if slot_reqs.is_empty() {
                        if !mode_set {
                            match topology::apply_mode(mode) {
                                Ok(true) => mode_set = true,
                                Ok(false) => {}
                                Err(e) => {
                                    info!("{e:#}");
                                    mode_set = true;
                                }
                            }
                        }
                    } else {
                        let sources = topology::virtual_sources();
                        for (idx, (&slot, &req_res)) in slot_reqs.iter().enumerate() {
                            let Some((gdi_name, cur_w, cur_h)) = sources.get(idx) else {
                                continue;
                            };
                            let desired = req_res
                                .map(|(w, h)| Mode {
                                    width: w,
                                    height: h,
                                    hz: mode.hz,
                                })
                                .unwrap_or(mode);
                            let req_gen = slot_gens.get(&slot).copied().unwrap_or(0);
                            let (mut eff_w, mut eff_h) = (*cur_w, *cur_h);
                            if (*cur_w, *cur_h) == (desired.width, desired.height) {
                                mode_failed.remove(&slot);
                                slot_errors.remove(&slot);
                            } else if defer_modes
                                && req_res.is_some_and(|res| !written_resolutions.contains(&res))
                            {
                                slot_errors.insert(
                                    slot,
                                    "resolutionDeferredDuringIsolation".into(),
                                );
                            } else if mode_failed.get(&slot) != Some(&(desired.width, desired.height))
                            {
                                match topology::apply_mode_to(gdi_name, *cur_w, *cur_h, desired) {
                                    Ok(()) => {
                                        eff_w = desired.width;
                                        eff_h = desired.height;
                                        mode_failed.remove(&slot);
                                        slot_errors.remove(&slot);
                                        bump();
                                    }
                                    Err(e) => {
                                        warn!(slot, "{e:#}");
                                        let detail = crate::host::capture::wire_detail(&e);
                                        mode_failed.insert(slot, (desired.width, desired.height));
                                        slot_errors.insert(slot, detail);
                                    }
                                }
                            }
                            if last_slot_gen.get(&slot) != Some(&req_gen) {
                                if !privacy && let Some(&side) = positions.get(&req_gen)
                                    && let Err(err) = topology::position_virtual(gdi_name, side) {
                                    warn!(slot, "keeping Windows display position: {err:#}");
                                }
                                scale_errors.remove(&slot);
                                let manual = scales.get(&req_gen).copied();
                                if let Some(scale) = manual.or(primary_scale)
                                    && let Err(e) = topology::apply_scale(gdi_name, scale, manual.is_none())
                                {
                                    info!(slot, "keeping Windows display scale: {e:#}");
                                    if manual.is_some() {
                                        scale_errors.insert(slot);
                                    }
                                }
                            }
                            last_slot_gen.insert(slot, req_gen);
                            next_active.insert(
                                slot,
                                ActiveVirtual {
                                    name: gdi_name.trim_start_matches(r"\\.\").to_string(),
                                    width: eff_w,
                                    height: eff_h,
                                    mode_error: slot_errors.get(&slot).cloned().or_else(|| {
                                        scale_errors.contains(&slot).then(|| "virtualScaleFailed".into())
                                    }),
                                    applied_gen: req_gen,
                                },
                            );
                        }
                    }
                }
                let active_changed = {
                    let mut w = HUB.wants.lock().unwrap();
                    let changed = w.active_slots != next_active;
                    if changed {
                        w.active_slots = next_active;
                    }
                    if let Some(err) = w
                        .active_slots
                        .values()
                        .find_map(|av| av.mode_error.clone())
                    {
                        w.last_error = Some(err);
                    } else if !w.active_slots.is_empty() {
                        w.last_error = None;
                    }
                    changed
                };
                if active_changed {
                    publish_virtual();
                    crate::host::drivers::schedule_refresh();
                }
            }
            Step::Wait => {
                let since = *enabled_at.get_or_insert(now);
                if (wants.privacy || wants.virtual_count > 0) && now.duration_since(since) > APPEAR
                {
                    info!("displays: {}", topology::describe());
                    if wants.privacy {
                        fail("the virtual display didn't show up".into());
                    }
                    if wants.virtual_count > 0 {
                        fail_all_pending_virtual("the virtual display didn't show up".into());
                    }
                }
            }
            Step::Enable => {
                let mut modes: Vec<Mode> = slot_reqs
                    .values()
                    .flatten()
                    .map(|&(width, height)| Mode {
                        width,
                        height,
                        hz: mode.hz,
                    })
                    .collect();
                modes.push(mode);
                let gpu_name = crate::host::gpu::resolve_vdd_gpu_name();
                if capture == Capture::Empty && !still_empty() {
                    continue;
                }
                info!(
                    wanted_count,
                    ?modes,
                    gpu = gpu_name.as_deref().unwrap_or("default"),
                    ?capture,
                    ?facts,
                    "enabling the virtual display"
                );
                match device::write_settings(wanted_count, &modes, gpu_name.as_deref()) {
                    Ok(res) => {
                        written_count = wanted_count;
                        written_resolutions = res;
                    }
                    Err(e) => {
                        warn!("{e:#}");
                        written_count = wanted_count;
                        written_resolutions = device::resolution_list(&modes);
                    }
                }
                mode_failed.clear();
                last_slot_gen.clear();
                slot_errors.clear();
                extend_failures = 0;
                if let Err(e) = device::acquire_vdd_path() {
                    warn!("{e:#}");
                    device::release_vdd_path();
                    let detail = crate::host::capture::wire_detail(&e);
                    if wants.privacy {
                        fail(detail.clone());
                    }
                    if wants.virtual_count > 0 {
                        fail_all_pending_virtual(detail);
                    }
                } else {
                    let result = device::set_enabled(true);
                    if !wants.privacy && wants.virtual_count == 0 {
                        plan.fill_attempted(Instant::now());
                    }
                    match result {
                        Ok(()) => {
                            vdd_path_leased = true;
                            enabled_at = Some(Instant::now());
                            mode_set = false;
                            bump();
                        }
                        Err(e) => {
                            device::release_vdd_path();
                            warn!("{e:#}");
                            let detail = crate::host::capture::wire_detail(&e);
                            if wants.privacy {
                                fail(detail.clone());
                            }
                            if wants.virtual_count > 0 {
                                fail_all_pending_virtual(detail);
                            }
                        }
                    }
                }
            }
            Step::Disable => {
                if vdd_path_leased {
                    device::release_vdd_path();
                    vdd_path_leased = false;
                }
                info!(capture = ?wants.capture, ?facts, "disabling the virtual display");
                match device::set_enabled(false) {
                    Ok(()) => {
                        enabled_at = None;
                        mode_failed.clear();
                        last_slot_gen.clear();
                        slot_errors.clear();
                        extend_failures = 0;
                        let cleared = {
                            let mut w = HUB.wants.lock().unwrap();
                            let had = !w.active_slots.is_empty();
                            w.active_slots.clear();
                            had
                        };
                        if cleared {
                            publish_virtual();
                            crate::host::drivers::schedule_refresh();
                        }
                        bump();
                    }
                    Err(e) => {
                        warn!("{e:#}, trying again in a moment");
                        let detail = crate::host::capture::wire_detail(&e);
                        {
                            let mut w = HUB.wants.lock().unwrap();
                            w.last_error = Some(detail);
                        }
                        crate::host::drivers::schedule_refresh();
                        plan.disable_failed(Instant::now());
                    }
                }
            }
            Step::Backoff => {}
            Step::Extend => {
                extend_failures += 1;
                let r = topology::extend_virtual();
                match &r {
                    Ok(()) => {
                        mode_set = false;
                        mode_failed.clear();
                        last_slot_gen.clear();
                        slot_errors.clear();
                        bump();
                    }
                    Err(e) => warn!("{e:#}"),
                }
                let give_up = match &r {
                    Err(_) => extend_failures >= MAX_FAILURES,
                    Ok(()) => extend_failures > MAX_FAILURES,
                };
                if give_up {
                    info!("displays: {}", topology::describe());
                    fail_all_pending_virtual(match r {
                        Err(e) => crate::host::capture::wire_detail(&e),
                        Ok(()) => "Windows didn't extend the virtual display".into(),
                    });
                }
            }
            Step::Isolate => {
                info!("privacy mode: only the virtual display stays on the desktop");
                device::set_isolated(true);
                failures += 1;
                let r = topology::isolate();
                if r.is_ok() {
                    plan.isolated = true;
                    mode_set = false;
                    mode_failed.clear();
                    last_slot_gen.clear();
                    slot_errors.clear();
                    bump();
                }
                if let Err(e) = &r {
                    warn!("{e:#}");
                }
                let give_up = match &r {
                    Err(_) => failures >= MAX_FAILURES,
                    Ok(()) => failures > MAX_FAILURES,
                };
                if give_up {
                    if !plan.isolated {
                        device::set_isolated(false);
                    }
                    info!("displays: {}", topology::describe());
                    fail(match r {
                        Err(e) => crate::host::capture::wire_detail(&e),
                        Ok(()) => "Windows keeps putting the local displays back".into(),
                    });
                }
            }
            Step::Attach | Step::Prune => {
                let result = if step == Step::Attach {
                    info!("attaching the virtual display to the empty desktop");
                    topology::attach()
                } else {
                    info!(
                        "the local display was unplugged but is still on the desktop, leaving only the virtual display"
                    );
                    topology::isolate()
                };
                match result {
                    Ok(()) => {
                        mode_set = false;
                        mode_failed.clear();
                        last_slot_gen.clear();
                        slot_errors.clear();
                        bump();
                    }
                    Err(e) => warn!("{e:#}"),
                }
            }
            Step::Restore => {
                info!("restoring the local displays");
                match topology::restore() {
                    Ok(()) => {
                        restore_failures = 0;
                        plan.isolated = false;
                        device::set_isolated(false);
                        bump();
                    }
                    Err(e) => {
                        restore_failures += 1;
                        warn!("can't restore the local displays: {e:#}");
                    }
                }
            }
        }
        if blocker.as_ref().is_some_and(|b| !b.running()) {
            fail("the local input hooks stopped".into());
            continue;
        }
        let blocker_running = blocker.as_ref().is_some_and(Blocker::running);
        let on_changed = {
            let mut w = HUB.wants.lock().unwrap();
            let on = plan.isolated
                && step == Step::Idle
                && w.privacy(now)
                && !w.active_saver
                && blocker_running;
            let changed = w.on != on;
            if changed {
                w.on = on;
                if on {
                    w.last_error = None;
                    info!("privacy mode is on");
                }
            }
            super::publish(&w);
            if stopping && (step == Step::Idle || restore_failures >= MAX_FAILURES) {
                if restore_failures >= MAX_FAILURES {
                    warn!(
                        "stopping before local displays could be restored; leaving Isolated=1 for recovery"
                    );
                }
                break;
            }
            changed
        };
        if on_changed {
            crate::host::drivers::schedule_refresh();
        }
        let period = if busy || vdd_path_leased {
            BUSY
        } else if wants.privacy || wants.sessions || wants.virtual_count > 0 || enabled == Some(true)
        {
            WATCH
        } else {
            IDLE
        };
        wait(period);
    }
    if vdd_path_leased {
        device::release_vdd_path();
    }
    drop(blocker);
    let mut w = HUB.wants.lock().unwrap();
    w.running = false;
    w.on = false;
    w.set_usable(device::usable());
    super::publish(&w);
    HUB.wake.notify_all();
    info!("virtual display manager stopped");
}

fn still_empty() -> bool {
    HUB.wants.lock().unwrap().capture(Instant::now()) == Capture::Empty
}

pub(super) fn wait(period: Duration) {
    let mut w = HUB.wants.lock().unwrap();
    if w.stopping {
        drop(w);
        std::thread::sleep(Duration::from_millis(200));
        return;
    }
    if !w.poked {
        w = HUB
            .wake
            .wait_timeout_while(w, period, |w| !w.poked && !w.stopping)
            .unwrap()
            .0;
    }
    w.poked = false;
}

pub(super) fn recover() {
    desktop::follow();
    match device::enabled() {
        Ok(true) => {
            info!("the virtual display was left enabled, disabling it");
            if let Err(e) = device::set_enabled(false) {
                warn!("{e:#}");
            }
        }
        Ok(false) => {}
        Err(e) => warn!("{e:#}"),
    }
    device::release_vdd_path();
    if device::was_isolated() {
        info!("the local displays were left off by privacy mode, restoring them");
        if let Err(e) = topology::restore() {
            warn!("{e:#}");
        }
        device::set_isolated(false);
    }
}
