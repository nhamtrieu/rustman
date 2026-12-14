//! Workspace persistence: a single JSON file in the user's data directory.

use std::path::PathBuf;

use crate::model::Workspace;

/// `RUSTMAN_DATA_DIR` overrides the location (portable mode / testing).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RUSTMAN_DATA_DIR") {
        return PathBuf::from(dir);
    }
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("rustman")
}

pub fn workspace_path() -> PathBuf {
    data_dir().join("workspace.json")
}

pub fn load() -> Workspace {
    let path = workspace_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text).and_then(|mut v| {
            migrate(&mut v);
            serde_json::from_value::<Workspace>(v)
        }) {
            Ok(ws) => ws,
            Err(e) => {
                // Keep the broken file around instead of silently overwriting it.
                let backup = path.with_extension(format!("broken-{}.json", chrono::Local::now().format("%Y%m%d%H%M%S")));
                let _ = std::fs::copy(&path, &backup);
                eprintln!("Cannot parse {}: {e}. Backup saved to {}", path.display(), backup.display());
                Workspace::default()
            }
        },
        Err(_) => Workspace::default(),
    }
}

/// Upgrades a workspace saved by an older version, in place.
fn migrate(v: &mut serde_json::Value) {
    let version = v.get("version").and_then(serde_json::Value::as_u64).unwrap_or(0);
    if version < 1 {
        // The old default timeout (30 s) was saved into every request; make those wait forever
        // like Postman. A request set to another value keeps it.
        reset_old_timeout(v);
    }
    if let Some(map) = v.as_object_mut() {
        map.insert("version".into(), Workspace::VERSION.into());
    }
}

fn reset_old_timeout(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            if map.get("timeout_ms").and_then(serde_json::Value::as_u64) == Some(30_000) {
                map.insert("timeout_ms".into(), 0.into());
            }
            map.values_mut().for_each(reset_old_timeout);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(reset_old_timeout),
        _ => {}
    }
}

/// Atomic write: write to a temp file and rename it over the old one.
pub fn save(ws: &Workspace) -> Result<(), String> {
    let path = workspace_path();
    std::fs::create_dir_all(data_dir()).map_err(|e| e.to_string())?;
    let json = serde_json::to_vec_pretty(ws).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_default_timeout_becomes_never() {
        let mut v = serde_json::json!({
            "collections": [{ "items": [
                { "Request": { "settings": { "timeout_ms": 30000 } } },
                { "Request": { "settings": { "timeout_ms": 5000 } } }
            ] }],
            "history": [{ "request": { "settings": { "timeout_ms": 30000 } } }]
        });
        migrate(&mut v);
        assert_eq!(v["collections"][0]["items"][0]["Request"]["settings"]["timeout_ms"], 0);
        assert_eq!(v["collections"][0]["items"][1]["Request"]["settings"]["timeout_ms"], 5000);
        assert_eq!(v["history"][0]["request"]["settings"]["timeout_ms"], 0);
        assert_eq!(v["version"], Workspace::VERSION);

        // Already migrated: a timeout set to 30 s on purpose stays.
        let mut v = serde_json::json!({ "version": 1, "x": { "timeout_ms": 30000 } });
        migrate(&mut v);
        assert_eq!(v["x"]["timeout_ms"], 30000);
    }
}
