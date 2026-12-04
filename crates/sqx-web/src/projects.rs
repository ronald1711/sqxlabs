use super::*;

pub(super) fn databank_csv(state: &State) -> String {
    let rows = state.databank.read().unwrap();
    let mut out = String::from("name,profit_factor,net_profit,trades,dd_pct\n");
    for r in rows.iter() {
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            r.get("name").and_then(|v| v.as_str()).unwrap_or(""),
            r.get("profit_factor").and_then(|v| v.as_f64()).unwrap_or(0.0),
            r.get("net_profit").and_then(|v| v.as_f64()).unwrap_or(0.0),
            r.get("trades").and_then(|v| v.as_u64()).unwrap_or(0),
            r.get("dd_pct").and_then(|v| v.as_f64()).unwrap_or(0.0),
        ));
    }
    out
}

pub(super) fn databank_json(state: &State) -> String {
    let rows = state.databank.read().unwrap();
    json!({ "rows": *rows, "count": rows.len() }).to_string()
}

pub(super) fn databank_clear(state: &State) -> String {
    state.databank.write().unwrap().clear();
    persist_databank(state);
    json!({ "ok": true }).to_string()
}

pub(super) fn safe_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

pub(super) fn project_list_json() -> String {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir("data/projects") {
        for e in entries.flatten() {
            if let Some(stem) = e.path().file_stem().and_then(|s| s.to_str()) {
                out.push(stem.to_string());
            }
        }
    }
    out.sort();
    json!({ "projects": out }).to_string()
}

pub(super) fn project_load_json(name: &str) -> String {
    let safe = safe_name(name);
    match std::fs::read_to_string(format!("data/projects/{safe}.json")) {
        Ok(text) => text,
        Err(e) => json!({ "error": e.to_string() }).to_string(),
    }
}

pub(super) fn project_save_json(body: &str) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let name = val.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if name.is_empty() {
        return json!({ "error": "name required" }).to_string();
    }
    let strategy = match val.get("strategy") {
        Some(v) => v.clone(),
        None => return json!({ "error": "strategy required" }).to_string(),
    };
    let dir = std::path::Path::new("data/projects");
    if let Err(e) = std::fs::create_dir_all(dir) {
        return json!({ "error": e.to_string() }).to_string();
    }
    let path = dir.join(format!("{}.json", safe_name(&name)));
    match std::fs::write(&path, serde_json::to_string_pretty(&strategy).unwrap_or_default()) {
        Ok(_) => json!({ "ok": true, "name": name }).to_string(),
        Err(e) => json!({ "error": e.to_string() }).to_string(),
    }
}
