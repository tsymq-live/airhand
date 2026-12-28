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

#[cfg(test)]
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

pub(super) fn fits_custom_edid(width: u32, height: u32, hz: u32) -> bool {
    // MttVDD 25.7.23 dispinfo() computes pixel_rate = hz * (height + 4)^2 + 1000 and
    // hsync = pixel_rate / (height + 4), while CreateTargetMode() uses 32-bit
    // hz * width * height. Custom EDID 1.4 lifts range limits to 2550 MHz / 510 kHz,
    // which also stays well below u32::MAX.
    const MAX_PCLK_HZ: u64 = 2_550_000_000;
    const MAX_HSYNC_HZ: u64 = 510_000;
    let v_total = height as u64 + 4;
    let hz = hz as u64;
    let dispinfo_pclk = hz
        .saturating_mul(v_total)
        .saturating_mul(v_total)
        .saturating_add(1000);
    let dispinfo_hsync = hz.saturating_mul(v_total);
    let target_pclk = hz
        .saturating_mul(width as u64)
        .saturating_mul(height as u64);
    dispinfo_pclk <= MAX_PCLK_HZ && dispinfo_hsync <= MAX_HSYNC_HZ && target_pclk <= MAX_PCLK_HZ
}

pub(super) fn custom_edid() -> [u8; 256] {
    // Derived from bundled MttVDD.dll (25.7.23) hardcodedEdid (EDID 1.3 + CEA-861),
    // upgraded to EDID 1.4 with Range Limits +255 kHz offset (2550 MHz / 510 kHz).
    #[rustfmt::skip]
    let mut edid: [u8; 256] = [
        // Block 0 (EDID 1.4 Base Block)
        0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, // Header
        0x36, 0x94, 0x37, 0x13,                         // Manufacturer/Product (MttVDD)
        0xe7, 0x1e, 0xe7, 0x1e, 0x1c, 0x22,             // Serial, Week 28 / 2024
        0x01, 0x04,                                     // EDID 1.4
        0x80, 0x32, 0x1f, 0x78, 0x07,                   // Digital 8-bit, 50x31cm, gamma 2.2, Continuous Freq (bit 0 = 1)
        0xee, 0x95, 0xa3, 0x54, 0x4c, 0x99, 0x26, 0x0f, 0x50, 0x54, // Chromaticity
        0x00, 0x00, 0x00,                               // Established timings
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, // Standard timings 1..4
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, // Standard timings 5..8
        // DTD 1: 1920x1080@60Hz
        0x02, 0x3a, 0x80, 0x18, 0x71, 0x38, 0x2d, 0x40, 0x58,
        0x2c, 0x45, 0x00, 0x63, 0xc8, 0x10, 0x00, 0x00, 0x06,
        // Descriptor 2 (0x48..0x5a): Display Range Limits (0xFD)
        // offset_flags=0x08 (+255kHz max H), V=23..240Hz, H=15..510kHz, PCLK=2550MHz, Default GTF (0x00)
        0x00, 0x00, 0x00, 0xfd, 0x08, 0x17, 0xf0, 0x0f, 0xff,
        0xff, 0x00, 0x0a, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20,
        // Descriptor 3 (0x5a..0x6c): Dummy Descriptor (0x10)
        0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        // Descriptor 4 (0x6c..0x7e): Monitor Name ("VDD by MTT\n  ")
        0x00, 0x00, 0x00, 0xfc, 0x00, 0x56, 0x44, 0x44, 0x20,
        0x62, 0x79, 0x20, 0x4d, 0x54, 0x54, 0x0a, 0x20, 0x20,
        0x01,                                           // 1 extension block
        0x00,                                           // Block 0 checksum placeholder

        // Block 1 (CEA-861 Extension Block, matching MttVDD hardcodedEdid)
        0x02, 0x03, 0x20, 0x40, 0xe6, 0x06, 0x0d, 0x01,
        0xa2, 0xa2, 0x10, 0xe3, 0x05, 0xd8, 0x00, 0x67,
        0xd8, 0x5d, 0xc4, 0x01, 0x6e, 0x80, 0x00, 0x68,
        0x03, 0x0c, 0x00, 0x00, 0x00, 0x30, 0x00, 0x0b,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x8c,
    ];
    let sum0 = edid[..127].iter().copied().fold(0u8, u8::wrapping_add);
    edid[127] = 0u8.wrapping_sub(sum0);
    edid
}

fn push_res(list: &mut Vec<(u32, u32, Vec<u32>)>, w: u32, h: u32, hz: u32) {
    let hz = hz.clamp(24, 240);
    if let Some((_, _, rates)) = list.iter_mut().find(|(lw, lh, _)| (*lw, *lh) == (w, h)) {
        if !rates.contains(&hz) && fits_custom_edid(w, h, hz) {
            rates.push(hz);
        }
    } else {
        let rates = if hz == 60 {
            vec![60]
        } else if fits_custom_edid(w, h, hz) {
            vec![hz, 60]
        } else {
            vec![60]
        };
        list.push((w, h, rates));
    }
}

fn build_resolutions(modes: &[Mode]) -> Vec<(u32, u32, Vec<u32>)> {
    let mut list: Vec<(u32, u32, Vec<u32>)> = Vec::new();
    for m in modes {
        // Register the exact requested orientation first so Windows boots directly into native
        // portrait when requested, followed by the swapped orientation for reload-free rotation
        // and legacy fallback.
        push_res(&mut list, m.width, m.height, m.hz);
        if m.width != m.height {
            push_res(&mut list, m.height, m.width, m.hz);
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
    requested.into_iter().all(|res| written.contains(&res))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DisplayOrientation {
    Default,
    Rotate90,
}

pub(super) fn orientation_candidates(width: u32, height: u32) -> &'static [DisplayOrientation] {
    if height > width {
        &[DisplayOrientation::Default, DisplayOrientation::Rotate90]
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

pub(super) fn settings_xml(
    count: usize,
    modes: &[Mode],
    gpu_name: Option<&str>,
    custom_edid: bool,
) -> String {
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
    out.push_str(&format!(
        "    </resolutions>\n    <cursor>\n        <HardwareCursor>true</HardwareCursor>\n\
         \x20       <CursorMaxX>128</CursorMaxX>\n        <CursorMaxY>128</CursorMaxY>\n\
         \x20       <AlphaCursorSupport>true</AlphaCursorSupport>\n\
         \x20       <XorCursorSupportLevel>2</XorCursorSupportLevel>\n    </cursor>\n\
         \x20   <options>\n        <CustomEdid>{custom_edid}</CustomEdid>\n\
         \x20       <PreventSpoof>false</PreventSpoof>\n        <EdidCeaOverride>false</EdidCeaOverride>\n\
         \x20       <SDR10bit>false</SDR10bit>\n\
         \x20       <HDRPlus>false</HDRPlus>\n        <logging>false</logging>\n\
         \x20       <debuglogging>false</debuglogging>\n    </options>\n</vdd_settings>\n"
    ));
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
    fn custom_edid_has_valid_header_range_limits_and_checksums() {
        let edid = custom_edid();
        assert_eq!(edid.len(), 256);
        assert_eq!(edid[..8], [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]);
        assert_eq!(edid[8..12], [0x36, 0x94, 0x37, 0x13]);
        assert_eq!(edid[18..20], [0x01, 0x04]);
        assert_eq!(edid[0x4b], 0xfd);
        assert_eq!(edid[0x4c], 0x08);
        assert_eq!(edid[0x4d], 0x17);
        assert_eq!(edid[0x4e], 0xf0);
        assert_eq!(edid[0x4f], 0x0f);
        assert_eq!(edid[0x50], 0xff);
        assert_eq!(edid[0x51], 0xff);
        assert_eq!(edid[0x52], 0x00);
        assert_eq!(
            edid[..128].iter().copied().fold(0u8, u8::wrapping_add),
            0,
            "Block 0 checksum invalid"
        );
        assert_eq!(
            edid[128..].iter().copied().fold(0u8, u8::wrapping_add),
            0,
            "Block 1 checksum invalid"
        );
    }

    #[test]
    fn fits_custom_edid_supports_native_portrait_and_rejects_outliers() {
        assert!(!fits_mttvdd_edid(3168, 60));
        assert!(fits_custom_edid(1440, 3168, 60));
        assert!(fits_custom_edid(1440, 3168, 120));
        assert!(fits_custom_edid(1440, 3168, 144));
        assert!(fits_custom_edid(1080, 2400, 60));
        assert!(fits_custom_edid(1080, 2400, 120));
        assert!(fits_custom_edid(1080, 2400, 144));
        assert!(fits_custom_edid(1178, 2556, 120));
        assert!(fits_custom_edid(1290, 2796, 120));
        assert!(fits_custom_edid(2160, 3840, 120));
        assert!(!fits_custom_edid(1440, 3168, 240));
        assert!(!fits_custom_edid(2160, 3840, 240));
        assert!(!fits_custom_edid(3840, 2160, 240));
    }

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
            true,
        );
        let first = xml.find("<width>").unwrap();
        assert!(xml[first..].starts_with("<width>2560</width>\n            <height>1440</height>\n            <refresh_rate>144</refresh_rate>\n            <refresh_rate>60</refresh_rate>"));
        assert!(xml.contains("<width>1440</width>\n            <height>2560</height>"));
        assert!(xml.contains("<width>1100</width>\n            <height>1800</height>"));
        assert_eq!(
            xml.matches("<width>2560</width>\n            <height>1440</height>")
                .count(),
            1
        );
        assert_eq!(xml.matches("<width>").count(), COMMON.len() + 3);
        assert!(!xml.contains("g_refresh_rate"));
        assert!(xml.contains("<count>3</count>"));
        assert!(xml.contains("<CustomEdid>true</CustomEdid>"));
        for setting in [
            "<HardwareCursor>true</HardwareCursor>",
            "<CursorMaxX>128</CursorMaxX>",
            "<CursorMaxY>128</CursorMaxY>",
            "<AlphaCursorSupport>true</AlphaCursorSupport>",
            "<XorCursorSupportLevel>2</XorCursorSupportLevel>",
        ] {
            assert!(xml.contains(setting), "missing cursor setting {setting}");
        }
        assert!(xml.contains("<friendlyname>default</friendlyname>"));
        assert!(!xml.replace("<!--", "").replace("-->", "").contains("--"));
        let plain = settings_xml(
            1,
            &[Mode::default()],
            Some("NVIDIA GeForce RTX 4070 & Co"),
            false,
        );
        assert_eq!(
            plain.matches("<refresh_rate>60</refresh_rate>").count(),
            COMMON.len() + 1
        );
        assert!(plain.contains("<count>1</count>"));
        assert!(plain.contains("<CustomEdid>false</CustomEdid>"));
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
        assert_eq!(lines.next(), Some("1440, 2560, 144"));
        assert_eq!(lines.next(), Some("1440, 2560, 60"));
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
    fn portrait_modes_register_native_portrait_first_and_landscape_pair() {
        for hz in [60, 120] {
            let mode = Mode {
                width: 1440,
                height: 3168,
                hz,
            };
            let xml = settings_xml(1, &[mode], None, true);
            let first = xml.find("<width>").unwrap();
            assert!(
                xml[first..].starts_with(
                    "<width>1440</width>\n            <height>3168</height>"
                ),
                "unexpected xml for {hz}Hz: {}",
                &xml[first..]
            );
            assert!(xml.contains("<width>3168</width>\n            <height>1440</height>"));
            let txt = option_txt(1, &[mode]);
            let lines: Vec<&str> = txt.lines().collect();
            assert_eq!(lines[1], format!("1440, 3168, {hz}"));
            if hz == 60 {
                assert_eq!(lines[2], "3168, 1440, 60");
            } else {
                assert_eq!(lines[2], "1440, 3168, 60");
                assert_eq!(lines[3], format!("3168, 1440, {hz}"));
                assert_eq!(lines[4], "3168, 1440, 60");
            }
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
        assert_eq!(lines[1], "1440, 3168, 120");
        assert_eq!(lines[2], "1440, 3168, 60");
        assert_eq!(lines[3], "3168, 1440, 120");
        assert_eq!(lines[4], "3168, 1440, 60");
        assert_eq!(txt.matches("1440, 3168,").count(), 2);
        assert_eq!(txt.matches("3168, 1440,").count(), 2);
        assert_eq!(txt.matches("1080, 1920, 60").count(), 1);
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
        assert_eq!(lines[1], "1440, 3168, 60");
        assert_eq!(lines[2], "3168, 1440, 240");
        assert_eq!(lines[3], "3168, 1440, 60");

        let uhd_120 = option_txt(
            1,
            &[Mode {
                width: 2160,
                height: 3840,
                hz: 120,
            }],
        );
        let lines: Vec<&str> = uhd_120.lines().collect();
        assert_eq!(lines[1], "2160, 3840, 120");
        assert_eq!(lines[2], "2160, 3840, 60");
        assert_eq!(lines[3], "3840, 2160, 120");

        let uhd_240 = option_txt(
            1,
            &[Mode {
                width: 2160,
                height: 3840,
                hz: 240,
            }],
        );
        let lines: Vec<&str> = uhd_240.lines().collect();
        assert_eq!(lines[1], "2160, 3840, 60");
        assert_eq!(lines[2], "3840, 2160, 60");

        let phone_144 = option_txt(
            1,
            &[Mode {
                width: 1440,
                height: 3168,
                hz: 144,
            }],
        );
        let lines: Vec<&str> = phone_144.lines().collect();
        assert_eq!(lines[1], "1440, 3168, 144");
        assert_eq!(lines[2], "1440, 3168, 60");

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
    fn resolutions_covered_requires_exact_orientation() {
        assert!(!resolutions_covered(&[(1920, 1080)], [(1080, 1920)]));
        let written = resolution_list(&[Mode {
            width: 1440,
            height: 3168,
            hz: 60,
        }]);
        assert!(resolutions_covered(&written, [(1440, 3168), (3168, 1440), (1920, 1080)]));
        assert!(!resolutions_covered(&written, [(1440, 3168), (1080, 2400)]));
    }

    #[test]
    fn orientation_candidates_prefers_default_for_portrait() {
        assert_eq!(
            orientation_candidates(1440, 3168),
            &[DisplayOrientation::Default, DisplayOrientation::Rotate90]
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
