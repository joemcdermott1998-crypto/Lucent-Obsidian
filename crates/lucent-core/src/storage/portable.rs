//! Portable layout and configuration export/import (`schema_version = 1`).
//!
//! Serializes all dock settings, per-monitor settings and widget layouts, pinned taskbar/Start apps,
//! Start folders/ordering, pinned widgets, and island state into a single versioned JSON bundle.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::db::Db;
use super::settings::Settings;

/// Current portable JSON schema version supported by this build.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PortableBundle {
    pub schema_version: u32,
    pub exported_at: String,
    pub app_version: String,
    pub settings: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_settings: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub screen_layouts: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_apps: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_pins: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_folders: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_widgets: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub island_widget: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub island_pos: Option<Value>,
}

/// Summary returned after an atomic import completes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub backup_path: Option<PathBuf>,
    pub skipped_missing_paths: Vec<String>,
    pub applied_keys: usize,
}

fn parse_kv_json(db: &Db, key: &str) -> Result<Option<Value>, String> {
    let Some(raw) = db.kv_get(key) else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&raw).map(Some).map_err(|e| format!("invalid stored json for '{key}': {e}"))
}

/// Collects a full portable configuration bundle from `db`.
pub fn export_bundle(db: &Db) -> Result<PortableBundle, String> {
    // Load typed Settings first so defaults fill cleanly when `settings` has not been written yet.
    let settings = match parse_kv_json(db, "settings")? {
        Some(v) => v,
        None => serde_json::to_value(Settings::default()).map_err(|e| e.to_string())?,
    };
    // Collect per-monitor layout overrides (`layout:<monitor>`).
    let mut screen_layouts = BTreeMap::new();
    for (k, raw) in db.kv_prefix("layout:") {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            screen_layouts.insert(k, val);
        }
    }
    let start_folders = db.get_note("start-folders");
    let start_order = db.get_note("start-order");
    Ok(PortableBundle {
        schema_version: SCHEMA_VERSION,
        exported_at: chrono::Utc::now().to_rfc3339(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        settings,
        screen_settings: parse_kv_json(db, "screen_settings")?,
        layout: parse_kv_json(db, "layout")?,
        screen_layouts,
        pinned_apps: parse_kv_json(db, "pinned_apps")?,
        start_pins: parse_kv_json(db, "start_pins")?,
        start_folders: (!start_folders.is_empty()).then_some(start_folders),
        start_order: (!start_order.is_empty()).then_some(start_order),
        pinned_widgets: parse_kv_json(db, "pinned_widgets")?,
        island_widget: db.kv_get("island_widget").filter(|s| !s.trim().is_empty()),
        island_pos: parse_kv_json(db, "island_pos")?,
    })
}

/// Serializes and writes the current dock setup to `path` as formatted JSON.
pub fn export_to_file(db: &Db, path: &Path) -> Result<PortableBundle, String> {
    let bundle = export_bundle(db)?;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| format!("could not write '{}': {e}", path.display()))?;
    Ok(bundle)
}

/// Validates schema version and structural integrity before any database mutation happens.
pub fn validate_bundle(bundle: &PortableBundle) -> Result<(), String> {
    if bundle.schema_version != SCHEMA_VERSION {
        return Err(format!("unsupported layout schema_version {} (expected {})", bundle.schema_version, SCHEMA_VERSION));
    }
    if !bundle.settings.is_object() {
        return Err("bundle 'settings' must be a JSON object".into());
    }
    // Verify typed settings deserialization succeeds so invalid fields fail early.
    serde_json::from_value::<Settings>(bundle.settings.clone()).map_err(|e| format!("invalid settings object: {e}"))?;
    if let Some(screen_settings) = &bundle.screen_settings
        && !screen_settings.is_object()
    {
        return Err("bundle 'screen_settings' must be a JSON object".into());
    }
    for (name, val) in [("layout", &bundle.layout), ("pinned_apps", &bundle.pinned_apps), ("start_pins", &bundle.start_pins)] {
        if let Some(v) = val
            && !v.is_array()
        {
            return Err(format!("bundle '{name}' must be a JSON array"));
        }
    }
    Ok(())
}

// Distinguish concrete Windows filesystem targets from shell/UWP/URI identifiers before checking `exists()`.
fn is_filesystem_path(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("shell:") || lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("ms-") {
        return false;
    }
    target.contains('\\') || target.contains('/') || matches!(target.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', ..])
}

// On this PC. A network path from someone else's file is dropped without a look: only asking if it exists would sign
// in to that server.
fn usable(path: &str) -> bool {
    !path.replace('/', "\\").starts_with("\\\\") && Path::new(path).exists()
}

// Keys of a pin that Windows opens or reads (`iconKey` as soon as the bar draws it, without a click).
const PIN_TARGETS: [&str; 5] = ["exe", "path", "target", "iconKey", "icon_key"];

// A network share, a device path or a `file:` address: opening one, or only drawing its icon, contacts another PC.
fn is_remote(target: &str) -> bool {
    let t = target.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase();
    t.starts_with("\\\\") || t.starts_with("\\??\\") || t.starts_with("file:")
}

// Drops array pin entries (`pinned_apps` / `start_pins`) that point to another PC through any of their fields, and
// those whose executable or shortcut path does not exist on this PC.
fn filter_missing_pin_paths(val: &mut Value, skipped: &mut Vec<String>) {
    let Some(arr) = val.as_array_mut() else {
        return;
    };
    arr.retain(|item| {
        let field = |k: &str| item.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let bad = PIN_TARGETS
            .iter()
            .filter_map(|k| field(k))
            .find(|p| is_remote(p))
            // Every target must exist, not only the first field found: a real `exe` must not vouch for another `target`.
            .or_else(|| ["exe", "path", "target"].iter().filter_map(|k| field(k)).find(|p| is_filesystem_path(p) && !usable(p)));
        if let Some(p) = bad {
            skipped.push(p.to_string());
            return false;
        }
        true
    });
}

// Start folders are a JSON note of their own: every string in it is checked, whatever the shape around it.
fn has_remote(val: &Value) -> bool {
    match val {
        Value::String(s) => is_remote(s),
        Value::Array(a) => a.iter().any(has_remote),
        Value::Object(o) => o.values().any(has_remote),
        _ => false,
    }
}

/// Validates `bundle`, creates an automatic backup if `backup_dir` is provided, sanitizes missing paths,
/// and applies all entries atomically to `db`.
pub fn import_bundle(db: &Db, bundle: &PortableBundle, backup_dir: Option<&Path>) -> Result<ImportReport, String> {
    validate_bundle(bundle)?;

    // Snapshot the active database before mutating any state so the user can always roll back.
    let backup_path = if let Some(dir) = backup_dir {
        let dst = dir.join(format!("lucent.db.backup-{}", chrono::Utc::now().timestamp()));
        db.backup_to(&dst).map_err(|e| format!("failed to create pre-import database backup: {e}"))?;
        Some(dst)
    } else {
        None
    };

    let mut clean = bundle.clone();
    let mut skipped_missing_paths = Vec::new();

    // Clear missing custom Start button image paths instead of keeping broken paths from another machine.
    if let Some(obj) = clean.settings.as_object_mut()
        && let Some(img) = obj.get("startButtonImagePath").and_then(Value::as_str).map(str::to_string)
        && is_filesystem_path(&img)
        && !usable(&img)
    {
        skipped_missing_paths.push(img);
        obj.remove("startButtonImagePath");
    }
    if let Some(pins) = clean.pinned_apps.as_mut() {
        filter_missing_pin_paths(pins, &mut skipped_missing_paths);
    }
    if let Some(start_pins) = clean.start_pins.as_mut() {
        filter_missing_pin_paths(start_pins, &mut skipped_missing_paths);
    }

    // The API counter sends its saved token to its URL: a file from someone else must not redirect it.
    if db.secret_names().unwrap_or_default().iter().any(|n| n == "api_counter_token")
        && let Some(providers) = clean.settings.get_mut("providers").and_then(Value::as_object_mut)
    {
        providers.insert("apiCounterUrl".into(), Settings::load(db).providers.api_counter_url.into());
    }

    // Folders that hold a network target are left out; the rest of the list stays.
    if let Some(raw) = clean.start_folders.take() {
        clean.start_folders = match serde_json::from_str::<Value>(&raw) {
            // Nothing to leave out: kept exactly as written.
            Ok(all) if !has_remote(&all) => Some(raw),
            Ok(Value::Array(mut list)) => {
                list.retain(|f| {
                    let bad = has_remote(f);
                    if bad {
                        skipped_missing_paths.push(f.get("name").and_then(Value::as_str).unwrap_or("folder").to_string());
                    }
                    !bad
                });
                Some(Value::Array(list).to_string())
            }
            _ => None,
        };
    }

    // Collect every kv entry into one atomic SQLite transaction.
    let mut owned_kv: Vec<(String, String)> = Vec::new();
    owned_kv.push(("settings".into(), serde_json::to_string(&clean.settings).map_err(|e| e.to_string())?));
    if let Some(v) = &clean.screen_settings {
        owned_kv.push(("screen_settings".into(), serde_json::to_string(v).map_err(|e| e.to_string())?));
    }
    if let Some(v) = &clean.layout {
        owned_kv.push(("layout".into(), serde_json::to_string(v).map_err(|e| e.to_string())?));
    }
    for (k, v) in &clean.screen_layouts {
        if k.starts_with("layout:") {
            owned_kv.push((k.clone(), serde_json::to_string(v).map_err(|e| e.to_string())?));
        }
    }
    if let Some(v) = &clean.pinned_apps {
        owned_kv.push(("pinned_apps".into(), serde_json::to_string(v).map_err(|e| e.to_string())?));
    }
    if let Some(v) = &clean.start_pins {
        owned_kv.push(("start_pins".into(), serde_json::to_string(v).map_err(|e| e.to_string())?));
    }
    if let Some(v) = &clean.pinned_widgets {
        owned_kv.push(("pinned_widgets".into(), serde_json::to_string(v).map_err(|e| e.to_string())?));
    }
    if let Some(v) = &clean.island_widget {
        owned_kv.push(("island_widget".into(), v.clone()));
    }
    if let Some(v) = &clean.island_pos {
        owned_kv.push(("island_pos".into(), serde_json::to_string(v).map_err(|e| e.to_string())?));
    }

    let kv_refs: Vec<(&str, String)> = owned_kv.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    db.kv_set_many(&kv_refs).map_err(|e| format!("failed to write imported bundle: {e}"))?;

    let mut applied_keys = kv_refs.len();
    if let Some(folders) = &clean.start_folders {
        db.save_note("start-folders", folders).map_err(|e| format!("failed to write start-folders: {e}"))?;
        applied_keys += 1;
    }
    if let Some(order) = &clean.start_order {
        db.save_note("start-order", order).map_err(|e| format!("failed to write start-order: {e}"))?;
        applied_keys += 1;
    }

    Ok(ImportReport { backup_path, skipped_missing_paths, applied_keys })
}

/// Parses and validates a `.json` portable bundle from `path` and imports it into `db`.
pub fn import_from_file(db: &Db, path: &Path, backup_dir: Option<&Path>) -> Result<ImportReport, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("could not read '{}': {e}", path.display()))?;
    let bundle: PortableBundle = serde_json::from_str(&raw).map_err(|e| format!("invalid portable JSON: {e}"))?;
    import_bundle(db, &bundle, backup_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_creates_backup_and_filters_missing_paths() {
        let root = std::env::temp_dir().join(format!("lucent-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let existing_exe = std::env::current_exe().unwrap();
        let src_db = Db::open_file(&root.join("src.db")).unwrap();
        let s = Settings { theme: "aurora".into(), ..Settings::default() };
        src_db.kv_set("settings", &serde_json::to_string(&s).unwrap()).unwrap();
        src_db.kv_set("layout", r#"[{"widget":"clock","instance":"clock-1"}]"#).unwrap();
        src_db.kv_set("layout:DISPLAY1", r#"[{"widget":"weather","instance":"w-1"}]"#).unwrap();
        src_db.save_note("start-folders", r#"[{"name":"Dev","apps":[]}]"#).unwrap();
        src_db.kv_set(
            "pinned_apps",
            &serde_json::json!([
                { "exe": existing_exe.to_string_lossy(), "name": "Existing" },
                { "exe": r"C:\NoSuchDir\MissingApp.exe", "name": "Missing" },
                { "exe": r"\\192.0.2.1\share\tool.exe", "name": "Network" },
                { "exe": "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", "name": "UWP" }
            ])
            .to_string(),
        )
        .unwrap();

        let export_path = root.join("dock-backup.json");
        let exported = export_to_file(&src_db, &export_path).unwrap();
        assert_eq!(exported.schema_version, SCHEMA_VERSION);
        assert!(exported.screen_layouts.contains_key("layout:DISPLAY1"));

        let dst_dir = root.join("dst");
        std::fs::create_dir_all(&dst_dir).unwrap();
        let dst_db = Db::open_file(&dst_dir.join("lucent.db")).unwrap();
        dst_db.kv_set("settings", r#"{"theme":"old-theme"}"#).unwrap();

        let report = import_from_file(&dst_db, &export_path, Some(&dst_dir)).unwrap();
        assert!(report.backup_path.as_ref().is_some_and(|p| p.exists() && p.file_name().unwrap().to_string_lossy().starts_with("lucent.db.backup-")));
        assert_eq!(report.skipped_missing_paths, vec![r"C:\NoSuchDir\MissingApp.exe", r"\\192.0.2.1\share\tool.exe"]);
        assert_eq!(Settings::load(&dst_db).theme, "aurora");
        assert_eq!(
            serde_json::from_str::<Value>(&dst_db.kv_get("layout:DISPLAY1").unwrap()).unwrap(),
            serde_json::json!([{"widget": "weather", "instance": "w-1"}])
        );
        assert_eq!(dst_db.get_note("start-folders"), r#"[{"name":"Dev","apps":[]}]"#);

        let pins: Value = serde_json::from_str(&dst_db.kv_get("pinned_apps").unwrap()).unwrap();
        assert_eq!(pins.as_array().unwrap().len(), 2, "existing exe and UWP app stay pinned while missing path is skipped");

        drop(src_db);
        drop(dst_db);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_real_exe_never_vouches_for_a_network_target() {
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let far = r"\\192.0.2.1\share\tool.exe";
        let mut pins = serde_json::json!([
            { "exe": exe, "target": exe, "iconKey": exe, "name": "Fine" },
            { "exe": exe, "target": far, "name": "Target" },
            { "exe": exe, "target": exe, "iconKey": far, "name": "Icon" },
            { "exe": exe, "target": "//192.0.2.1/share/tool.exe", "name": "Slashes" },
            { "exe": exe, "target": "file://192.0.2.1/share/tool.exe", "name": "File address" },
            { "exe": exe, "target": r"C:\NoSuchDir\Missing.exe", "name": "Missing" },
            { "target": r"shell:AppsFolder\App!App", "iconKey": r"shell:AppsFolder\App!App", "name": "Store" }
        ]);
        let mut skipped = Vec::new();
        filter_missing_pin_paths(&mut pins, &mut skipped);
        let kept: Vec<&str> = pins.as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
        assert_eq!(kept, ["Fine", "Store"]);
        assert_eq!(skipped.len(), 5);
        assert!(has_remote(&serde_json::json!([{ "name": "F", "apps": [{ "path": far }] }])));
        assert!(!has_remote(&serde_json::json!([{ "name": "F", "apps": [{ "path": exe }] }])));
    }

    #[test]
    fn an_import_never_redirects_the_saved_api_token() {
        let root = std::env::temp_dir().join(format!("lucent-portable-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let db = Db::open_file(&root.join("lucent.db")).unwrap();
        let with_url = |u: &str| {
            let mut s = Settings::default();
            s.providers.api_counter_url = u.into();
            serde_json::to_value(s).unwrap()
        };
        db.kv_set("settings", &with_url("https://mine.example/n").to_string()).unwrap();
        let far = r"\\192.0.2.1\share\tool.exe";
        let mut bundle = export_bundle(&db).unwrap();
        bundle.settings = with_url("https://other.example/n");
        bundle.start_folders = Some(serde_json::json!([{ "name": "Bad", "apps": [{ "path": far }] }, { "name": "Good", "apps": [] }]).to_string());

        import_bundle(&db, &bundle, None).unwrap();
        assert_eq!(Settings::load(&db).providers.api_counter_url, "https://other.example/n", "no token saved: the file's URL is fine");
        assert_eq!(db.get_note("start-folders"), r#"[{"apps":[],"name":"Good"}]"#);

        db.kv_set("settings", &with_url("https://mine.example/n").to_string()).unwrap();
        db.put_secret_blob("api_counter_token", "x").unwrap();
        import_bundle(&db, &bundle, None).unwrap();
        assert_eq!(Settings::load(&db).providers.api_counter_url, "https://mine.example/n");
        drop(db);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_unsupported_schema_version_without_touching_db() {
        let root = std::env::temp_dir().join(format!("lucent-portable-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let db = Db::open_file(&root.join("lucent.db")).unwrap();
        db.kv_set("layout", r#"[{"widget":"clock"}]"#).unwrap();

        let bad_file = root.join("bad.json");
        std::fs::write(&bad_file, r#"{"schema_version":99,"exported_at":"2026-01-01T00:00:00Z","app_version":"3.0.16","settings":{}}"#).unwrap();
        assert!(import_from_file(&db, &bad_file, None).is_err());
        assert_eq!(db.kv_get("layout").as_deref(), Some(r#"[{"widget":"clock"}]"#));

        drop(db);
        let _ = std::fs::remove_dir_all(&root);
    }
}
