use super::*;

pub(super) fn assistant_config_file() -> std::path::PathBuf {
    std::path::Path::new("data").join("assistant.json")
}

/// The persisted (UI-saved) assistant settings, if any.
pub(super) fn assistant_config_load() -> serde_json::Value {
    std::fs::read_to_string(assistant_config_file())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .unwrap_or_else(|| json!({}))
}

/// Normalize the persisted assistant file into `(active_provider, profiles)`.
/// Accepts the older flat `{base_url, model, api_key}` format and migrates it
/// in memory into a single `Default` profile, so nothing is lost on upgrade.
pub(super) fn assistant_profiles(saved: &serde_json::Value) -> (String, serde_json::Map<String, serde_json::Value>) {
    let mut profiles: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    if let Some(p) = saved.get("profiles").and_then(|v| v.as_object()) {
        for (k, v) in p {
            profiles.insert(k.clone(), v.clone());
        }
    }
    if profiles.is_empty() {
        let base = saved.get("base_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let model = saved.get("model").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let key = saved.get("api_key").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !base.is_empty() || !model.is_empty() || !key.is_empty() {
            let name = saved
                .get("provider")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    // Best-effort friendly name so the dropdown can select it.
                    let b = base.to_lowercase();
                    if b.contains("deepseek") { "DeepSeek".to_string() }
                    else if b.contains("groq") { "Groq".to_string() }
                    else if b.contains("openai") { "OpenAI".to_string() }
                    else if b.contains("openrouter") { "OpenRouter".to_string() }
                    else if b.contains("mistral") { "Mistral".to_string() }
                    else if b.contains("x.ai") { "xAI".to_string() }
                    else { "Default".to_string() }
                });
            profiles.insert(name, json!({ "base_url": base, "model": model, "api_key": key }));
        }
    }
    let active = saved.get("active").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let active = if profiles.contains_key(&active) {
        active
    } else {
        profiles.keys().next().cloned().unwrap_or_default()
    };
    (active, profiles)
}

/// Resolve the LLM config for the active profile: saved values take precedence
/// over env vars, which take precedence over auto-detect (Ollama, else Groq).
pub(super) fn llm_config() -> sqx_assistant::LlmConfig {
    let saved = assistant_config_load();
    let (active, profiles) = assistant_profiles(&saved);
    let profile = profiles.get(&active).cloned().unwrap_or_else(|| json!({}));
    let saved_base = profile.get("base_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let saved_model = profile.get("model").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let saved_key = profile.get("api_key").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let has_saved_base = !saved_base.is_empty();

    let base_url = if has_saved_base {
        saved_base
    } else if let Ok(v) = std::env::var("SQX_LLM_BASE_URL") {
        v
    } else {
        let addr = "127.0.0.1:11434".parse().unwrap();
        if std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(250)).is_ok() {
            "http://127.0.0.1:11434/v1".to_string()
        } else {
            "https://api.groq.com/openai/v1".to_string()
        }
    };
    let model = if !saved_model.is_empty() {
        saved_model
    } else if let Ok(v) = std::env::var("SQX_LLM_MODEL") {
        v
    } else if base_url.contains("11434") {
        "llama3.1".to_string()
    } else {
        "llama-3.3-70b-versatile".to_string()
    };
    // A saved endpoint override must not silently inherit an unrelated
    // environment key: the env key belongs to the default (env/auto-detected)
    // endpoint, so only fall back to it when no saved base_url overrides it.
    let api_key = if !saved_key.is_empty() {
        saved_key
    } else if !has_saved_base {
        std::env::var("SQX_LLM_API_KEY").unwrap_or_default()
    } else {
        String::new()
    };
    sqx_assistant::LlmConfig { base_url, model, api_key, max_rounds: 6 }
}

/// Save one provider's profile and make it the active one. An empty `api_key`
/// means "keep the key already stored for this provider" — the field is never
/// pre-filled, so leaving it blank must not wipe a working secret.
///
/// Security: a stored key is only carried over when the endpoint is unchanged.
/// Reusing a secret against a different base_url would let a config change
/// silently redirect the credential to another host, so changing the endpoint
/// with a blank key clears it (the caller must re-enter it).
pub(super) fn assistant_config_save_json(body: &str) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let mut provider = val.get("provider").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let base_url = val.get("base_url").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let model = val.get("model").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let api_key = val.get("api_key").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if provider.is_empty() {
        provider = "Default".to_string();
    }

    let saved = assistant_config_load();
    let (_, mut profiles) = assistant_profiles(&saved);
    let existing = profiles.get(&provider).cloned().unwrap_or_else(|| json!({}));
    let existing_key = existing.get("api_key").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let existing_base = existing.get("base_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    // Carry the key over only when the endpoint did not change.
    let stored_key = if api_key.is_empty() {
        if base_url == existing_base { existing_key } else { String::new() }
    } else {
        api_key
    };
    let api_key_set = !stored_key.is_empty();
    profiles.insert(provider.clone(), json!({ "base_url": base_url, "model": model, "api_key": stored_key }));

    let mut out = serde_json::Map::new();
    out.insert("active".to_string(), json!(provider.clone()));
    out.insert("profiles".to_string(), serde_json::Value::Object(profiles));
    let out = serde_json::Value::Object(out);
    let _ = std::fs::create_dir_all("data");
    let _ = std::fs::write(assistant_config_file(), serde_json::to_string_pretty(&out).unwrap_or_default());
    json!({ "ok": true, "provider": provider, "api_key_set": api_key_set }).to_string()
}

pub(super) fn assistant_config_json() -> String {
    let saved = assistant_config_load();
    let (active, profiles) = assistant_profiles(&saved);
    let mut list = serde_json::Map::new();
    for (name, p) in &profiles {
        let key = p.get("api_key").and_then(|v| v.as_str()).unwrap_or("");
        list.insert(
            name.clone(),
            json!({
                "base_url": p.get("base_url").and_then(|v| v.as_str()).unwrap_or(""),
                "model": p.get("model").and_then(|v| v.as_str()).unwrap_or(""),
                "api_key_set": !key.is_empty(),
            }),
        );
    }
    // The effective config (with env/auto fallback) is what actually runs.
    let cfg = llm_config();
    json!({
        "provider": active,
        "base_url": cfg.base_url,
        "model": cfg.model,
        "api_key_set": !cfg.api_key.is_empty(),
        "profiles": serde_json::Value::Object(list),
    })
    .to_string()
}

pub(super) fn assistant_json(body: &str, state: &State) -> String {
    let _permit=match state.assistant_gate.try_lock() {
        Ok(permit)=>permit,
        Err(std::sync::TryLockError::WouldBlock)=>return json!({"error":"An assistant request is already running. Wait for it to finish before starting another."}).to_string(),
        Err(std::sync::TryLockError::Poisoned(_))=>return json!({"error":"Assistant stopped unexpectedly; restart the server before retrying."}).to_string(),
    };
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let question = val.get("question").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if question.is_empty() {
        return json!({ "error": "missing question" }).to_string();
    }
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let series = match find_series(state, &symbol) {
        Some(s) => s,
        None => return json!({ "error": "no data" }).to_string(),
    };
    let inst = instrument_for(&series.symbol);
    let pyp = pyp_for(&series.bars);
    let simulation = match config_for_series(&val,&series){Ok(config)=>config,Err(error)=>return json!({"error":error}).to_string()};
    let quality=match research_data_quality(&series,&val,sqx_data::quality::now_ms()) {Ok(quality)=>quality,Err(error)=>return error.to_string()};
    let cfg = llm_config();
    let engine=match retained_engine_identity(state) {Ok(engine)=>engine,Err(error)=>return json!({"error":error}).to_string()};
    let mut a = sqx_assistant::Assistant::new(cfg, &series.symbol, series.bars.clone(), inst, pyp).with_backtest_config(simulation)
        .with_trial_archive(state.archive.clone(),engine,json!({"timeframe":series.timeframe,"calendar":series.calendar,"source":series.source,"data_quality":quality}));
    let answer=a.run(&question);
    let mut response=match &answer {
        Ok(answer) => json!({ "answer": answer,"research_context":a.research_context(),"data_quality":quality,"candidate_evaluations":a.candidate_evaluations(),"detail_evaluations":a.detail_evaluations() }),
        Err(e) => json!({ "error": e,"research_context":a.research_context(),"data_quality":quality,"candidate_evaluations":a.candidate_evaluations(),"detail_evaluations":a.detail_evaluations() }),
    };
    if !a.candidate_evaluations().is_empty() {
        match archive_assistant_candidates(state,&series,a.research_context(),json!(quality),a.candidate_evaluations(),a.detail_evaluations(),a.trial_executions(),answer.is_ok()) {
            Ok(archive)=>response["archive"]=archive,
            Err(error)=>response["error"]=json!(format!("Assistant evidence could not be archived: {error}")),
        }
    }
    response.to_string()
}

pub(super) fn archive_assistant_candidates(state:&State,series:&SymbolSeries,context:serde_json::Value,quality:serde_json::Value,candidates:&[serde_json::Value],details:&[serde_json::Value],executions:&[serde_json::Value],completed:bool)->Result<serde_json::Value,String>{
    let dataset=json!(ArchivedDataset{symbol:series.symbol.clone(),timeframe:series.timeframe,instrument:instrument_for(&series.symbol),calendar:series.calendar.clone(),source:series.source.clone(),normalization:series.normalization.clone(),bars:series.bars.clone()});
    let request=json!({"research_kind":"assistant_candidates","research_context":context,"data_quality":quality});
    // Provider prose, prompts and configuration are deliberately not archive inputs.
    let result=json!({"candidate_evaluations":candidates,"detail_evaluations":details,"trial_executions":executions,"session_completed":completed,"scope":"Generation and details summaries with full executed trial results. Per-trial checkpoints preserve inputs/results; provider-conversation resume and independent validation are unavailable."});
    let engine=retained_engine_identity(state)?;
    let id=state.archive.save(engine.clone(),dataset,json!({"name":"AI candidate research","kind":"assistant_candidates"}),request,result)?;
    let stored=state.archive.load(&id)?;
    Ok(json!({"run_id":id,"dataset_id":stored.run.dataset_id,"engine_id":engine,"replay_available":false}))
}

// Stable, non-cryptographic identity for detecting changes to the loaded bars.
// Encode explicitly rather than relying on Rust's unspecified default hasher.
