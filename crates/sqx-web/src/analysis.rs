use super::*;

pub(super) fn analyze_json(body: &str, state: &State) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let series = match find_series(state, &symbol) {
        Some(s) => s,
        None => return json!({ "error": "no data" }).to_string(),
    };
    let quality=match research_data_quality(&series,&val,sqx_data::quality::now_ms()) {Ok(quality)=>quality,Err(error)=>return error.to_string()};
    let inst = instrument_for(&series.symbol);
    let pyp = pyp_for(&series.bars);
    let cfg = match config_for_series(&val,&series){Ok(config)=>config,Err(error)=>return json!({"error":error}).to_string()};
    if let Err(error)=sqx_backtest::validate_backtest_inputs(&series.bars,&inst,&cfg){return json!({"error":error}).to_string();}
    let research_context=json!({"data_quality":quality,"config":cfg,"data_gaps_acknowledged":val.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false),"scope":"Exploratory single-strategy analysis on the supplied dataset; no independent validation or live execution parity."});
    let s: Strategy = match serde_json::from_str(body) {
        Ok(s) => s,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let r = backtest(&s, &series.bars, &inst, &cfg);
    if !r.errors.is_empty(){return json!({"error":r.errors.join("; ")}).to_string();}
    let report = sqx_analyzer::analyze(&r, &series.bars, pyp);
    if !report.errors.is_empty(){return json!({"error":report.errors.join("; "),"research_context":research_context}).to_string();}
    json!({"research_context":research_context, "markdown": sqx_analyzer::render_markdown(&report) }).to_string()
}

pub(super) fn export_json(body: &str) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let label = val.get("engine").and_then(|v| v.as_str()).unwrap_or("mql5");
    let Some(engine) = sqx_export::Engine::from_label(label) else { return json!({"error":"Unknown export engine"}).to_string(); };
    let strategy_val = match val.get("strategy") {
        Some(v) => v.clone(),
        None => return json!({ "error": "strategy required" }).to_string(),
    };
    let s: Strategy = match serde_json::from_value(strategy_val) {
        Ok(s) => s,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let report = sqx_export::export_report(&s, engine);
    json!({ "engine": engine.label(), "code": report.code, "status": report.status, "deployment_ready": false,
        "error": if report.blockers.is_empty() {None} else {Some(report.blockers.join(" "))},
        "blockers": report.blockers, "limitations": report.limitations }).to_string()
}
