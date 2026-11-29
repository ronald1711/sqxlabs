use super::*;

pub(super) fn route(method: &str, full_path: &str, body: &str, state: &State) -> (&'static str, &'static str, String) {
    let (path, qsym) = query_symbol(full_path);
    if method == "POST" {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
            if value.get("intrabar_up_first").is_some() {
                return ("200 OK", "application/json", json!({"error":"Replace intrabar_up_first with explicit intrabar_policy: adverse_first, favorable_first, high_first or low_first"}).to_string());
            }
            if let Some(policy) = value.get("intrabar_policy") {
                if let Err(error) = serde_json::from_value::<sqx_backtest::IntrabarPolicy>(policy.clone()) {
                    return ("200 OK", "application/json", json!({"error":error.to_string()}).to_string());
                }
            }
            if let Some(account) = value.get("account") {
                let parsed = serde_json::from_value::<sqx_backtest::AccountConfig>(account.clone())
                    .map_err(|e| e.to_string()).and_then(|a| a.validate());
                if let Err(error) = parsed { return ("200 OK", "application/json", json!({"error":error}).to_string()); }
            }
            if matches!(path, "/api/backtest" | "/api/generate" | "/api/portfolio" | "/api/portfolio/databank" | "/api/robustness" | "/api/optimize" | "/api/pipeline" | "/api/analyze") {
                let symbol = value.get("symbol").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(series) = find_series(state, symbol) {
                    let quality=sqx_data::quality::audit(&series.bars,series.timeframe,sqx_data::quality::now_ms(),series.calendar.as_ref());
                    if !quality.errors.is_empty() {return ("200 OK","application/json",json!({"error":quality.errors.join("; "),"data_quality":quality}).to_string());}
                    if (quality.missing_open_intervals>0 || quality.unclassified_intervals>0 || quality.irregular_steps>0) && !value.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false) {
                        return ("200 OK","application/json",json!({"error":"Unresolved data gaps: inspect data quality/calendar or explicitly allow_data_gaps for exploration","data_quality":quality}).to_string());
                    }
                    let config=match config_for_series(&value,&series){Ok(config)=>config,Err(error)=>return ("200 OK","application/json",json!({"error":error}).to_string())};
                    if let Err(error) = sqx_backtest::validate_backtest_inputs(&series.bars, &instrument_for(&series.symbol), &config) {
                        return ("200 OK", "application/json", json!({"error":error}).to_string());
                    }
                }
            }
        }
    }
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => ("200 OK", "text/html; charset=utf-8", INDEX.to_string()),
        ("GET", "/mcp-settings.js") => ("200 OK", "text/javascript; charset=utf-8", include_str!("../../../frontend/assets/mcp-settings.js").to_string()),
        ("GET", "/diagnostics.js") => ("200 OK", "text/javascript; charset=utf-8", include_str!("../../../frontend/assets/diagnostics.js").to_string()),
        ("GET", "/operation-status.js") => ("200 OK", "text/javascript; charset=utf-8", include_str!("../../../frontend/assets/operation-status.js").to_string()),
        ("GET", "/workspace.js") => ("200 OK", "text/javascript; charset=utf-8", include_str!("../../../frontend/assets/workspace.js").to_string()),
        ("GET", "/api/mcp/config") => ("200 OK", "application/json", mcp_settings::route("read","{}")),
        ("POST", "/api/mcp/config") => ("200 OK", "application/json", mcp_settings::route("save",body)),
        ("POST", "/api/mcp/logs") => ("200 OK", "application/json", mcp_settings::route("logs",body)),
        ("POST", "/api/mcp/probe") => ("200 OK", "application/json", mcp_settings::route("probe",body)),
        ("GET", "/api/indicators") => ("200 OK", "application/json", indicators_json()),
        ("GET", "/api/catalog") => ("200 OK", "application/json", catalog_json()),
        ("GET", "/api/datasources") => ("200 OK", "application/json", datasources_json(state)),
        ("GET", "/api/questdb/symbols") => ("200 OK", "application/json", questdb_symbols_json(state)),
        ("POST", "/api/questdb/load") => ("200 OK", "application/json", questdb_load_json(body, state)),
        ("POST", "/api/data/review") => ("200 OK", "application/json", calendar_settings::route("inspect",body,state)),
        ("POST", "/api/calendar/refetch") => ("200 OK", "application/json", calendar_settings::route("refetch",body,state)),
        ("POST", "/api/calendar/preview") => ("200 OK", "application/json", calendar_settings::route("preview",body,state)),
        ("POST", "/api/calendar/save") => ("200 OK", "application/json", calendar_settings::route("save",body,state)),
        ("GET", "/calendar-settings.js") => ("200 OK", "text/javascript; charset=utf-8", include_str!("../../../frontend/assets/calendar-settings.js").to_string()),
        ("GET", "/api/data") => ("200 OK", "application/json", data_json(state, &qsym)),
        ("POST", "/api/backtest") => ("200 OK", "application/json", archived_backtest_json(body, state)),
        ("GET", "/api/experiments/backup") => ("200 OK", "application/json", experiment_json("backup",&json!({"experiment_id":query_param(full_path,"id")}).to_string(),state)),
        ("POST", "/api/experiments/restore") => ("200 OK", "application/json", experiment_json("restore",body,state)),
        ("POST", "/api/experiments/create") => ("200 OK", "application/json", experiment_json("create",body,state)),
        ("POST", "/api/experiments/trial") => ("200 OK", "application/json", experiment_json("trial",body,state)),
        ("POST", "/api/experiments/jobs/start") => ("200 OK", "application/json", experiment_json("job_start",body,state)),
        ("POST", "/api/experiments/jobs/step") => ("200 OK", "application/json", experiment_json("job_step",body,state)),
        ("POST", "/api/experiments/search") => ("200 OK", "application/json", experiment_json("search",body,state)),
        ("POST", "/api/experiments/reveal") => ("200 OK", "application/json", experiment_json("reveal",body,state)),
        ("GET", "/api/experiments") => ("200 OK", "application/json", experiment_json("list","{}",state)),
        ("GET", "/api/experiments/status") => ("200 OK", "application/json", experiment_json("status",&json!({"experiment_id":query_param(full_path,"id")}).to_string(),state)),
        ("GET", "/api/evolution/jobs") => ("200 OK", "application/json", evolution_json("list","{}",state)),
        ("GET", "/api/evolution/backup") => ("200 OK", "application/json", evolution_json("backup",&json!({"job_id":query_param(full_path,"id")}).to_string(),state)),
        ("GET", "/api/evolution/status") => ("200 OK", "application/json", evolution_json("status",&json!({"job_id":query_param(full_path,"id")}).to_string(),state)),
        ("POST", "/api/evolution/replay") => ("200 OK", "application/json", evolution_json("replay",body,state)),
        ("POST", "/api/evolution/restore") => ("200 OK", "application/json", evolution_json("restore",body,state)),
        ("POST", "/api/evolution/start") => ("200 OK", "application/json", evolution_json("start",body,state)),
        ("POST", "/api/evolution/advance") => ("200 OK", "application/json", evolution_json("advance",body,state)),
        ("GET", "/api/comparisons") => ("200 OK", "application/json", comparison_list_json(state)),
        ("GET", "/api/comparison") => ("200 OK", "application/json", comparison_read_json(&query_param(full_path,"id"),state)),
        ("POST", "/api/comparison/import") => ("200 OK", "application/json", comparison_import_json(body,state)),
        ("POST", "/api/comparison/restore") => ("200 OK", "application/json", comparison_restore_json(body,state)),
        ("GET", "/api/pipeline/search-candidate") => ("200 OK", "application/json", pipeline_action_json("search_candidate",&json!({"run_id":query_param(full_path,"id"),"candidate":query_param(full_path,"candidate")}).to_string(),state)),
        ("GET", "/api/pipeline/search-assessments") => ("200 OK", "application/json", pipeline_action_json("search_assessments",&json!({"run_id":query_param(full_path,"id")}).to_string(),state)),
        ("GET", "/api/pipeline/status") => ("200 OK", "application/json", pipeline_action_json("status",&json!({"run_id":query_param(full_path,"id")}).to_string(),state)),
        ("GET", "/api/pipeline/backup") => ("200 OK", "application/json", pipeline_action_json("backup",&json!({"run_id":query_param(full_path,"id")}).to_string(),state)),
        ("POST", "/api/pipeline/restore") => ("200 OK", "application/json", pipeline_action_json("restore",body,state)),
        ("POST", "/api/pipeline/replay") => ("200 OK", "application/json", pipeline_action_json("replay",body,state)),
        ("GET", "/api/research/runs") => ("200 OK", "application/json", research_list_json(state)),
        ("GET", "/api/research/run") => ("200 OK", "application/json", match state.archive.load(&query_param(full_path,"id")) {Ok(bundle)=>json!(bundle).to_string(),Err(e)=>json!({"error":e}).to_string()}),
        ("POST", "/api/research/replay") => ("200 OK", "application/json", research_replay_json(body,state)),
        ("POST", "/api/research/restore") => ("200 OK", "application/json", research_restore_json(body,state)),
        ("POST", "/api/generate") => ("200 OK", "application/json", generate_json(body, state)),
        ("POST", "/api/portfolio") => ("200 OK", "application/json", portfolio_json(body, state)),
        ("POST", "/api/pseudocode") => ("200 OK", "application/json", pseudocode_json(body)),
        ("POST", "/api/robustness") => ("200 OK", "application/json", robustness_json(body, state)),
        ("POST", "/api/optimize") => ("200 OK", "application/json", optimize_json(body, state)),
        ("POST", "/api/pipeline") => ("200 OK", "application/json", pipeline_json(body, state)),
        ("POST", "/api/export") => ("200 OK", "application/json", export_json(body)),
        ("POST", "/api/analyze") => ("200 OK", "application/json", analyze_json(body, state)),
        ("GET", "/api/data/saved") => ("200 OK", "application/json", saved_datasets_json("list","{}",state)),
        ("POST", "/api/data/load") => ("200 OK", "application/json", saved_datasets_json("load",body,state)),
        ("POST", "/api/data/import") => ("200 OK", "application/json", import_json(body, state)),
        ("POST", "/api/data/delete") => ("200 OK", "application/json", delete_json(body, state)),
        ("POST", "/api/assistant") => ("200 OK", "application/json", assistant_json(body, state)),
        ("GET", "/api/assistant/config") => ("200 OK", "application/json", assistant_config_json()),
        ("POST", "/api/assistant/config") => ("200 OK", "application/json", assistant_config_save_json(body)),
        ("GET", "/api/databank") => ("200 OK", "application/json", databank_json(state)),
        ("GET", "/api/databank.csv") => ("200 OK", "text/csv; charset=utf-8", databank_csv(state)),
        ("POST", "/api/databank/clear") => ("200 OK", "application/json", databank_clear(state)),
        ("GET", "/api/project/list") => ("200 OK", "application/json", project_list_json()),
        ("GET", "/api/project/load") => ("200 OK", "application/json", project_load_json(&query_param(full_path, "name"))),
        ("POST", "/api/project/save") => ("200 OK", "application/json", project_save_json(body)),
        ("POST", "/api/portfolio/databank") => ("200 OK", "application/json", portfolio_databank_json(body, state)),
        ("GET", "/api/profiles") => ("200 OK", "application/json", profiles_json()),
        ("POST", "/api/profiles/save") => ("200 OK", "application/json", profile_save_json(body)),
        ("POST", "/api/profiles/delete") => ("200 OK", "application/json", profile_delete_json(body)),
        _ => ("404 Not Found", "text/plain", "not found".to_string()),
    }
}
