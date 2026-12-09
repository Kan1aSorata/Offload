//! 国际化支持：支持简体中文（zh）、日语（ja）、英语（en）三语及跟随系统（auto）。

use serde::{Deserialize, Serialize};

/// 生效的界面与通知语言
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Locale {
    Zh,
    Ja,
    En,
}

/// 用户配置中的语言选项
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    Auto,
    Zh,
    Ja,
    En,
}

impl Language {
    pub fn resolve(self) -> Locale {
        match self {
            Self::Auto => Locale::detect(),
            Self::Zh => Locale::Zh,
            Self::Ja => Locale::Ja,
            Self::En => Locale::En,
        }
    }
}

impl Locale {
    /// 从 BCP 47 / POSIX 语言标签解析受支持的语言
    pub fn from_tag(tag: &str) -> Option<Self> {
        let lower = tag.trim().to_ascii_lowercase();
        let primary = lower.split(['-', '_', '.', '@']).next().unwrap_or("");
        match primary {
            "zh" => Some(Self::Zh),
            "ja" | "jp" => Some(Self::Ja),
            "en" => Some(Self::En),
            _ => None,
        }
    }

    /// 检测系统首选语言：macOS 读 `CFLocaleCopyPreferredLanguages`，Windows 读 `GetUserDefaultLocaleName`，再回退环境变量
    pub fn detect() -> Self {
        #[cfg(target_os = "macos")]
        if let Some(l) = detect_macos_locale() {
            return l;
        }
        #[cfg(target_os = "windows")]
        if let Some(l) = detect_windows_locale() {
            return l;
        }
        detect_env_locale().unwrap_or(Self::En)
    }

    pub fn unknown_camera(self) -> &'static str {
        match self {
            Self::Zh => "未知相机",
            Self::Ja => "不明なカメラ",
            Self::En => "Unknown Camera",
        }
    }

    pub fn untitled_folder(self) -> &'static str {
        match self {
            Self::Zh => "未命名",
            Self::Ja => "名称未設定",
            Self::En => "Untitled",
        }
    }

    pub fn default_target_name(self) -> &'static str {
        match self {
            Self::Zh => "目标盘",
            Self::Ja => "保存先ドライブ",
            Self::En => "Destination",
        }
    }

    pub fn default_card_name(self) -> &'static str {
        match self {
            Self::Zh => "未命名卡",
            Self::Ja => "名称未設定カード",
            Self::En => "Untitled Card",
        }
    }
}

fn detect_env_locale() -> Option<Locale> {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            if let Some(l) = Locale::from_tag(&val) {
                return Some(l);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn detect_macos_locale() -> Option<Locale> {
    use core_foundation::array::CFArray;
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;
    use core_foundation_sys::array::CFArrayRef;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> CFArrayRef;
    }

    unsafe {
        let arr_ref = CFLocaleCopyPreferredLanguages();
        if arr_ref.is_null() {
            return None;
        }
        let langs: CFArray<CFString> = CFArray::wrap_under_create_rule(arr_ref);
        for lang in langs.iter() {
            let s = lang.to_string();
            if let Some(l) = Locale::from_tag(&s) {
                return Some(l);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn detect_windows_locale() -> Option<Locale> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
    }

    let mut buf = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 1 {
        return None;
    }
    let tag = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
    Locale::from_tag(&tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bcp47_and_posix_tags() {
        assert_eq!(Locale::from_tag("zh-Hans-CN"), Some(Locale::Zh));
        assert_eq!(Locale::from_tag("zh_CN.UTF-8"), Some(Locale::Zh));
        assert_eq!(Locale::from_tag("ja-JP"), Some(Locale::Ja));
        assert_eq!(Locale::from_tag("ja_JP.UTF-8"), Some(Locale::Ja));
        assert_eq!(Locale::from_tag("en-US"), Some(Locale::En));
        assert_eq!(Locale::from_tag("en_GB"), Some(Locale::En));
        assert_eq!(Locale::from_tag("fr-FR"), None);
    }

    #[test]
    fn explicit_language_resolves_directly() {
        assert_eq!(Language::Zh.resolve(), Locale::Zh);
        assert_eq!(Language::Ja.resolve(), Locale::Ja);
        assert_eq!(Language::En.resolve(), Locale::En);
    }
}
