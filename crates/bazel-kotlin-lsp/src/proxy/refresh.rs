//! kotlin-lsp reads a library's jars only when the library changes in the model, so one whose jars were missing
//! when it imported stays unresolved after Bazel puts them back; touching the model does not help. The proxy
//! empties that library's roots in the model, then restores them once kotlin-lsp has imported the change.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

/// How long kotlin-lsp gets to import the model with the emptied libraries before the real one comes back.
pub const GAP: Duration = Duration::from_secs(5);

/// The libraries `model` names with a root that is not on disk.
pub fn unresolved(model: &[u8]) -> BTreeSet<String> {
    libraries(model)
        .into_iter()
        .filter(|(_, roots)| !roots.iter().all(|r| Path::new(r).exists()))
        .map(|(name, _)| name)
        .collect()
}

/// Splits `names` by how `model` lists them now: with every root on disk, and with a root still missing.
/// Names the model no longer lists are in neither: kotlin-lsp takes them as new if they come back.
pub fn resolved(model: &[u8], names: &BTreeSet<String>) -> (BTreeSet<String>, BTreeSet<String>) {
    let missing = unresolved(model);
    libraries(model)
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| names.contains(name))
        .partition(|name| !missing.contains(name))
}

/// `model` with the roots of the libraries in `names` emptied.
pub fn without_roots(model: &[u8], names: &BTreeSet<String>) -> Option<Vec<u8>> {
    let mut ws: Value = serde_json::from_slice(model).ok()?;
    for lib in ws.get_mut("libraries")?.as_array_mut()? {
        if lib
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| names.contains(n))
        {
            lib["roots"] = Value::Array(Vec::new());
        }
    }
    serde_json::to_vec_pretty(&ws).ok()
}

fn libraries(model: &[u8]) -> Vec<(String, Vec<String>)> {
    let Ok(ws) = serde_json::from_slice::<Value>(model) else {
        return Vec::new();
    };
    let Some(libs) = ws.get("libraries").and_then(Value::as_array) else {
        return Vec::new();
    };
    libs.iter()
        .filter_map(|lib| {
            let name = lib.get("name")?.as_str()?.to_string();
            let roots = lib
                .get("roots")?
                .as_array()?
                .iter()
                .filter_map(|r| r.get("path")?.as_str().map(str::to_string))
                .collect();
            Some((name, roots))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model(libs: &[(&str, &[&Path])]) -> Vec<u8> {
        let libraries: Vec<Value> = libs
            .iter()
            .map(|(name, roots)| {
                let roots: Vec<Value> = roots
                    .iter()
                    .map(|p| json!({"path": p.to_str().unwrap()}))
                    .collect();
                json!({"name": name, "type": "COMPILE", "roots": roots})
            })
            .collect();
        serde_json::to_vec(&json!({"modules": [], "libraries": libraries})).unwrap()
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_library_with_any_root_missing_is_unresolved() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("a.jar");
        std::fs::write(&jar, "").unwrap();
        let gone = dir.path().join("gone-sources.jar");
        let m = model(&[("present", &[&jar]), ("partial", &[&jar, &gone])]);
        assert_eq!(unresolved(&m), set(&["partial"]));
    }

    #[test]
    fn resolved_splits_listed_names_and_drops_unlisted_ones() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("a.jar");
        std::fs::write(&jar, "").unwrap();
        let gone = dir.path().join("gone.jar");
        let m = model(&[("back", &[&jar]), ("still", &[&gone]), ("other", &[&jar])]);
        let (back, waiting) = resolved(&m, &set(&["back", "still", "dropped"]));
        assert_eq!(back, set(&["back"]));
        assert_eq!(waiting, set(&["still"]));
    }

    #[test]
    fn without_roots_empties_only_the_named_libraries() {
        let jar = Path::new("/x/a.jar");
        let m = model(&[("a", &[jar]), ("b", &[jar])]);
        let out: Value = serde_json::from_slice(&without_roots(&m, &set(&["a"])).unwrap()).unwrap();
        assert_eq!(out["libraries"][0]["roots"], json!([]));
        assert_eq!(out["libraries"][1]["roots"][0]["path"], "/x/a.jar");
        assert_eq!(out["modules"], json!([]));
    }

    #[test]
    fn unreadable_models_name_no_library() {
        assert!(unresolved(b"not json").is_empty());
        assert!(without_roots(b"{}", &set(&["a"])).is_none());
    }
}
