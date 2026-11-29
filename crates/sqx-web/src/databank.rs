use super::*;

pub(super) fn recorded_result_key(r: &serde_json::Value) -> Option<String> {
    r.get("strategy")?;
    serde_json::to_string(r).ok()
}

pub(super) fn dedupe_push(db: &mut Vec<serde_json::Value>, rows: &[serde_json::Value]) {
    let mut seen: std::collections::HashSet<String> = db.iter().filter_map(recorded_result_key).collect();
    for r in rows {
        if let Some(key) = recorded_result_key(r) {
            if seen.insert(key) {
                db.push(r.clone());
            }
        }
    }
}

pub(super) fn databank_push(state: &State, rows: &[serde_json::Value]) {
    let mut db = state.databank.write().unwrap();
    dedupe_push(&mut db, rows);
    drop(db);
    persist_databank(state);
}

pub(super) fn persist_databank(state: &State) {
    let rows = state.databank.read().unwrap();
    let _ = std::fs::create_dir_all("data");
    let _ = std::fs::write(
        "data/databank.json",
        serde_json::to_string_pretty(&*rows).unwrap_or_default(),
    );
}

pub(super) fn portfolio_databank_json(body: &str, state: &State) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let (creation_guard,existing)=match reserve_web_research_request("web_portfolio_combination",&val,state){Ok(result)=>result,Err(error)=>return json!({"error":error}).to_string()};
    if let Some(id)=existing{return json!({"recovery_required":true,"message":"This selection already has a saved portfolio study. Inspect Saved research before retrying.","archive":{"started_run_id":id}}).to_string();}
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
    let mut research_context=json!({"data_quality":quality,"config":cfg,"data_gaps_acknowledged":val.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false),"scope":"Exploratory analysis; portfolio combinations are weighted independent simulations, not shared-account execution or independent validation."});
    let top = val.get("top").and_then(|v| v.as_u64()).unwrap_or(5).clamp(2, 20) as usize;
    let rows = state.databank.read().unwrap().clone();
    let mut strategies: Vec<(String, Strategy)> = Vec::new();let mut selected_rows=Vec::new();
    if let Some(selected) = val.get("strategies") {
        match serde_json::from_value::<Vec<Strategy>>(selected.clone()) {
            Ok(selected) if (2..=20).contains(&selected.len()) => {
                strategies = selected.into_iter().map(|s| (s.name.clone(), s)).collect();
            }
            _ => return json!({"error": "select between 2 and 20 valid strategies"}).to_string(),
        }
    } else {
        for r in rows.iter() {
            let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if let Ok(s) = serde_json::from_value::<Strategy>(r.get("strategy").cloned().unwrap_or(json!({}))) {
                selected_rows.push(r.clone());strategies.push((name, s));
            }
            if strategies.len() >= top {
                break;
            }
        }
    }
    if strategies.len() < 2 {
        return json!({ "error": "need at least 2 databank strategies" }).to_string();
    }
    let names: Vec<String> = strategies.iter().map(|(n, _)| n.clone()).collect();
    research_context["selection_origin"]=json!(if val.get("strategies").is_some(){"explicit_client_selection"}else{"databank_order"});
    research_context["databank_rows"]=json!(selected_rows);
    let pipeline=sqx_pipeline::Pipeline{name:"Selected portfolio composition".into(),tasks:vec![sqx_pipeline::Task{kind:sqx_pipeline::TaskKind::PortfolioCombination{
        names:names.clone(),strategies:strategies.into_iter().map(|(_,strategy)|strategy).collect(),
    }}]};
    let request=json!({"research_kind":"cli_pipeline_started","origin":"web_portfolio_combination","attempt_id":format!("{:032x}",rand::random::<u128>()),"web_request":val,"config":cfg,"seed":0,"periods_per_year":pyp});
    let dataset=json!({"symbol":series.symbol,"timeframe":series.timeframe,"instrument":inst,"calendar":series.calendar,"source":series.source,"normalization":series.normalization,"bars":series.bars,"source_context":research_context});
    let specification=json!({"pipeline":pipeline,"generator":GeneratorConfig::default()});
    let started=match retained_engine_identity(state).and_then(|engine|state.archive.save(engine,dataset,specification,request,json!({"status":"execution_not_recorded"}))){Ok(id)=>id,Err(error)=>return json!({"error":format!("Portfolio composition could not be archived: {error}")}).to_string()};
    drop(creation_guard);
    let recovered=match sqx_project::pipeline_archive::recover(&state.archive,&started,true){Ok(result)=>result,Err(error)=>return json!({"error":format!("Portfolio composition stopped: {error}. Inspect Saved research before retrying."),"archive":{"started_run_id":started}}).to_string()};
    let receipt=json!({"started_run_id":started,"run_id":recovered.completion_id});
    let study=match recovered.report.portfolio_combination{Some(study)=>study,None=>return json!({"error":recovered.report.errors.join("; "),"archive":receipt}).to_string()};
    if !study.errors.is_empty(){let failures:Vec<_>=study.components.iter().enumerate().filter(|(_,row)|!row.errors.is_empty()).map(|(index,row)|json!({"strategy":names[index],"errors":row.errors})).collect();return json!({"error":format!("Portfolio contains invalid component simulations: {}",study.errors.join("; ")),"components":failures,"archive":receipt,"research_context":research_context}).to_string();}
    let no_trade_components:Vec<_>=study.components.iter().enumerate().filter(|(_,row)|row.result.trades.is_empty()).map(|(i,_)|names[i].clone()).collect();
    let pf=match study.combined{Some(pf)=>pf,None=>return json!({"error":"Portfolio composition has no combined result","archive":receipt}).to_string()};
    json!({
        "archive":receipt,
        "no_trade_components":no_trade_components,
        "research_context":research_context,
        "account_currency":pf.account_currency,
        "symbol": series.symbol,
        "components": names,
        "metrics": metrics_json(&pf.metrics),
        "correlation": pf.correlation,
        "equity": pf.equity
    })
    .to_string()
}
