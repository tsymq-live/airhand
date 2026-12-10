use super::Mode;

pub(super) const COMMON: [(u32, u32); 10] = [
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
    (1366, 768),
    (1280, 720),
    (1600, 900),
    (1920, 1200),
    (2560, 1600),
    (1280, 800),
    (3440, 1440),
];

pub(super) fn canonical_resolution((w, h): (u32, u32)) -> (u32, u32) {
    // Bundled MttVDD 25.7.23 computes pixel_rate = hz * (height + 4)^2 + 1000 against its
    // 550 MHz EDID cap, so tall portrait timings get pruned unless registered in landscape.
    (w.max(h), w.min(h))
}

pub(super) fn fits_mttvdd_edid(height: u32, hz: u32) -> bool {
    const MAX_PCLK_HZ: u64 = 550_000_000;
    const MAX_HSYNC_HZ: u64 = 255_000;
    let v_total = height as u64 + 4;
    let hz = hz as u64;
    hz.saturating_mul(v_total)
        .saturating_mul(v_total)
        .saturating_add(1000)
        <= MAX_PCLK_HZ
        && hz.saturating_mul(v_total) <= MAX_HSYNC_HZ
}

fn build_resolutions(modes: &[Mode]) -> Vec<(u32, u32, Vec<u32>)> {
    let mut list: Vec<(u32, u32, Vec<u32>)> = Vec::new();
    for m in modes {
        let (w, h) = canonical_resolution((m.width, m.height));
        let hz = m.hz.clamp(24, 240);
        if let Some((_, _, rates)) = list.iter_mut().find(|(lw, lh, _)| (*lw, *lh) == (w, h)) {
            if !rates.contains(&hz) {
                rates.push(hz);
            }
        } else {
            let rates = if hz == 60 {
                vec![60]
            } else if fits_mttvdd_edid(h, hz) {
                vec![hz, 60]
            } else {
                vec![60, hz]
            };
            list.push((w, h, rates));
        }
    }
    for (w, h) in COMMON {
        if !list.iter().any(|(lw, lh, _)| (*lw, *lh) == (w, h)) {
            list.push((w, h, vec![60]));
        }
    }
    list
}

pub(super) fn resolution_list(modes: &[Mode]) -> Vec<(u32, u32)> {
    build_resolutions(modes)
        .into_iter()
        .map(|(w, h, _)| (w, h))
        .collect()
}

pub(super) fn resolutions_covered(
    written: &[(u32, u32)],
    requested: impl IntoIterator<Item = (u32, u32)>,
) -> bool {
    requested
        .into_iter()
        .all(|res| written.contains(&canonical_resolution(res)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DisplayOrientation {
    Default,
    Rotate90,
}

pub(super) fn orientation_candidates(width: u32, height: u32) -> &'static [DisplayOrientation] {
    if height > width {
        &[DisplayOrientation::Rotate90, DisplayOrientation::Default]
    } else {
        &[DisplayOrientation::Default]
    }
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn settings_xml(count: usize, modes: &[Mode], gpu_name: Option<&str>) -> String {
    let count = count.clamp(1, airhand_proto::session::MAX_VIRTUAL_DISPLAYS);
    let list = build_resolutions(modes);
    let gpu = gpu_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(escape_xml)
        .unwrap_or_else(|| "default".to_string());
    let mut out = format!(
        "<?xml version='1.0' encoding='utf-8'?>\n\
         <!-- Written by Airhand Plus before it enables its virtual display: edits are overwritten. -->\n\
         <vdd_settings>\n    <monitors>\n        <count>{count}</count>\n    </monitors>\n\
         \x20   <gpu>\n        <friendlyname>{gpu}</friendlyname>\n    </gpu>\n    <resolutions>\n",
    );
    for (w, h, rates) in list {
        out.push_str(&format!(
            "        <resolution>\n            <width>{w}</width>\n            <height>{h}</height>\n"
        ));
        for r in rates {
            out.push_str(&format!("            <refresh_rate>{r}</refresh_rate>\n"));
        }
        out.push_str("        </resolution>\n");
    }
    out.push_str(
        "    </resolutions>\n    <options>\n        <CustomEdid>false</CustomEdid>\n\
         \x20       <PreventSpoof>false</PreventSpoof>\n        <EdidCeaOverride>false</EdidCeaOverride>\n\
         \x20       <HardwareCursor>true</HardwareCursor>\n        <SDR10bit>false</SDR10bit>\n\
         \x20       <HDRPlus>false</HDRPlus>\n        <logging>false</logging>\n\
         \x20       <debuglogging>false</debuglogging>\n    </options>\n</vdd_settings>\n",
    );
    out
}

pub(super) fn option_txt(count: usize, modes: &[Mode]) -> String {
    let count = count.clamp(1, airhand_proto::session::MAX_VIRTUAL_DISPLAYS);
    let list = build_resolutions(modes);
    let mut out = format!("{count}\n");
    for (w, h, rates) in list {
        for r in rates {
            out.push_str(&format!("{w}, {h}, {r}\n"));
        }
    }
    out
}

fn normalize_path(path: &str) -> String {
    let mut norm = path.trim().replace('/', "\\");
    while norm.ends_with('\\') {
        let b = norm.as_bytes();
        if b.len() == 3 && b[1] == b':' && b[2] == b'\\' {
            break;
        }
        norm.pop();
    }
    norm
}

pub(super) fn paths_equal(a: &str, b: &str) -> bool {
    normalize_path(a).eq_ignore_ascii_case(&normalize_path(b))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SavedVddPath {
    Present(String),
    Absent,
}

impl SavedVddPath {
    pub(super) fn from_registry(state: Option<&str>, value: Option<&str>) -> Option<Self> {
        match state.map(str::trim) {
            Some("present") => value
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| Self::Present(s.to_string())),
            Some("absent") => Some(Self::Absent),
            _ => None,
        }
    }

    pub(super) fn state_str(&self) -> &'static str {
        match self {
            Self::Present(_) => "present",
            Self::Absent => "absent",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AcquirePlan {
    pub save_backup: Option<SavedVddPath>,
    pub write_vdd_path: bool,
}

pub(super) fn plan_acquire(
    ours: &str,
    current: Option<&str>,
    existing_backup: Option<&SavedVddPath>,
    foreign_present: bool,
) -> AcquirePlan {
    let current = current.map(str::trim).filter(|s| !s.is_empty());
    let save_backup = if existing_backup.is_some() {
        None
    } else if let Some(cur) = current
        && !paths_equal(cur, ours)
    {
        Some(SavedVddPath::Present(cur.to_string()))
    } else if current.is_none() && foreign_present {
        Some(SavedVddPath::Absent)
    } else {
        None
    };
    let write_vdd_path = current.is_none_or(|cur| !paths_equal(cur, ours));
    AcquirePlan {
        save_backup,
        write_vdd_path,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ReleaseAction {
    Noop,
    Restore(String),
    DeleteVddPath,
    ClearBackupOnly,
}

pub(super) fn plan_release(
    ours: &str,
    current: Option<&str>,
    backup: Option<&SavedVddPath>,
) -> ReleaseAction {
    let Some(backup) = backup else {
        return ReleaseAction::Noop;
    };
    let current = current.map(str::trim).filter(|s| !s.is_empty());
    if let Some(cur) = current
        && !paths_equal(cur, ours)
    {
        return ReleaseAction::ClearBackupOnly;
    }
    match backup {
        SavedVddPath::Present(prev) => ReleaseAction::Restore(prev.clone()),
        SavedVddPath::Absent => ReleaseAction::DeleteVddPath,
    }
}

pub(super) fn should_delete_vdd_path_on_uninstall(
    ours: &str,
    current: Option<&str>,
    _foreign_present: bool,
) -> bool {
    let current = current.map(str::trim).filter(|s| !s.is_empty());
    current.is_some_and(|cur| paths_equal(cur, ours))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_put_the_wanted_mode_first() {
        let xml = settings_xml(
            3,
            &[
                Mode {
                    width: 2560,
                    height: 1440,
                    hz: 144,
                },
                Mode {
                    width: 1800,
                    height: 1100,
                    hz: 60,
                },
            ],
            None,
        );
        let first = xml.find("<width>").unwrap();
        assert!(xml[first..].starts_with("<width>2560</width>\n            <height>1440</height>\n            <refresh_rate>144</refresh_rate>\n            <refresh_rate>60</refresh_rate>"));
        assert_eq!(
            xml.matches("<width>2560</width>\n            <height>1440</height>")
                .count(),
            1
        );
        assert_eq!(xml.matches("<width>").count(), COMMON.len() + 1);
        assert!(!xml.contains("g_refresh_rate"));
        assert!(xml.contains("<count>3</count>"));
        assert!(xml.contains("<friendlyname>default</friendlyname>"));
        assert!(!xml.replace("<!--", "").replace("-->", "").contains("--"));
        let plain = settings_xml(1, &[Mode::default()], Some("NVIDIA GeForce RTX 4070 & Co"));
        assert_eq!(
            plain.matches("<refresh_rate>60</refresh_rate>").count(),
            COMMON.len()
        );
        assert!(plain.contains("<count>1</count>"));
        assert!(plain.contains("<friendlyname>NVIDIA GeForce RTX 4070 &amp; Co</friendlyname>"));
    }

    #[test]
    fn option_txt_formats_count_and_resolutions() {
        let txt = option_txt(
            2,
            &[Mode {
                width: 2560,
                height: 1440,
                hz: 144,
            }],
        );
        let mut lines = txt.lines();
        assert_eq!(lines.next(), Some("2"));
        assert_eq!(lines.next(), Some("2560, 1440, 144"));
        assert_eq!(lines.next(), Some("2560, 1440, 60"));
        assert!(txt.contains("1920, 1080, 60\n"));

        let clamped = option_txt(99, &[Mode { width: 1920, height: 1080, hz: 10 }]);
        assert_eq!(
            clamped.lines().next(),
            Some(airhand_proto::session::MAX_VIRTUAL_DISPLAYS.to_string().as_str())
        );
        assert_eq!(clamped.lines().nth(1), Some("1920, 1080, 24"));
    }

    #[test]
    fn paths_equal_normalizes_case_slashes_and_trailing_separators() {
        assert!(paths_equal(
            r"C:\ProgramData\AirhandPlus\VirtualDisplay",
            r"c:/programdata/airhandplus/virtualdisplay/ ",
        ));
        assert!(paths_equal(r"C:\", r"c:/"));
        assert!(!paths_equal(
            r"C:\VirtualDisplayDriver",
            r"C:\ProgramData\AirhandPlus\VirtualDisplay",
        ));
    }

    #[test]
    fn saved_vdd_path_round_trips_from_registry() {
        assert_eq!(
            SavedVddPath::from_registry(Some("present"), Some(r" C:\Sunshine\vdd ")),
            Some(SavedVddPath::Present(r"C:\Sunshine\vdd".into()))
        );
        assert_eq!(
            SavedVddPath::from_registry(Some("absent"), None),
            Some(SavedVddPath::Absent)
        );
        assert_eq!(SavedVddPath::from_registry(Some("present"), Some("  ")), None);
        assert_eq!(SavedVddPath::from_registry(None, Some(r"C:\x")), None);
        assert_eq!(SavedVddPath::Absent.state_str(), "absent");
        assert_eq!(SavedVddPath::Present("x".into()).state_str(), "present");
    }

    #[test]
    fn acquire_and_release_plans_preserve_foreign_vdd_path() {
        let ours = r"C:\ProgramData\AirhandPlus\VirtualDisplay";
        let foreign = r"C:\VirtualDisplayDriver";

        let p = plan_acquire(ours, Some(foreign), None, true);
        assert_eq!(p.save_backup, Some(SavedVddPath::Present(foreign.into())));
        assert!(p.write_vdd_path);

        // Retrying enable while a backup already exists must never overwrite the backup.
        let retry = plan_acquire(
            ours,
            Some(ours),
            Some(&SavedVddPath::Present(foreign.into())),
            true,
        );
        assert_eq!(retry.save_backup, None);
        assert!(!retry.write_vdd_path);

        // Foreign device relying on unset VDDPATH records Absent.
        let absent = plan_acquire(ours, None, None, true);
        assert_eq!(absent.save_backup, Some(SavedVddPath::Absent));
        assert!(absent.write_vdd_path);

        // Clean single-instance install without foreign device doesn't need backup.
        let clean = plan_acquire(ours, None, None, false);
        assert_eq!(clean.save_backup, None);
        assert!(clean.write_vdd_path);

        // Normal release restores previous value or deletes temporary key.
        assert_eq!(
            plan_release(ours, Some(ours), Some(&SavedVddPath::Present(foreign.into()))),
            ReleaseAction::Restore(foreign.into())
        );
        assert_eq!(
            plan_release(ours, Some(ours), Some(&SavedVddPath::Absent)),
            ReleaseAction::DeleteVddPath
        );
        assert_eq!(
            plan_release(ours, None, Some(&SavedVddPath::Present(foreign.into()))),
            ReleaseAction::Restore(foreign.into())
        );

        // If external software changed VDDPATH mid-lease, never clobber it.
        assert_eq!(
            plan_release(
                ours,
                Some(r"D:\OtherApp\vdd"),
                Some(&SavedVddPath::Present(foreign.into()))
            ),
            ReleaseAction::ClearBackupOnly
        );
        assert_eq!(plan_release(ours, Some(ours), None), ReleaseAction::Noop);
    }

    #[test]
    fn uninstall_only_deletes_vdd_path_when_pointing_to_airhand() {
        let ours = r"C:\ProgramData\AirhandPlus\VirtualDisplay";
        assert!(should_delete_vdd_path_on_uninstall(
            ours,
            Some(r"c:\programdata\airhandplus\virtualdisplay\"),
            false
        ));
        assert!(should_delete_vdd_path_on_uninstall(ours, Some(ours), true));
        assert!(!should_delete_vdd_path_on_uninstall(
            ours,
            Some(r"C:\VirtualDisplayDriver"),
            true
        ));
        assert!(!should_delete_vdd_path_on_uninstall(
            ours,
            Some(r"C:\VirtualDisplayDriver"),
            false
        ));
        assert!(!should_delete_vdd_path_on_uninstall(ours, None, false));
    }

    #[test]
    fn portrait_modes_register_canonical_landscape_timings() {
        for hz in [60, 120] {
            let mode = Mode {
                width: 1440,
                height: 3168,
                hz,
            };
            let xml = settings_xml(1, &[mode], None);
            let first = xml.find("<width>").unwrap();
            assert!(
                xml[first..].starts_with(
                    "<width>3168</width>\n            <height>1440</height>"
                ),
                "unexpected xml for {hz}Hz: {}",
                &xml[first..]
            );
            let txt = option_txt(1, &[mode]);
            assert_eq!(
                txt.lines().nth(1),
                Some(format!("3168, 1440, {hz}").as_str())
            );
        }

        let txt = option_txt(
            1,
            &[
                Mode {
                    width: 1440,
                    height: 3168,
                    hz: 120,
                },
                Mode {
                    width: 3168,
                    height: 1440,
                    hz: 60,
                },
                Mode {
                    width: 1080,
                    height: 1920,
                    hz: 60,
                },
            ],
        );
        let lines: Vec<&str> = txt.lines().collect();
        assert_eq!(lines[1], "3168, 1440, 120");
        assert_eq!(lines[2], "3168, 1440, 60");
        assert_eq!(txt.matches("3168, 1440,").count(), 2);
        assert_eq!(txt.matches("1920, 1080, 60").count(), 1);
    }

    #[test]
    fn edid_unsafe_refresh_rate_falls_back_to_60_first() {
        let phone_240 = option_txt(
            1,
            &[Mode {
                width: 1440,
                height: 3168,
                hz: 240,
            }],
        );
        let lines: Vec<&str> = phone_240.lines().collect();
        assert_eq!(lines[1], "3168, 1440, 60");
        assert_eq!(lines[2], "3168, 1440, 240");

        let uhd_144 = option_txt(
            1,
            &[Mode {
                width: 2160,
                height: 3840,
                hz: 144,
            }],
        );
        let lines: Vec<&str> = uhd_144.lines().collect();
        assert_eq!(lines[1], "3840, 2160, 60");
        assert_eq!(lines[2], "3840, 2160, 144");

        let phone_144 = option_txt(
            1,
            &[Mode {
                width: 1440,
                height: 3168,
                hz: 144,
            }],
        );
        let lines: Vec<&str> = phone_144.lines().collect();
        assert_eq!(lines[1], "3168, 1440, 144");
        assert_eq!(lines[2], "3168, 1440, 60");

        let qhd_144 = option_txt(
            1,
            &[Mode {
                width: 2560,
                height: 1440,
                hz: 144,
            }],
        );
        let lines: Vec<&str> = qhd_144.lines().collect();
        assert_eq!(lines[1], "2560, 1440, 144");
        assert_eq!(lines[2], "2560, 1440, 60");
    }

    #[test]
    fn resolutions_covered_matches_rotated_orientations() {
        let written = resolution_list(&[Mode {
            width: 1440,
            height: 3168,
            hz: 60,
        }]);
        assert!(resolutions_covered(&written, [(1440, 3168), (3168, 1440), (1080, 1920)]));
        assert!(!resolutions_covered(&written, [(1440, 3168), (1080, 2400)]));
    }

    #[test]
    fn orientation_candidates_prefers_rotate90_for_portrait() {
        assert_eq!(
            orientation_candidates(1440, 3168),
            &[DisplayOrientation::Rotate90, DisplayOrientation::Default]
        );
        assert_eq!(
            orientation_candidates(3168, 1440),
            &[DisplayOrientation::Default]
        );
        assert_eq!(
            orientation_candidates(1440, 1440),
            &[DisplayOrientation::Default]
        );
    }
}
