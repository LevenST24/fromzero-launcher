use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use tauri::AppHandle;
use tauri::Manager;

/// What a file leaves out is as in `default`.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct GlassSettings {
    pub glass_blur: i32,
    pub glass_fps: i32,
    pub strength: i32,
    pub chroma: f64,
    pub squircle_n: f64,
    pub search_height: i32,
    pub search_offset: i32,
    pub results_height: i32,

    // New Liquid Glass properties
    pub edge_hl: f64,
    pub specular: f64,
    pub fresnel: f64,
    pub corner_radius: f64,
    pub z_radius: f64,
    pub opacity: f64,
    pub distortion: f64,
    pub saturation: f64,
    pub brightness: f64,
    pub tint_strength: f64,
    pub bevel_mode: bool,
    /// Version of the glass look the visual parameters were tuned for.
    /// Missing (0) = settings saved before the v0.3 shader rewrite.
    #[serde(default)]
    pub style_version: u32,
}

/// Bump when the shader changes enough that old visual parameters no longer
/// make sense, or when a default changes; `migrate_style` then brings
/// settings saved for an older look up to date.
pub const GLASS_STYLE_VERSION: u32 = 4;

impl GlassSettings {
    /// Bring settings saved for an older look up to date. Those from before
    /// version 2 were tuned for another shader: their optical parameters are
    /// reset; layout (search bar, results height, corner radius) and FPS are
    /// kept. Later versions changed one default each, and a value other than
    /// the old default is the user's own.
    pub fn migrate_style(&mut self) {
        if self.style_version >= GLASS_STYLE_VERSION {
            return;
        }
        let new = Self::default();
        // Version 3 made room for a seventh row.
        if self.style_version < 3 && self.results_height == 280 {
            self.results_height = new.results_height;
        }
        // Version 4 rounds the corners more.
        if self.squircle_n == 4.5 {
            self.squircle_n = new.squircle_n;
        }
        if self.style_version >= 2 {
            self.style_version = GLASS_STYLE_VERSION;
            return;
        }
        *self = Self {
            glass_fps: self.glass_fps,
            search_height: self.search_height,
            search_offset: self.search_offset,
            results_height: self.results_height,
            corner_radius: self.corner_radius,
            ..Self::default()
        };
    }
}

impl Default for GlassSettings {
    fn default() -> Self {
        Self {
            glass_blur: 10,
            glass_fps: 60,
            strength: 28,
            chroma: 0.12,
            squircle_n: 2.5,
            search_height: 46,
            search_offset: 10,
            results_height: 327,
            edge_hl: 0.60,
            specular: 0.60,
            fresnel: 1.00,
            corner_radius: 30.0,
            z_radius: 36.0,
            opacity: 1.00,
            distortion: 0.00,
            saturation: 0.15,
            brightness: -0.12,
            tint_strength: 0.15,
            bevel_mode: false,
            style_version: GLASS_STYLE_VERSION,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub shortcut: String,
    pub theme: String,
    pub web_engines: HashMap<String, String>,
    pub web_fallback: bool,
    /// A chosen keyword and the display name of an indexed app.
    pub app_aliases: HashMap<String, String>,
    pub recent_apps: Vec<String>,
    pub autostart: bool,
    /// Extra directories scanned for portable apps / games (.exe), e.g. E:\galgame
    pub custom_app_dirs: Vec<String>,
    pub glass_settings: GlassSettings,
}

fn default_shortcut() -> String {
    "Ctrl+Alt+Space".to_string()
}

/// What `b` was up to 0.4.0.
const BAIDU: &str = "https://baidu.com/s?wd={}";
const BING: &str = "https://www.bing.com/search?q={}";
const CHATGPT: &str = "https://chatgpt.com/?hints=search&q={}";

fn default_web_engines() -> HashMap<String, String> {
    [
        ("g", "https://google.com/search?q={}"),
        ("b", BING),
        ("gpt", CHATGPT),
        ("gh", "https://github.com/search?q={}"),
    ]
    .map(|(prefix, url)| (prefix.to_string(), url.to_string()))
    .into()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shortcut: default_shortcut(),
            theme: "dark".to_string(),
            web_engines: default_web_engines(),
            web_fallback: true,
            app_aliases: HashMap::new(),
            recent_apps: Vec::new(),
            autostart: false,
            custom_app_dirs: Vec::new(),
            glass_settings: GlassSettings::default(),
        }
    }
}

impl Settings {
    /// Files up to 0.4.0 hold the search engines of that time. `b` now means
    /// Bing, and ChatGPT comes with it. `bi` stays for those used to it, and so
    /// does whatever the user wrote.
    fn replace_baidu(&mut self) {
        if self.web_engines.get("b").is_some_and(|url| url == BAIDU) {
            self.web_engines.insert("b".into(), BING.into());
            self.web_engines
                .entry("gpt".into())
                .or_insert_with(|| CHATGPT.into());
        }
    }

    /// Before saving what the settings window sends: the search engines can
    /// only be changed in the file, and the window's copy of them is as old as
    /// the launcher's start.
    pub fn keep_from_file(&mut self, file: Settings) {
        self.web_engines = file.web_engines;
        self.recent_apps = file.recent_apps;
    }
}

pub fn get_settings_path(app_handle: &AppHandle) -> Option<PathBuf> {
    let mut config_dir = app_handle.path().app_config_dir().ok()?;
    // Ensure parent directory exists
    let _ = fs::create_dir_all(&config_dir);
    config_dir.push("settings.json");
    Some(config_dir)
}

/// The usual slips of a line added by hand: no comma before it, one left at the
/// end, or the signs of a Chinese input method.
fn mend_commas(json: &str) -> String {
    let mut mended = String::with_capacity(json.len() + 1);
    let mut in_text = false;
    let mut escaped = false;
    // The last sign before the blanks, and where it ends.
    let mut last = (' ', 0);
    for c in json.chars() {
        let c = match c {
            '，' if !in_text => ',',
            '：' if !in_text => ':',
            c => c,
        };
        if !in_text && !c.is_whitespace() {
            let (before, end) = last;
            if c == '"' && (before.is_ascii_alphanumeric() || "\"}]".contains(before)) {
                mended.insert(end, ',');
            } else if "}]".contains(c) && before == ',' {
                mended.remove(end - 1);
            }
        }
        mended.push(c);
        if in_text || !c.is_whitespace() {
            last = (c, mended.len());
        }
        if c == '"' && !escaped {
            in_text = !in_text;
        }
        escaped = in_text && c == '\\' && !escaped;
    }
    mended
}

/// Reads a settings file, which people also edit by hand: with a byte order
/// mark, as some editors write, and leaving out the entries that make no
/// sense. False if something was left out.
fn parse_settings(content: &str) -> (Settings, bool) {
    let content = content.trim_start_matches('\u{FEFF}');
    if let Ok(settings) = serde_json::from_str(content) {
        return (settings, true);
    }
    let content = mend_commas(content);
    if let Ok(settings) = serde_json::from_str(&content) {
        return (settings, true);
    }
    let mut good = serde_json::Map::new();
    if let Ok(serde_json::Value::Object(entries)) = serde_json::from_str(&content) {
        for (key, value) in entries {
            let entry = serde_json::Map::from_iter([(key.clone(), value.clone())]);
            if serde_json::from_value::<Settings>(entry.into()).is_ok() {
                good.insert(key, value);
            }
        }
    }
    let settings = serde_json::from_value(good.into()).unwrap_or_default();
    (settings, false)
}

/// None unless the file can be read as a whole.
pub fn load_intact(app_handle: &AppHandle) -> Option<Settings> {
    let content = fs::read(get_settings_path(app_handle)?).ok()?;
    let (mut settings, complete) = parse_settings(&String::from_utf8_lossy(&content));
    settings.replace_baidu();
    complete.then_some(settings)
}

pub fn load_settings(app_handle: &AppHandle) -> Settings {
    let Some(path) = get_settings_path(app_handle) else {
        return Settings::default();
    };
    let Ok(content) = fs::read(&path) else {
        return Settings::default();
    };
    let (mut settings, complete) = parse_settings(&String::from_utf8_lossy(&content));
    if !complete {
        // The next save replaces the file. Keep what the user wrote.
        let copy = path.with_file_name("settings.broken.json");
        eprintln!("[FromZero] Settings file has errors, kept as {copy:?}");
        let _ = fs::write(copy, &content);
    }
    settings.glass_settings.glass_fps = settings.glass_settings.glass_fps.clamp(15, 60);
    settings.glass_settings.migrate_style();
    settings.replace_baidu();
    if settings.shortcut == "Shift+Q" {
        settings.shortcut = default_shortcut();
    }
    // Older recordings stored "Control"; normalize to "Ctrl" for
    // consistent display (both parse identically for registration).
    if settings.shortcut.split('+').any(|p| p == "Control") {
        settings.shortcut = settings
            .shortcut
            .split('+')
            .map(|p| if p == "Control" { "Ctrl" } else { p })
            .collect::<Vec<_>>()
            .join("+");
    }
    settings
}

/// For the user: the settings window shows it.
fn not_written(e: std::io::Error) -> String {
    format!("设置文件无法写入（{e}）")
}

pub fn save_settings(app_handle: &AppHandle, settings: &Settings) -> Result<(), String> {
    use std::fs::File;
    use std::io::Write;

    if let Some(path) = get_settings_path(app_handle) {
        // The frontend does not round-trip style_version; anything it saves
        // was edited against the current shader.
        let mut settings = settings.clone();
        settings.glass_settings.style_version = GLASS_STYLE_VERSION;
        let content = serde_json::to_string_pretty(&settings)
            .map_err(|e| format!("Failed to serialize settings: {}", e))?;

        let mut tmp_path = path.clone();
        // Construct filename cleanly to avoid set_extension side-effects
        tmp_path.pop();
        tmp_path.push("settings.json.tmp");

        // Write temporary file and sync to disk
        let written = File::create(&tmp_path)
            .and_then(|mut file| {
                file.write_all(content.as_bytes())?;
                file.sync_all()
            })
            .map_err(not_written);
        if written.is_err() {
            let _ = fs::remove_file(&tmp_path);
            return written;
        }

        // Replaces the old file in one step, on Windows too.
        let replace_res = fs::rename(&tmp_path, &path).map_err(not_written);

        // Clean up temp file on failure to avoid leaking temp files
        if replace_res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }

        replace_res
    } else {
        Err("Failed to resolve settings path".to_string())
    }
}

/// Whether the user switched the launcher off under Windows' own startup apps
/// (Task Manager, or Settings > Apps > Startup).
#[cfg(target_os = "windows")]
pub fn startup_disabled_in_windows(app_name: &str) -> bool {
    use windows::core::{w, HSTRING};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY};
    let mut state = [0u8; 12];
    let mut len = state.len() as u32;
    // SAFETY: the buffer and its length outlive the call.
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"),
            &HSTRING::from(app_name),
            RRF_RT_REG_BINARY,
            None,
            Some(state.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    // The first byte is even while the entry is on; the last eight say when
    // it was switched off.
    found.is_ok() && state[0] % 2 == 1
}

/// Writes the command Windows runs at login again, with the path in quotes.
/// The plugin leaves them out, and Windows then cuts the command at the first
/// space: `C:\Program Files\...` shows up in Task Manager as "Program", and
/// does not start where a `C:\Program.exe` exists.
#[cfg(target_os = "windows")]
fn quote_autostart_path(app_name: &str, exe: &std::path::Path) -> Result<(), String> {
    use windows::core::{w, HSTRING};
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    let command = HSTRING::from(format!("\"{}\" --autostart", exe.display()));
    let bytes = (command.len() + 1) * 2;
    // SAFETY: an HSTRING ends with a zero, so the value is as long as said.
    let done = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            &HSTRING::from(app_name),
            REG_SZ.0,
            Some(command.as_ptr().cast()),
            bytes as u32,
        )
    };
    done.ok().map_err(|e| e.message())
}

pub fn apply_autostart_setting(app_handle: &tauri::AppHandle, enabled: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    let autostart_manager = app_handle.autolaunch();

    if enabled {
        autostart_manager.enable().map_err(|e| e.to_string())?;
        #[cfg(target_os = "windows")]
        if let Ok(exe) = std::env::current_exe() {
            quote_autostart_path(&app_handle.package_info().name, &exe)?;
        }
    } else {
        // If the key is already missing (e.g. manually deleted or not yet registered),
        // disable returns os error 2. We robustly ignore this expected error.
        if let Err(e) = autostart_manager.disable() {
            let err_msg = e.to_string();
            if !err_msg.contains("os error 2") && !err_msg.contains("找不到指定的文件") {
                return Err(err_msg);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_default_values() {
        let settings = Settings::default();
        assert_eq!(settings.shortcut, "Ctrl+Alt+Space");
        assert_eq!(settings.theme, "dark");
        assert!(!settings.autostart);
        assert!(settings.recent_apps.is_empty());
        assert!(settings.web_engines.contains_key("g"));
        assert_eq!(settings.web_engines["g"], "https://google.com/search?q={}");
    }

    /// Reads what Windows itself writes, so it needs the real registry.
    #[cfg(target_os = "windows")]
    #[test]
    fn startup_switched_off_in_task_manager() {
        use windows::core::{w, HSTRING};
        use windows::Win32::System::Registry::{
            RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_BINARY,
        };
        let name = format!("fromzero-test-{}", std::process::id());
        let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
        let set = |first: u8| {
            let state = [
                first, 0, 0, 0, 0x4F, 0x5E, 0xA1, 0x2B, 0x11, 0x5C, 0xDC, 0x01,
            ];
            // SAFETY: the value is as long as said.
            let done = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key,
                    &HSTRING::from(&name),
                    REG_BINARY.0,
                    Some(state.as_ptr().cast()),
                    state.len() as u32,
                )
            };
            assert!(done.is_ok(), "{done:?}");
        };
        assert!(!startup_disabled_in_windows(&name));
        set(3);
        assert!(startup_disabled_in_windows(&name));
        set(2);
        assert!(!startup_disabled_in_windows(&name));
        // SAFETY: plain call; removes only this test's value.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &HSTRING::from(&name)) };
    }

    /// Reads the command back and has Windows split it.
    #[cfg(target_os = "windows")]
    #[test]
    fn autostart_works_from_a_folder_with_a_space() {
        use windows::core::{w, HSTRING, PCWSTR};
        use windows::Win32::System::Registry::{
            RegDeleteKeyValueW, RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ,
        };
        use windows::Win32::UI::Shell::CommandLineToArgvW;
        let name = HSTRING::from(format!("fromzero-test-{}", std::process::id()));
        let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let exe = r"C:\Program Files\fromzero-launcher\fromzero-launcher.exe";
        quote_autostart_path(&name.to_string(), std::path::Path::new(exe)).unwrap();
        let mut value = [0u16; 260];
        let mut len = std::mem::size_of_val(&value) as u32;
        // SAFETY: the buffers outlive the calls; only this test's value goes.
        let parts: Vec<String> = unsafe {
            let read = RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                &name,
                RRF_RT_REG_SZ,
                None,
                Some(value.as_mut_ptr().cast()),
                Some(&mut len),
            );
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name);
            assert!(read.is_ok(), "{read:?}");
            let mut count = 0;
            let parts = CommandLineToArgvW(PCWSTR(value.as_ptr()), &mut count);
            (0..count as usize)
                .map(|i| (*parts.add(i)).to_string().unwrap())
                .collect()
        };
        assert_eq!(parts, [exe, "--autostart"]);
    }

    #[test]
    fn a_settings_file_edited_by_hand_keeps_what_is_right() {
        let (settings, complete) = parse_settings("\u{FEFF}{\"theme\": \"light\"}");
        assert_eq!((settings.theme.as_str(), complete), ("light", true));

        let (settings, complete) = parse_settings(
            r#"{"theme": "light", "autostart": "yes", "recent_apps": ["a.lnk"],
                "web_engines": {"z": "https://zhihu.com/search?q={}"}}"#,
        );
        assert!(!complete && !settings.autostart);
        assert_eq!(settings.theme, "light");
        assert_eq!(settings.recent_apps, ["a.lnk"]);
        assert!(settings.web_engines.contains_key("z"));

        // A quote that never ends: nothing can be read.
        let (settings, complete) = parse_settings(r#"{"theme": "light, "autostart": true}"#);
        assert_eq!((settings.theme.as_str(), complete), ("dark", false));
    }

    #[test]
    fn a_search_engine_added_without_its_comma_does_not_reset_everything() {
        for lines in [
            // Before it, after it, and in Chinese.
            "\"bi\": \"https://bing.com/?q={}\"\n    \"z\": \"https://zhihu.com/a,b?q={}\"",
            "\"bi\": \"https://bing.com/?q={}\",\n    \"z\": \"https://zhihu.com/a,b?q={}\",\n",
            "\"bi\"：\"https://bing.com/?q={}\"，\n    \"z\": \"https://zhihu.com/a,b?q={}\"",
        ] {
            let file = format!(
                "{{\n  \"autostart\": true\n  \"web_engines\": {{\n    {lines}\n  }}\n  \"theme\": \"light\"\n}}"
            );
            let (settings, complete) = parse_settings(&file);
            assert!(complete && settings.autostart, "{file}");
            assert_eq!(settings.theme, "light");
            assert_eq!(settings.web_engines["z"], "https://zhihu.com/a,b?q={}");
            assert_eq!(settings.web_engines.len(), 2);
        }
        // Texts stay as they are, whatever is in them.
        let odd = r#"{"a": "x\\", "b": "say \"hi\" ，：,}"}"#;
        assert_eq!(mend_commas(odd), odd);
    }

    #[test]
    fn baidu_from_an_older_version_becomes_bing() {
        let engines = |json: &str| {
            let (mut settings, _) = parse_settings(&format!(r#"{{"web_engines": {json}}}"#));
            settings.replace_baidu();
            settings.web_engines
        };
        let old = engines(
            r#"{"b": "https://baidu.com/s?wd={}", "bi": "https://bing.com/search?q={}",
                "z": "https://zhihu.com/search?q={}"}"#,
        );
        assert_eq!(old["b"], BING);
        assert_eq!(old["gpt"], CHATGPT);
        assert_eq!(old["bi"], "https://bing.com/search?q={}");
        assert_eq!(old["z"], "https://zhihu.com/search?q={}");
        // The user's own `b` and `gpt` stay, and nothing removed comes back.
        let own = engines(r#"{"b": "https://bilibili.com/?q={}"}"#);
        assert_eq!(own["b"], "https://bilibili.com/?q={}");
        assert_eq!(own.len(), 1);
        let own = engines(r#"{"b": "https://baidu.com/s?wd={}", "gpt": "https://x.com/{}"}"#);
        assert_eq!(own["gpt"], "https://x.com/{}");
    }

    #[test]
    fn saving_keeps_the_search_engines_added_to_the_file() {
        let (file, _) = parse_settings(
            r#"{"theme": "dark", "recent_apps": ["a.lnk"],
                "web_engines": {"z": "https://zhihu.com/search?q={}"}}"#,
        );
        let mut settings = Settings {
            theme: "light".into(),
            ..Settings::default()
        };
        settings.keep_from_file(file);
        assert_eq!(settings.theme, "light");
        assert_eq!(settings.recent_apps, ["a.lnk"]);
        assert_eq!(settings.web_engines.keys().collect::<Vec<_>>(), ["z"]);
    }

    #[test]
    fn test_settings_serialization_roundtrip() {
        let settings = Settings {
            web_fallback: false,
            app_aliases: HashMap::from([("ps".into(), "Adobe Photoshop 2025".into())]),
            ..Settings::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let deserialized: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(settings.shortcut, deserialized.shortcut);
        assert_eq!(settings.theme, deserialized.theme);
        assert_eq!(settings.autostart, deserialized.autostart);
        assert_eq!(settings.web_engines, deserialized.web_engines);
        assert!(!deserialized.web_fallback);
        assert_eq!(settings.app_aliases, deserialized.app_aliases);
    }

    #[test]
    fn test_settings_deserialization_missing_fields() {
        // When fields are missing, serde defaults should fill them in
        let json = "{}";
        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.shortcut, "Ctrl+Alt+Space");
        assert_eq!(settings.theme, "dark");
        assert!(settings.web_fallback);
        assert!(settings.app_aliases.is_empty());
        assert!(!settings.autostart);
    }

    #[test]
    fn test_glass_style_migration_resets_optics_keeps_layout() {
        let json = r#"{"glass_settings": {"z_radius": 100.0, "edge_hl": 0.05, "search_height": 52, "corner_radius": 24.0}}"#;
        let mut settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.glass_settings.style_version, 0);
        settings.glass_settings.migrate_style();
        let g = &settings.glass_settings;
        assert_eq!(g.style_version, GLASS_STYLE_VERSION);
        assert_eq!(g.z_radius, GlassSettings::default().z_radius);
        assert_eq!(g.edge_hl, GlassSettings::default().edge_hl);
        assert_eq!(g.search_height, 52);
        assert_eq!(g.corner_radius, 24.0);
    }

    #[test]
    fn test_glass_style_2_only_gets_the_new_default_height() {
        let height_after = |results_height| {
            let mut g = GlassSettings {
                z_radius: 80.0,
                results_height,
                style_version: 2,
                ..GlassSettings::default()
            };
            g.migrate_style();
            assert_eq!(g.z_radius, 80.0);
            assert_eq!(g.style_version, GLASS_STYLE_VERSION);
            g.results_height
        };
        assert_eq!(height_after(280), GlassSettings::default().results_height);
        assert_eq!(height_after(240), 240);
    }

    #[test]
    fn test_glass_style_3_only_gets_the_new_corner_curve() {
        let migrated = |squircle_n| {
            let mut g = GlassSettings {
                z_radius: 80.0,
                results_height: 280,
                squircle_n,
                style_version: 3,
                ..GlassSettings::default()
            };
            g.migrate_style();
            assert_eq!(g.z_radius, 80.0);
            // Picked after version 3 changed the default.
            assert_eq!(g.results_height, 280);
            assert_eq!(g.style_version, GLASS_STYLE_VERSION);
            g.squircle_n
        };
        assert_eq!(migrated(4.5), GlassSettings::default().squircle_n);
        assert_eq!(migrated(6.0), 6.0);
    }

    #[test]
    fn test_glass_style_current_version_untouched() {
        let mut g = GlassSettings {
            z_radius: 80.0,
            ..GlassSettings::default()
        };
        g.migrate_style();
        assert_eq!(g.z_radius, 80.0);
    }

    #[test]
    fn test_settings_deserialization_partial() {
        let json = "{\"shortcut\": \"Ctrl+Alt+Space\", \"theme\": \"light\"}";
        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.shortcut, "Ctrl+Alt+Space");
        assert_eq!(settings.theme, "light");
        assert!(!settings.autostart);
        assert!(settings.web_engines.contains_key("g")); // defaults filled in
    }
}
