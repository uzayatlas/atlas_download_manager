//! The settings window (`DesktopSettingsComponent`, `CommonSettings`, `DesktopSettings`,
//! `SettingsPage.kt`): four pages of setting groups, each setting a key of
//! `config/appSettings.json` with the Kotlin name, default and range. A change is written at
//! once and applied to what runs: the engine (threads, parts, retries, user agent, certificates,
//! the incomplete extension, the speed limit, the server's last modified time, sparse files),
//! the user's download line (max concurrent), the API key check, the windows that read the file
//! when they open (dialogs, categories, folder), the language, font, theme, UI scale and size
//! and speed units of every window, the average speed, relative dates, icon labels, the
//! tracking of deleted files, the notification sounds, the API port and switch (`api_server`)
//! and the tray. Kept but not applied by the Rust app yet: the render API.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Map, Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::add::Shared;
use crate::ui::{SettingGroup, SettingRow, SettingsWindow};

/// What a setting looks like (`Configurable` and its renderer).
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Switch,
    Int(i64, i64),
    Text,
    /// JSON values and their titles.
    Choice(&'static [(&'static str, &'static str)]),
    Folder,
    /// Bytes per second, shown in KiB/s or MiB/s.
    Speed,
    /// Bytes, in KiB or MiB, within the range.
    Size(i64, i64),
    /// A button that opens another window.
    Navigate,
    /// A WAV file path with clear, play and pick (`SoundConfigurable`).
    Sound,
}

impl Kind {
    /// The kind numbers of `ui/settings.slint`.
    fn number(self) -> i32 {
        match self {
            Kind::Switch => 0,
            Kind::Int(..) => 1,
            Kind::Text => 2,
            Kind::Choice(_) => 3,
            Kind::Folder => 4,
            Kind::Speed | Kind::Size(..) => 5,
            Kind::Navigate => 6,
            Kind::Sound => 8,
        }
    }
}

struct Def {
    key: &'static str,
    title: &'static str,
    help: &'static str,
    kind: Kind,
}

const THEMES: &[(&str, &str)] = &[
    ("glass", "Atlas Glass"),
    ("system", "system"),
    ("dark", "Dark"),
    ("light", "Light"),
    ("obsidian", "Obsidian"),
    ("deep_ocean", "Deep Ocean"),
    ("twilight", "Twilight"),
    ("black", "Black"),
    ("light_gray", "Light Gray"),
];
const DARK_THEMES: &[(&str, &str)] = &[
    ("glass", "Atlas Glass"),
    ("dark", "Dark"),
    ("obsidian", "Obsidian"),
    ("deep_ocean", "Deep Ocean"),
    ("twilight", "Twilight"),
    ("black", "Black"),
];
const LIGHT_THEMES: &[(&str, &str)] = &[("light", "Light"), ("light_gray", "Light Gray")];
/// `languageList`: the null choice is the system's language.
const LANGUAGES: &[(&str, &str)] = &[
    ("", "System"),
    ("ar_SA", "العربية"),
    ("bn_BD", "বাংলা"),
    ("bqi_IR", "لری بختیاری"),
    ("ckb_IR", "کوردی"),
    ("cs_CZ", "Čeština"),
    ("de_DE", "Deutsch"),
    ("en_US", "English"),
    ("es_ES", "Español"),
    ("fa_IR", "فارسی"),
    ("fi_FI", "Suomi"),
    ("fr_FR", "Français"),
    ("hu_HU", "Magyar"),
    ("id_ID", "Bahasa Indonesia"),
    ("it_IT", "Italiano"),
    ("ja_JP", "日本語"),
    ("ka_GE", "ქართული"),
    ("ko_KR", "한국어"),
    ("lt_LT", "Lietuvių"),
    ("pl_PL", "Polski"),
    ("pt_BR", "Português (Brasil)"),
    ("ru_RU", "Русский"),
    ("sq_AL", "Shqip"),
    ("th_TH", "ไทย"),
    ("tr_TR", "Türkçe"),
    ("uk_UA", "Українська"),
    ("vi_VN", "Tiếng Việt"),
    ("zh_CN", "简体中文"),
    ("zh_TW", "繁體中文"),
];
const UI_SCALES: &[(&str, &str)] = &[
    ("", "Sistem (100%)"),
    ("0.8", "80%"),
    ("0.9", "90%"),
    ("1.1", "110%"),
    ("1.25", "125%"),
    ("1.5", "150%"),
    ("1.75", "175%"),
    ("2.0", "200%"),
];
const SIZE_UNITS: &[(&str, &str)] = &[("BinaryBytes", "KiB"), ("DecimalBytes", "KB")];
const SPEED_UNITS: &[(&str, &str)] = &[
    ("BinaryBytes", "KiB/s (1024 Bytes/s)"),
    ("DecimalBytes", "KB/s (1000 Bytes/s)"),
    ("BinaryBits", "Kib/s (1024 Bits/s)"),
    ("DecimalBits", "Kb/s (1000 Bits/s)"),
];
pub(crate) const SPEED_MODES: &[(&str, &str)] = &[
    ("Disabled", "disabled"),
    ("Enabled", "enabled"),
    ("EnabledWhenBessy", "enabled_when_bessy"),
];
const RENDER_APIS: &[(&str, &str)] = &[
    ("", "default"),
    ("DIRECT3D", "Direct3D"),
    ("OPENGL", "OpenGL"),
    ("SOFTWARE", "Software"),
];

const DEFS: &[Def] = &[
    Def {
        key: "theme",
        title: "settings_theme",
        help: "settings_theme_description",
        kind: Kind::Choice(THEMES),
    },
    Def {
        key: "defaultDarkTheme",
        title: "settings_default_dark_theme",
        help: "settings_default_dark_theme_description",
        kind: Kind::Choice(DARK_THEMES),
    },
    Def {
        key: "defaultLightTheme",
        title: "settings_default_light_theme",
        help: "settings_default_light_theme_description",
        kind: Kind::Choice(LIGHT_THEMES),
    },
    Def {
        key: "language",
        title: "settings_language",
        help: "",
        kind: Kind::Choice(LANGUAGES),
    },
    Def {
        key: "font",
        title: "settings_font",
        help: "settings_font_description",
        // `fonts::choices()`, read once from the system (`options`).
        kind: Kind::Choice(&[]),
    },
    Def {
        key: "uiScale",
        title: "settings_ui_scale",
        help: "settings_ui_scale_description",
        kind: Kind::Choice(UI_SCALES),
    },
    Def {
        key: "mergeTopBarWithTitleBar",
        title: "settings_compact_top_bar",
        help: "settings_compact_top_bar_description",
        kind: Kind::Switch,
    },
    Def {
        key: "showIconLabels",
        title: "settings_show_icon_labels",
        help: "settings_show_icon_labels_description",
        kind: Kind::Switch,
    },
    Def {
        key: "useRelativeDateTime",
        title: "settings_use_relative_date_time",
        help: "settings_use_relative_date_time_description",
        kind: Kind::Switch,
    },
    Def {
        key: "autoStartOnBoot",
        title: "settings_start_on_boot",
        help: "settings_start_on_boot_description",
        kind: Kind::Switch,
    },
    Def {
        key: "useSystemTray",
        title: "settings_use_system_tray",
        help: "settings_use_system_tray_description",
        kind: Kind::Switch,
    },
    Def {
        key: "sizeUnit",
        title: "settings_download_size_unit",
        help: "settings_download_size_unit_description",
        kind: Kind::Choice(SIZE_UNITS),
    },
    Def {
        key: "speedUnit",
        title: "settings_download_speed_unit",
        help: "settings_download_speed_unit_description",
        kind: Kind::Choice(SPEED_UNITS),
    },
    Def {
        key: "useAverageSpeed",
        title: "settings_show_average_speed",
        help: "settings_show_average_speed_description",
        kind: Kind::Switch,
    },
    Def {
        key: "notificationSound",
        title: "settings_notification_sound",
        help: "settings_notification_sound_description",
        kind: Kind::Switch,
    },
    Def {
        key: "generalNotificationSound",
        title: "settings_notification_sound_general",
        help: "settings_notification_sound_general_description",
        kind: Kind::Sound,
    },
    Def {
        key: "errorNotificationSound",
        title: "settings_notification_sound_error",
        help: "settings_notification_sound_error_description",
        kind: Kind::Sound,
    },
    Def {
        key: "successNotificationSound",
        title: "settings_notification_sound_success",
        help: "settings_notification_sound_success_description",
        kind: Kind::Sound,
    },
    Def {
        key: "showDownloadProgressDialog",
        title: "settings_show_download_progress_dialog",
        help: "settings_show_download_progress_dialog_description",
        kind: Kind::Switch,
    },
    Def {
        key: "showDownloadCompletionDialog",
        title: "settings_show_completion_dialog",
        help: "settings_show_completion_dialog_description",
        kind: Kind::Switch,
    },
    // Not in Kotlin.
    Def {
        key: "extractArchivesOnFinish",
        title: "settings_extract_archives",
        help: "settings_extract_archives_description",
        kind: Kind::Switch,
    },
    Def {
        key: "renderApi",
        title: "Render API",
        help: "Configures the Render API backend used by the application. A restart is required for the change to take effect.",
        kind: Kind::Choice(RENDER_APIS),
    },
    // Network
    Def {
        key: "proxy",
        title: "settings_use_proxy",
        help: "settings_use_proxy_description",
        kind: Kind::Navigate,
    },
    Def {
        key: "dns",
        title: "settings_dns",
        help: "settings_dns_description",
        kind: Kind::Navigate,
    },
    Def {
        key: "userAgent",
        title: "settings_default_user_agent",
        help: "settings_default_user_agent_description",
        kind: Kind::Text,
    },
    Def {
        key: "ignoreSSLCertificates",
        title: "settings_ignore_ssl_certificates",
        help: "settings_ignore_ssl_certificates_description",
        kind: Kind::Switch,
    },
    // Browser integration
    Def {
        key: "apiEnabled",
        title: "browser_integration",
        help: "settings_browser_integration_description",
        kind: Kind::Switch,
    },
    Def {
        key: "apiPort",
        title: "settings_browser_integration_server_port",
        help: "settings_browser_integration_server_port_description",
        kind: Kind::Int(0, 65000),
    },
    Def {
        key: "apiAuthEnabled",
        title: "settings_api_auth_enabled",
        help: "settings_api_auth_enabled_description",
        kind: Kind::Switch,
    },
    Def {
        key: "apiAuthKey",
        title: "settings_api_auth_key",
        help: "settings_api_auth_key_description",
        kind: Kind::Text,
    },
    // Download engine
    Def {
        key: "defaultDownloadFolder",
        title: "settings_default_download_folder",
        help: "settings_default_download_folder_description",
        kind: Kind::Folder,
    },
    Def {
        key: "useCategoryByDefault",
        title: "settings_use_category_by_default",
        help: "settings_use_category_by_default_description",
        kind: Kind::Switch,
    },
    Def {
        key: "useSpeedLimit",
        title: "settings_global_speed_limiter_enabled",
        help: "settings_global_speed_limiter_enabled_description",
        kind: Kind::Choice(SPEED_MODES),
    },
    Def {
        key: "speedLimit",
        title: "settings_global_speed_limiter",
        help: "settings_global_speed_limiter_description",
        kind: Kind::Speed,
    },
    Def {
        key: "threadCount",
        title: "settings_download_thread_count",
        help: "settings_download_thread_count_description",
        kind: Kind::Int(1, 256),
    },
    Def {
        key: "maxConcurrentDownloads",
        title: "settings_download_max_concurrent_downloads",
        help: "settings_download_max_concurrent_downloads_description",
        kind: Kind::Int(0, i32::MAX as i64),
    },
    Def {
        key: "maxDownloadRetryCount",
        title: "settings_download_max_retries_count",
        help: "settings_download_max_retries_count_description",
        kind: Kind::Int(0, 100),
    },
    Def {
        key: "dynamicPartCreation",
        title: "settings_dynamic_part_creation",
        help: "settings_dynamic_part_creation_description",
        kind: Kind::Switch,
    },
    Def {
        key: "minPartSize",
        title: "settings_min_part_size",
        help: "settings_min_part_size_description",
        kind: Kind::Size(1024, 2 * 1024 * 1024 * 1024),
    },
    Def {
        key: "perHostSettings",
        title: "settings_per_host_settings",
        help: "settings_per_host_settings_descriptions",
        kind: Kind::Navigate,
    },
    Def {
        key: "blockAddWhenLoading",
        title: "settings_block_add_when_loading",
        help: "settings_block_add_when_loading_description",
        kind: Kind::Switch,
    },
    Def {
        key: "useServerLastModifiedTime",
        title: "settings_use_server_last_modified_time",
        help: "settings_use_server_last_modified_time_description",
        kind: Kind::Switch,
    },
    Def {
        key: "trackDeletedFilesOnDisk",
        title: "settings_track_deleted_files_on_disk",
        help: "settings_track_deleted_files_on_disk_description",
        kind: Kind::Switch,
    },
    Def {
        key: "appendExtensionToIncompleteDownloads",
        title: "settings_append_extension_to_incomplete_downloads",
        help: "settings_append_extension_to_incomplete_downloads_description",
        kind: Kind::Switch,
    },
    Def {
        key: "deletePartialFileOnDownloadCancellation",
        title: "settings_delete_partial_file_on_download_cancellation",
        help: "settings_delete_partial_file_on_download_cancellation_description",
        kind: Kind::Switch,
    },
    Def {
        key: "useSparseFileAllocation",
        title: "settings_use_sparse_file_allocation",
        help: "settings_use_sparse_file_allocation_description",
        kind: Kind::Switch,
    },
];

/// A group: its title, the setting that shows or hides the rest (`mainConfigurable`, with the
/// value that shows them), and the settings.
struct GroupDef {
    title: &'static str,
    main: Option<(&'static str, &'static str)>,
    items: &'static [&'static str],
}

const PAGES: [(&str, &str); 4] = [
    ("appearance", "Colors"),
    ("download_engine", "DownSpeed"),
    ("network", "Network"),
    ("browser_integration", "Earth"),
];

fn groups(page: usize) -> &'static [GroupDef] {
    match page {
        0 => &[
            GroupDef {
                title: "",
                main: Some(("theme", "system")),
                items: &["defaultDarkTheme", "defaultLightTheme"],
            },
            GroupDef {
                title: "",
                main: None,
                items: &["language", "font", "uiScale"],
            },
            GroupDef {
                title: "",
                main: None,
                items: &[
                    "mergeTopBarWithTitleBar",
                    "showIconLabels",
                    "useRelativeDateTime",
                ],
            },
            GroupDef {
                title: "",
                main: None,
                items: &["autoStartOnBoot", "useSystemTray"],
            },
            GroupDef {
                title: "",
                main: None,
                items: &["sizeUnit", "speedUnit", "useAverageSpeed"],
            },
            GroupDef {
                title: "",
                main: Some(("notificationSound", "true")),
                items: &[
                    "generalNotificationSound",
                    "errorNotificationSound",
                    "successNotificationSound",
                ],
            },
            GroupDef {
                title: "",
                main: None,
                items: &["showDownloadProgressDialog", "showDownloadCompletionDialog"],
            },
            GroupDef {
                title: "",
                main: None,
                items: &["renderApi"],
            },
        ],
        1 => &[
            GroupDef {
                title: "",
                main: None,
                items: &[
                    "defaultDownloadFolder",
                    "useCategoryByDefault",
                    "extractArchivesOnFinish",
                ],
            },
            GroupDef {
                title: "",
                main: None,
                items: &[
                    "useSpeedLimit",
                    "speedLimit",
                    "threadCount",
                    "maxConcurrentDownloads",
                    "maxDownloadRetryCount",
                    "dynamicPartCreation",
                    "minPartSize",
                ],
            },
            GroupDef {
                title: "",
                main: None,
                items: &["perHostSettings", "blockAddWhenLoading"],
            },
            GroupDef {
                title: "",
                main: None,
                items: &["useServerLastModifiedTime"],
            },
            GroupDef {
                title: "",
                main: None,
                items: &[
                    "trackDeletedFilesOnDisk",
                    "appendExtensionToIncompleteDownloads",
                    "deletePartialFileOnDownloadCancellation",
                    "useSparseFileAllocation",
                ],
            },
        ],
        2 => &[GroupDef {
            title: "",
            main: None,
            items: &["proxy", "dns", "userAgent", "ignoreSSLCertificates"],
        }],
        _ => &[GroupDef {
            title: "",
            main: None,
            items: &["apiEnabled", "apiPort", "apiAuthEnabled", "apiAuthKey"],
        }],
    }
}

fn def(key: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.key == key)
}

/// `DefaultAppSettings`.
fn default(key: &str) -> Value {
    match key {
        "theme" | "defaultDarkTheme" => json!("glass"),
        "defaultLightTheme" => json!("light"),
        "language" | "font" | "uiScale" | "renderApi" => Value::Null,
        "showIconLabels"
        | "useRelativeDateTime"
        | "dynamicPartCreation"
        | "useAverageSpeed"
        | "showDownloadProgressDialog"
        | "showDownloadCompletionDialog"
        | "autoStartOnBoot"
        | "notificationSound"
        | "apiEnabled"
        | "useCategoryByDefault"
        | "blockAddWhenLoading"
        | "useSparseFileAllocation"
        | "useSystemTray"
        | "mergeTopBarWithTitleBar" => json!(true),
        "threadCount" => json!(8),
        "maxConcurrentDownloads" | "maxDownloadRetryCount" => json!(3),
        "useSpeedLimit" => json!("Disabled"),
        "speedLimit" => json!(256 * 1024),
        "minPartSize" => json!(512 * 1024),
        "apiPort" => json!(crate::integration::DEFAULT_PORT),
        "sizeUnit" | "speedUnit" => json!("BinaryBytes"),
        "defaultDownloadFolder" => json!(crate::paths::default_download_folder().to_string_lossy()),
        "userAgent"
        | "apiAuthKey"
        | "generalNotificationSound"
        | "errorNotificationSound"
        | "successNotificationSound" => json!(""),
        _ => json!(false),
    }
}

fn read(config: &Path) -> Map<String, Value> {
    match std::fs::read_to_string(config.join("appSettings.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    {
        Some(Value::Object(o)) => o,
        _ => Map::new(),
    }
}

fn value(map: &Map<String, Value>, key: &str) -> Value {
    map.get(key).cloned().unwrap_or_else(|| default(key))
}

/// The title of a choice. The language list starts with `System (<the system language>)`,
/// in English whatever the language (`languageConfig`).
/// The options of a choice: the fonts come from the system.
fn choice_options(key: &str, fixed: &'static [(&'static str, &'static str)]) -> &'static [(&'static str, &'static str)] {
    if key == "font" { crate::fonts::choices() } else { fixed }
}

fn option_title(key: &str, (id, title): (&str, &'static str)) -> String {
    if key == "font" && !id.is_empty() {
        // A family name, not a text key.
        return title.to_owned();
    }
    if key == "uiScale" && id.is_empty() {
        // `System (100%)`.
        return format!("{} (100%)", crate::tr::t("system"));
    }
    if key == "language" && id.is_empty() {
        let system = crate::tr::system_language();
        let name = LANGUAGES
            .iter()
            .find(|(c, _)| *c == system)
            .map_or("English", |(_, n)| *n);
        format!("System ({name})")
    } else {
        crate::tr::t_owned(title)
    }
}

/// A text of `appSettings.json` (empty for none).
pub(crate) fn text_at(config: &Path, key: &str) -> String {
    as_text(&value(&read(config), key))
}

/// `sizeUnit` and `speedUnit` of `appSettings.json` for every size and speed the app shows.
pub(crate) fn apply_units(config: &Path) {
    let map = read(config);
    let unit = |k: &str| crate::size_units::Unit::from_id(&as_text(&value(&map, k)));
    crate::size_units::set(unit("sizeUnit"), unit("speedUnit"));
}

/// `useAverageSpeed` of `appSettings.json` for the speed meter (`DownloadMonitor.useAverageSpeed`).
pub(crate) fn apply_average_speed(config: &Path) {
    let on = value(&read(config), "useAverageSpeed")
        .as_bool()
        .unwrap_or(true);
    crate::speed_meter::set_average(on);
}

/// `useRelativeDateTime` of `appSettings.json` for the date cells of the list.
pub(crate) fn apply_relative_dates(config: &Path) {
    let on = value(&read(config), "useRelativeDateTime")
        .as_bool()
        .unwrap_or(true);
    crate::dates::set_relative(on);
}

/// `trackDeletedFilesOnDisk` of `appSettings.json` (`RemovedDownloadsFromDiskTracker`), at
/// start and after a change.
pub(crate) fn apply_disk_tracker(shared: &Shared) {
    let on = flag_at(&shared.config_dir, "trackDeletedFilesOnDisk");
    let ctx = crate::disk_tracker::Context {
        engine: shared.engine.clone(),
        categories: shared.categories.clone(),
        runtime: shared.runtime.clone(),
    };
    crate::disk_tracker::set_enabled(&ctx, on);
}

/// `uiScale` of `appSettings.json`: 1 (`DEFAULT_UI_SCALE`) when missing or not a positive number.
pub(crate) fn ui_scale_at(config: &Path) -> f32 {
    value(&read(config), "uiScale")
        .as_f64()
        .filter(|f| f.is_finite() && *f > 0.0)
        .map_or(1.0, |f| f as f32)
}

/// A switch of `appSettings.json`, its default when missing.
pub(crate) fn flag_at(config: &Path, key: &str) -> bool {
    value(&read(config), key).as_bool().unwrap_or(false)
}

fn write(config: &Path, key: &str, v: Value) {
    let mut map = read(config);
    if v.is_null() {
        map.remove(key);
    } else {
        map.insert(key.to_string(), v);
    }
    let _ = std::fs::create_dir_all(config);
    // `Json { prettyPrint = true }`, as the Kotlin settings store writes it.
    let _ = std::fs::write(
        config.join("appSettings.json"),
        crate::integration::pretty(&Value::Object(map)),
    );
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `convertPositiveSizeToHumanReadable` with KiB and MiB: the number and the unit index.
fn size_parts(bytes: i64) -> (String, i32) {
    let mib = 1024 * 1024;
    let (unit, div) = if bytes >= mib { (1, mib) } else { (0, 1024) };
    let n = (bytes as f64 / div as f64 * 100.0).round() / 100.0;
    (format!("{n}"), unit)
}

/// The describe line of a setting (`describe`).
fn describe(key: &str, v: &Value, all: &Map<String, Value>) -> (String, bool) {
    let on = v.as_bool().unwrap_or(false);
    let toggled = if on {
        crate::tr::t("enabled")
    } else {
        crate::tr::t("disabled")
    }
    .to_string();
    let text = match key {
        "threadCount" => {
            let n = v.as_i64().unwrap_or(8);
            let mut s = crate::tr::tf(
                "settings_download_thread_count_describe",
                &[("count", &n.to_string())],
            );
            if n > 32 {
                s.push('\n');
                s.push_str(crate::tr::t(
                    "settings_download_thread_count_with_large_value_describe",
                ));
            }
            s
        }
        "maxConcurrentDownloads" => match v.as_i64().unwrap_or(3) {
            0 => crate::tr::t("unlimited").into(),
            n => n.to_string(),
        },
        "maxDownloadRetryCount" => match v.as_i64().unwrap_or(3) {
            0 => crate::tr::t("settings_download_max_retries_count_describe_no_retries").into(),
            n => crate::tr::tf(
                "settings_download_max_retries_count_describe_n_retries",
                &[("count", &n.to_string())],
            ),
        },
        "minPartSize" => crate::ui::human_size(v.as_i64().unwrap_or(0)),
        "speedLimit" => crate::ui::human_speed(v.as_i64().unwrap_or(0)),
        "useSpeedLimit" => match v.as_str().unwrap_or("Disabled") {
            "Enabled" => crate::tr::t("limited").into(),
            "EnabledWhenBessy" => {
                crate::tr::t("settings_global_speed_limiter_enabled_describe_when_bessy").into()
            }
            _ => crate::tr::t("unlimited").into(),
        },
        "useAverageSpeed" => if on {
            crate::tr::t("average_speed")
        } else {
            crate::tr::t("exact_speed")
        }
        .into(),
        "userAgent" => {
            if as_text(v).trim().is_empty() {
                crate::tr::t("disabled").into()
            } else {
                String::new()
            }
        }
        "apiPort" => crate::tr::tf(
            "settings_browser_integration_server_port_describe",
            &[(
                "port",
                &v.as_i64()
                    .unwrap_or(i64::from(crate::integration::DEFAULT_PORT))
                    .to_string(),
            )],
        ),
        "apiAuthKey" => if valid_key(&as_text(v)) {
            crate::tr::t("enabled")
        } else {
            crate::tr::t("disabled")
        }
        .into(),
        "defaultDownloadFolder" => crate::tr::tf(
            "settings_default_download_folder_describe",
            &[("folder", &as_text(v))],
        ),
        "generalNotificationSound" | "errorNotificationSound" | "successNotificationSound" => {
            if as_text(v).is_empty() {
                crate::tr::t("default").into()
            } else {
                as_text(v)
            }
        }
        "proxy" => crate::proxy_settings::describe(
            &crate::add::shared()
                .map(|s| s.config_dir.clone())
                .unwrap_or_default(),
        ),
        "dns" => crate::dns_settings::describe(
            &crate::add::shared()
                .map(|s| s.config_dir.clone())
                .unwrap_or_default(),
        ),
        "perHostSettings" => String::new(),
        _ => match def(key).map(|d| d.kind) {
            Some(Kind::Switch) => toggled,
            // An enum shows its describe only when it differs from the item title.
            _ => String::new(),
        },
    };
    let _ = all;
    let error =
        key == "defaultDownloadFolder" && !crate::add::can_use_as_folder(Path::new(&as_text(v)));
    (text, error)
}

/// `ThemeInfo.color`: the theme's surface, gray for the system theme.
fn theme_color(id: &str) -> Option<slint::Color> {
    let rgb = match id {
        "system" => 0x808080,
        "glass" => 0x0A84FF,
        "dark" => 0x2A2B2F,
        "light" => 0xF2F2F2,
        "obsidian" => 0x22222A,
        "deep_ocean" => 0x242F3D,
        "twilight" => 0x1E1B29,
        "black" => 0x1A1F26,
        "light_gray" => 0xE0E0E0,
        _ => return None,
    };
    Some(slint::Color::from_argb_encoded(0xFF00_0000 | rgb))
}

/// `ApiKeyUtil.generateKey`: 24 letters and digits.
fn generate_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    // `RandomState` keys come from the system's random source.
    let state = std::collections::hash_map::RandomState::new();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    (0..24u32)
        .map(|i| {
            let mut h = state.build_hasher();
            h.write_u32(i);
            h.write_u128(nanos);
            CHARS[(h.finish() % CHARS.len() as u64) as usize] as char
        })
        .collect()
}

/// The API key default (`generateKey()`) written when the file has none.
/// Fix: Kotlin keeps the generated key in memory only until another setting is saved, so the
/// key shown on the page (and typed into the browser extension) changed at each start.
fn keep_generated_key(config: &Path) {
    if read(config)
        .get("apiAuthKey")
        .and_then(Value::as_str)
        .is_none()
    {
        write(config, "apiAuthKey", json!(generate_key()));
        crate::integration::reload_settings(config);
    }
}

/// `ApiKeyUtil.isValidKey`: not blank.
fn valid_key(key: &str) -> bool {
    !key.trim().is_empty()
}

fn row(key: &str, map: &Map<String, Value>) -> SettingRow {
    let Some(d) = def(key) else {
        return SettingRow::default();
    };
    let v = value(map, key);
    let (describe, error) = describe(key, &v, map);
    let mut r = SettingRow {
        key: key.into(),
        kind: d.kind.number(),
        title: crate::tr::t_owned(d.title).into(),
        help: crate::tr::t_owned(d.help).into(),
        describe: describe.into(),
        error,
        enabled: true,
        on: v.as_bool().unwrap_or(false),
        text: as_text(&v).into(),
        ..SettingRow::default()
    };
    match d.kind {
        Kind::Choice(options) => {
            let options = choice_options(key, options);
            let current = as_text(&v);
            let index = options
                .iter()
                .position(|(id, _)| *id == current)
                .unwrap_or(0);
            r.index = index as i32;
            r.text = option_title(key, options[index]).into();
            r.options = ModelRc::new(VecModel::from(
                options
                    .iter()
                    .map(|o| option_title(key, *o).into())
                    .collect::<Vec<slint::SharedString>>(),
            ));
            // `ThemeConfigurable` and `FontConfigurable`: the name as the describe line, in `lg`
            // type; the themes with their colors.
            if matches!(
                key,
                "theme" | "defaultDarkTheme" | "defaultLightTheme" | "font"
            ) {
                r.describe = option_title(key, options[index]).into();
                r.large = true;
            }
            if key == "font" {
                r.fonts = ModelRc::new(VecModel::from(
                    crate::fonts::families()
                        .into_iter()
                        .map(slint::SharedString::from)
                        .collect::<Vec<_>>(),
                ));
            } else {
                let colors: Vec<slint::Color> = options
                    .iter()
                    .filter_map(|(id, _)| theme_color(id))
                    .collect();
                if colors.len() == options.len() {
                    r.swatches = ModelRc::new(VecModel::from(colors));
                }
            }
        }
        Kind::Speed | Kind::Size(..) => {
            let (n, unit) = size_parts(v.as_i64().unwrap_or(0));
            r.text = n.into();
            r.index = unit;
            let units: &[&str] = if d.kind == Kind::Speed {
                &["KiB/s", "MiB/s"]
            } else {
                &["KiB", "MiB"]
            };
            r.options = ModelRc::new(VecModel::from(
                units
                    .iter()
                    .map(|u| (*u).into())
                    .collect::<Vec<slint::SharedString>>(),
            ));
        }
        Kind::Navigate => r.text = crate::tr::t("change").into(),
        _ => {}
    }
    // `speedLimitConfig.enabled`: only while the limiter is on.
    if key == "speedLimit" {
        r.enabled = value(map, "useSpeedLimit").as_str() != Some("Disabled");
    }
    r
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Settings>>> = const { RefCell::new(None) };
}

struct Settings {
    window: SettingsWindow,
    shared: Rc<Shared>,
}

/// `openSettings`: one window, brought to the front when open.
pub fn open() {
    if let Some(s) = OPEN.with(|o| o.borrow().clone()) {
        s.window.window().set_minimized(false);
        let _ = s.window.show();
        return;
    }
    let Some(shared) = crate::add::shared() else {
        return;
    };
    keep_generated_key(&shared.config_dir);
    let Ok(window) = SettingsWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    let s = Rc::new(Settings { window, shared });
    s.wire();
    s.fill();
    if s.window.show().is_ok() {
        crate::add::center(&s.window, 800.0, 600.0);
    }
    OPEN.with(|o| *o.borrow_mut() = Some(s));
}

fn with_open(f: impl FnOnce(&Rc<Settings>)) {
    if let Some(s) = OPEN.with(|o| o.borrow().clone()) {
        f(&s);
    }
}

/// A setting changed outside the settings window (the tray's speed limit mode, a server that
/// could not start); an open window shows it.
pub(crate) fn change(key: &str, v: Value) {
    if let Some(shared) = crate::add::shared() {
        write(&shared.config_dir, key, v);
        apply(&shared, key);
    }
    with_open(|s| s.fill());
}

impl Settings {
    fn fill(&self) {
        // The page names follow the language too.
        self.window.set_pages(ModelRc::new(VecModel::from(
            PAGES
                .iter()
                .map(|(name, icon)| crate::ui::SideItem {
                    key: (*name).into(),
                    title: crate::tr::t(name).into(),
                    icon: crate::ui::icon(icon),
                    count: "".into(),
                })
                .collect::<Vec<_>>(),
        )));
        let page = self.window.get_page().max(0) as usize;
        let map = read(&self.shared.config_dir);
        let groups: Vec<SettingGroup> = groups(page)
            .iter()
            .map(|g| {
                let (main, show) = match g.main {
                    Some((key, shows)) => (row(key, &map), as_text(&value(&map, key)) == shows),
                    None => (SettingRow::default(), true),
                };
                SettingGroup {
                    title: crate::tr::t_owned(g.title).into(),
                    has_main: g.main.is_some(),
                    main,
                    show_nested: show,
                    rows: ModelRc::new(VecModel::from(
                        g.items.iter().map(|k| row(k, &map)).collect::<Vec<_>>(),
                    )),
                }
            })
            .collect();
        self.window.set_groups(ModelRc::new(VecModel::from(groups)));
    }

    /// Writes a value, applies it, and shows the page again.
    fn set(&self, key: &str, v: Value) {
        write(&self.shared.config_dir, key, v);
        apply(&self.shared, key);
        self.fill();
    }

    fn wire(self: &Rc<Self>) {
        let w = &self.window;
        w.on_drag({
            let weak = w.as_weak();
            move || {
                if let Some(w) = weak.upgrade() {
                    crate::add::drag(w.window());
                }
            }
        });
        w.on_minimize({
            let weak = w.as_weak();
            move || {
                if let Some(w) = weak.upgrade() {
                    w.window().set_minimized(true);
                }
            }
        });
        w.on_maximize({
            let weak = w.as_weak();
            move || {
                if let Some(w) = weak.upgrade() {
                    let max = !w.window().is_maximized();
                    w.window().set_maximized(max);
                    w.set_window_maximized(max);
                }
            }
        });
        w.on_dismiss(|| {
            if let Some(s) = OPEN.with(|o| o.borrow_mut().take()) {
                let _ = s.window.hide();
            }
        });
        w.on_page_changed(|| with_open(|s| s.fill()));
        w.on_toggled(|key, on| with_open(|s| s.set(&key, json!(on))));
        w.on_text_edited(|key, text| {
            with_open(|s| {
                let Some(d) = def(&key) else {
                    return;
                };
                match d.kind {
                    Kind::Int(min, max) => {
                        if let Ok(n) = text.trim().parse::<i64>() {
                            let n = n.clamp(min, max);
                            write(&s.shared.config_dir, &key, json!(n));
                            apply(&s.shared, &key);
                            if n.to_string() != text.trim() {
                                s.fill();
                            } else {
                                s.refresh_describe();
                            }
                        }
                    }
                    Kind::Speed | Kind::Size(..) => {
                        if let Ok(n) = text.trim().parse::<f64>() {
                            let map = read(&s.shared.config_dir);
                            let (_, unit) = size_parts(value(&map, &key).as_i64().unwrap_or(0));
                            let bytes = (n.clamp(0.0, 1000.0)
                                * if unit == 1 { 1024.0 * 1024.0 } else { 1024.0 })
                                as i64;
                            let bytes = match d.kind {
                                Kind::Size(min, max) => bytes.clamp(min, max),
                                _ => bytes.max(1),
                            };
                            write(&s.shared.config_dir, &key, json!(bytes));
                            apply(&s.shared, &key);
                            s.refresh_describe();
                        }
                    }
                    _ => {
                        write(&s.shared.config_dir, &key, json!(text.to_string()));
                        apply(&s.shared, &key);
                        s.refresh_describe();
                    }
                }
            })
        });
        w.on_step(|key, d| {
            with_open(|s| {
                let Some(def) = def(&key) else {
                    return;
                };
                let map = read(&s.shared.config_dir);
                let v = value(&map, &key).as_i64().unwrap_or(0);
                let next = match def.kind {
                    Kind::Int(min, max) => (v + i64::from(d)).clamp(min, max),
                    Kind::Speed | Kind::Size(..) => {
                        let (_, unit) = size_parts(v);
                        let step = if unit == 1 { 1024 * 1024 } else { 1024 };
                        let next = (v + i64::from(d) * step).max(1);
                        match def.kind {
                            Kind::Size(min, max) => next.clamp(min, max),
                            _ => next,
                        }
                    }
                    _ => return,
                };
                s.set(&key, json!(next));
            })
        });
        w.on_field_done(|| with_open(|s| s.fill()));
        w.on_picked(|key, index| {
            with_open(|s| {
                let Some(d) = def(&key) else {
                    return;
                };
                match d.kind {
                    Kind::Choice(options) => {
                        let options = choice_options(&key, options);
                        let Some((id, _)) = options.get(index as usize) else {
                            return;
                        };
                        let v = if id.is_empty() {
                            Value::Null
                        } else if key.as_str() == "uiScale" {
                            id.parse::<f64>().map_or(Value::Null, |f| json!(f))
                        } else {
                            json!(id)
                        };
                        s.set(&key, v);
                    }
                    Kind::Speed | Kind::Size(..) => {
                        // Another unit keeps the number (`currentUnit`).
                        let map = read(&s.shared.config_dir);
                        let v = value(&map, &key).as_i64().unwrap_or(0);
                        let (n, _) = size_parts(v);
                        let n: f64 = n.parse().unwrap_or(0.0);
                        let bytes = (n * if index == 1 { 1024.0 * 1024.0 } else { 1024.0 }) as i64;
                        let bytes = match d.kind {
                            Kind::Size(min, max) => bytes.clamp(min, max),
                            _ => bytes.max(1),
                        };
                        s.set(&key, json!(bytes));
                    }
                    _ => {}
                }
            })
        });
        w.on_browse(|key| {
            with_open(|s| {
                #[cfg(windows)]
                {
                    let map = read(&s.shared.config_dir);
                    let current = PathBuf::from(as_text(&value(&map, &key)));
                    let _ = current;
                    if let Some(folder) =
                        crate::shell::pick_folder(crate::tr::t("settings_default_download_folder"))
                    {
                        s.set(&key, json!(folder));
                    }
                }
                let _ = (s, key);
            })
        });
        // `SoundConfigurableRenderer`: clear the file, play it (`actualPlay`, a beep without
        // one) or pick a `wav` file, starting in the folder of the current one.
        w.on_sound(|key, action| {
            with_open(|s| {
                let Some(d) = def(&key) else {
                    return;
                };
                let current = as_text(&value(&read(&s.shared.config_dir), &key));
                match action.as_str() {
                    "clear" => s.set(&key, json!("")),
                    "play" => crate::sound::actual_play(&current),
                    #[cfg(windows)]
                    "pick" => {
                        let folder = (!current.is_empty())
                            .then(|| Path::new(&current).parent().map(Path::to_path_buf))
                            .flatten()
                            .filter(|f| f.is_dir());
                        if let Some(file) =
                            crate::shell::pick_file(crate::tr::t(d.title), folder.as_deref(), "wav")
                        {
                            s.set(&key, json!(file));
                        }
                    }
                    _ => {}
                }
            })
        });
        w.on_navigate(|key| match key.as_str() {
            "proxy" => with_open(|s| s.open_proxy()),
            "dns" => with_open(|s| s.open_dns()),
            "perHostSettings" => crate::per_host_window::open(),
            _ => {}
        });
        w.on_proxy_changed(|| {
            with_open(|s| {
                let e = s.proxy_edit();
                s.window
                    .set_proxy_can_save(crate::proxy_settings::can_save(&e));
            })
        });
        w.on_proxy_save(|| {
            with_open(|s| {
                let e = s.proxy_edit();
                if !crate::proxy_settings::can_save(&e) {
                    return;
                }
                if crate::proxy_settings::save_edit(&s.shared.config_dir, &e).is_ok() {
                    s.shared
                        .engine
                        .set_proxy(crate::proxy_settings::load(&s.shared.config_dir));
                }
                s.window.set_proxy_open(false);
                s.fill();
            })
        });
        // `openSystemProxySettings`.
        w.on_proxy_system_settings(|| {
            #[cfg(windows)]
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", "ms-settings:network-proxy"])
                .spawn();
        });
        w.on_dns_changed(|| {
            with_open(|s| {
                let w = &s.window;
                w.set_dns_can_save(crate::dns_settings::can_save(
                    w.get_dns_https(),
                    &w.get_dns_address(),
                ));
            })
        });
        w.on_dns_save(|| {
            with_open(|s| {
                let w = &s.window;
                if crate::dns_settings::can_save(w.get_dns_https(), &w.get_dns_address()) {
                    let _ = crate::dns_settings::write(
                        &s.shared.config_dir,
                        w.get_dns_https(),
                        &w.get_dns_address(),
                    );
                    w.set_dns_open(false);
                    s.fill();
                }
            })
        });
    }

    fn open_proxy(&self) {
        let e = crate::proxy_settings::read_edit(&self.shared.config_dir);
        let w = &self.window;
        w.set_proxy_mode(e.mode);
        w.set_proxy_type(e.kind);
        w.set_proxy_host(e.host.clone().into());
        w.set_proxy_port(e.port.to_string().into());
        w.set_proxy_auth(e.use_auth);
        w.set_proxy_user(e.username.clone().into());
        w.set_proxy_pass(e.password.clone().into());
        w.set_proxy_excludes(e.excludes.clone().into());
        w.set_proxy_pac(e.pac.clone().into());
        w.set_proxy_can_save(crate::proxy_settings::can_save(&e));
        w.set_proxy_open(true);
    }

    /// The dialog's fields; the port as `IntTextField(1..65535)` keeps it.
    fn proxy_edit(&self) -> crate::proxy_settings::Edit {
        let w = &self.window;
        crate::proxy_settings::Edit {
            mode: w.get_proxy_mode(),
            kind: w.get_proxy_type(),
            host: w.get_proxy_host().to_string(),
            port: w
                .get_proxy_port()
                .trim()
                .parse::<i32>()
                .map_or(8080, |p| p.clamp(1, 65535)),
            use_auth: w.get_proxy_auth(),
            username: w.get_proxy_user().to_string(),
            password: w.get_proxy_pass().to_string(),
            excludes: w.get_proxy_excludes().to_string(),
            pac: w.get_proxy_pac().to_string(),
        }
    }

    fn open_dns(&self) {
        let (https, address) = crate::dns_settings::read(&self.shared.config_dir);
        let w = &self.window;
        w.set_dns_https(https);
        w.set_dns_address(address.clone().into());
        w.set_dns_can_save(crate::dns_settings::can_save(https, &address));
        w.set_dns_open(true);
    }

    /// The describe lines again without touching the field being typed in.
    fn refresh_describe(&self) {
        let map = read(&self.shared.config_dir);
        let groups = self.window.get_groups();
        for gi in 0..slint::Model::row_count(&groups) {
            let Some(g) = slint::Model::row_data(&groups, gi) else {
                continue;
            };
            for ri in 0..slint::Model::row_count(&g.rows) {
                if let Some(mut r) = slint::Model::row_data(&g.rows, ri) {
                    let (text, error) = describe(&r.key, &value(&map, &r.key), &map);
                    r.describe = text.into();
                    r.error = error;
                    slint::Model::set_row_data(&g.rows, ri, r);
                }
            }
        }
    }
}

/// Applies a changed setting to what runs.
fn apply(shared: &Shared, key: &str) {
    let map = read(&shared.config_dir);
    let engine = &shared.engine;
    let int = |k: &str| value(&map, k).as_i64().unwrap_or(0);
    let flag = |k: &str| value(&map, k).as_bool().unwrap_or(false);
    match key {
        "threadCount"
        | "minPartSize"
        | "maxDownloadRetryCount"
        | "dynamicPartCreation"
        | "appendExtensionToIncompleteDownloads"
        | "userAgent"
        | "ignoreSSLCertificates"
        | "useServerLastModifiedTime"
        | "useSparseFileAllocation" => {
            engine.update_settings(|s| apply_engine(s, &map));
        }
        "maxConcurrentDownloads" => shared.manual.set_max_concurrent(int(key) as i32),
        "useSpeedLimit" | "speedLimit" => {
            engine.set_global_speed_limit(
                crate::integration::Settings::load(&shared.config_dir).global_speed_limit,
            );
        }
        "apiEnabled" | "apiPort" => crate::api_server::settings_changed(&shared.config_dir),
        #[cfg(windows)]
        "useSystemTray" => {
            crate::tray::apply(shared);
            crate::ui::tray_changed();
        }
        "apiAuthEnabled" | "apiAuthKey" => crate::integration::reload_settings(&shared.config_dir),
        "defaultDownloadFolder" => {
            let folder = as_text(&value(&map, key));
            let previous = shared.save_location();
            if !folder.trim().is_empty() {
                shared
                    .categories
                    .move_folders(&previous, Path::new(&folder));
            }
            let _ = crate::integration::set_save_location(&shared.config_dir, &folder);
        }
        #[cfg(windows)]
        "autoStartOnBoot" => crate::shell::set_auto_start(flag(key)),
        "mergeTopBarWithTitleBar" => crate::ui::set_merge_top_bar(flag(key)),
        "showIconLabels" => crate::ui::set_icon_labels(flag(key)),
        "language" => crate::ui::language_changed(Some(&as_text(&value(&map, key)))),
        "font" => crate::ui::font_changed(&as_text(&value(&map, key))),
        "theme" | "defaultDarkTheme" | "defaultLightTheme" => {
            crate::ui::theme_changed(&shared.config_dir)
        }
        "uiScale" => crate::ui::ui_scale_changed(&shared.config_dir),
        "sizeUnit" | "speedUnit" => apply_units(&shared.config_dir),
        "useAverageSpeed" => apply_average_speed(&shared.config_dir),
        // The list shows it at its next refresh, within a second.
        "useRelativeDateTime" => apply_relative_dates(&shared.config_dir),
        "trackDeletedFilesOnDisk" => apply_disk_tracker(shared),
        _ => {}
    }
    let _ = flag;
}

/// The engine settings of `appSettings.json` (at start and after a change).
pub fn apply_engine(settings: &mut atlas_engine::Settings, map: &Map<String, Value>) {
    let int = |k: &str| value(map, k).as_i64().unwrap_or(0);
    settings.thread_count = int("threadCount").clamp(1, 256) as usize;
    settings.min_part_size = int("minPartSize").max(1024);
    settings.max_download_retry_count = int("maxDownloadRetryCount").clamp(0, 100) as u32;
    settings.dynamic_part_creation = value(map, "dynamicPartCreation").as_bool().unwrap_or(true);
    settings.append_extension_to_incomplete_downloads =
        value(map, "appendExtensionToIncompleteDownloads")
            .as_bool()
            .unwrap_or(false);
    let agent = as_text(&value(map, "userAgent"));
    settings.user_agent = if agent.trim().is_empty() {
        atlas_engine::http::DEFAULT_USER_AGENT.to_string()
    } else {
        agent
    };
    settings.ignore_ssl_certificates = value(map, "ignoreSSLCertificates")
        .as_bool()
        .unwrap_or(false);
    settings.use_server_last_modified_time = value(map, "useServerLastModifiedTime")
        .as_bool()
        .unwrap_or(false);
    settings.use_sparse_file_allocation = value(map, "useSparseFileAllocation")
        .as_bool()
        .unwrap_or(true);
}

/// `appSettings.json` as the engine reads it at start.
pub fn engine_settings_at_start(config: &Path, settings: &mut atlas_engine::Settings) {
    apply_engine(settings, &read(config));
    // The release has yt-dlp and ffmpeg next to the app (`package.mjs`), for page videos.
    settings.tools_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("tools")));
    settings.update_tools = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_keys() {
        assert_eq!(size_parts(512 * 1024), ("512".into(), 0));
        assert_eq!(size_parts(3 * 1024 * 1024 / 2), ("1.5".into(), 1));
        assert!(valid_key("short"));
        assert!(!valid_key("  "));
        let key = generate_key();
        assert_eq!(key.len(), 24);
        assert!(key.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(key, generate_key());
        assert_eq!(value(&Map::new(), "mergeTopBarWithTitleBar"), json!(true));
        let map = Map::new();
        assert_eq!(value(&map, "threadCount"), json!(8));
        let mut s = atlas_engine::Settings::new("x");
        apply_engine(&mut s, &map);
        assert_eq!((s.thread_count, s.max_download_retry_count), (8, 3));
        assert!(s.user_agent.starts_with("Mozilla"));
    }
}
