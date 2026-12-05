use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Lang {
    Zh = 1,
    En = 2,
}

impl Lang {
    #[cfg(any(not(windows), test))]
    pub fn from_tag(tag: &str) -> Lang {
        let primary = tag.trim().split(['-', '_', '.', '@']).next().unwrap_or("");
        if primary.eq_ignore_ascii_case("zh") {
            Lang::Zh
        } else {
            Lang::En
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Zh => "zh",
            Lang::En => "en",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        match code.trim() {
            "zh" => Some(Lang::Zh),
            "en" => Some(Lang::En),
            _ => None,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

fn decode(v: u8) -> Option<Lang> {
    match v {
        1 => Some(Lang::Zh),
        2 => Some(Lang::En),
        _ => None,
    }
}

pub fn current() -> Lang {
    if let Some(l) = decode(CURRENT.load(Ordering::Relaxed)) {
        return l;
    }
    let l = crate::config::settings().language.unwrap_or_else(system);
    match CURRENT.compare_exchange(0, l as u8, Ordering::Relaxed, Ordering::Relaxed) {
        Ok(_) => l,
        Err(v) => decode(v).unwrap_or(l),
    }
}

pub fn set(lang: Lang) -> bool {
    CURRENT.swap(lang as u8, Ordering::Relaxed) != lang as u8
}

pub fn is_zh() -> bool {
    current() == Lang::Zh
}

#[cfg(windows)]
pub fn system() -> Lang {
    const LANG_CHINESE: u16 = 0x04;
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    if id & 0x3ff == LANG_CHINESE {
        Lang::Zh
    } else {
        Lang::En
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn system() -> Lang {
    posix_lang(|k| std::env::var(k).ok())
}

#[cfg(target_os = "macos")]
pub fn system() -> Lang {
    let first = objc2::rc::autoreleasepool(|_| {
        let langs = objc2_foundation::NSLocale::preferredLanguages();
        (langs.count() > 0).then(|| langs.objectAtIndex(0).to_string())
    });
    first.map_or(Lang::En, |l| Lang::from_tag(&l))
}

#[cfg(any(not(any(windows, target_os = "macos")), test))]
fn posix_lang(var: impl Fn(&str) -> Option<String>) -> Lang {
    let get = |k: &str| var(k).filter(|v| !v.trim().is_empty());
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(get);
    let is_c = locale
        .as_deref()
        .is_none_or(|l| l == "C" || l == "POSIX" || l.starts_with("C."));
    let language = if is_c { None } else { get("LANGUAGE") };
    let tag = language
        .as_deref()
        .and_then(|l| l.split(':').find(|s| !s.is_empty()))
        .or(locale.as_deref());
    tag.map_or(Lang::En, Lang::from_tag)
}

macro_rules! tr {
    ($zh:literal, $en:literal $(, $($args:tt)*)?) => {
        if $crate::i18n::is_zh() { format!($zh $(, $($args)*)?) } else { format!($en $(, $($args)*)?) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        for t in [
            "zh",
            "zh-CN",
            "zh-Hans-CN",
            "zh_TW.UTF-8",
            "ZH_cn",
            "zh@pinyin",
        ] {
            assert_eq!(Lang::from_tag(t), Lang::Zh, "{t}");
        }
        for t in [
            "en",
            "en-US",
            "en_GB.UTF-8",
            "fr-FR",
            "ja_JP.UTF-8",
            "C",
            "POSIX",
            "C.UTF-8",
            "",
            "zhx",
        ] {
            assert_eq!(Lang::from_tag(t), Lang::En, "{t}");
        }
    }

    #[test]
    fn posix() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(posix_lang(env(&[])), Lang::En);
        assert_eq!(posix_lang(env(&[("LANG", "zh_CN.UTF-8")])), Lang::Zh);
        assert_eq!(
            posix_lang(env(&[("LANG", "zh_CN.UTF-8"), ("LC_ALL", "en_US.UTF-8")])),
            Lang::En
        );
        assert_eq!(
            posix_lang(env(&[
                ("LANG", "en_US.UTF-8"),
                ("LC_MESSAGES", "zh_CN.UTF-8")
            ])),
            Lang::Zh
        );
        assert_eq!(
            posix_lang(env(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "zh_CN:en")])),
            Lang::Zh
        );
        assert_eq!(
            posix_lang(env(&[("LANG", "fr_FR.UTF-8"), ("LANGUAGE", "fr:zh_CN")])),
            Lang::En
        );
        assert_eq!(
            posix_lang(env(&[("LANG", "C"), ("LANGUAGE", "zh_CN")])),
            Lang::En
        );
        assert_eq!(posix_lang(env(&[("LANGUAGE", "zh_CN")])), Lang::En);
        assert_eq!(
            posix_lang(env(&[("LANG", ""), ("LC_ALL", "zh_SG")])),
            Lang::Zh
        );
    }

    #[test]
    fn codes() {
        for l in [Lang::Zh, Lang::En] {
            assert_eq!(Lang::from_code(l.code()), Some(l));
        }
        for c in ["", "zh-CN", "EN", "system"] {
            assert_eq!(Lang::from_code(c), None, "{c}");
        }
    }

    #[test]
    fn switch() {
        let before = current();
        set(Lang::En);
        assert_eq!(tr!("中文 {}", "English {}", 1), "English 1");
        let n = 2;
        assert!(!set(Lang::En));
        assert!(set(Lang::Zh));
        assert_eq!(tr!("中文 {n}", "English {n}"), "中文 2");
        set(before);
    }
}
