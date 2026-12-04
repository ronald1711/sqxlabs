use super::*;

pub(super) fn robustness_json(body: &str, state: &State) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let (creation_guard,existing)=match reserve_stress_request(&val,state){Ok(result)=>result,Err(error)=>return json!({"error":error}).to_string()};
    if let Some(id)=existing {
        return json!({"recovery_required":true,"message":"This request already has a saved study. Inspect Saved research runs to check its status or resume; no additional study was started.","archive":{"started_run_id":id}}).to_string();
    }
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let series = match find_series(state, &symbol) {
        Some(s) => s,
        None => return json!({ "error": "no data" }).to_string(),
    };
    let s: Strategy = match serde_json::from_str(body) {
        Ok(s) => s,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let quality=match research_data_quality(&series,&val,sqx_data::quality::now_ms()) {Ok(quality)=>quality,Err(error)=>return error.to_string()};
    let inst = instrument_for(&series.symbol);
    let base = match config_for_series(&val,&series){Ok(config)=>config,Err(error)=>return json!({"error":error}).to_string()};
    let spec=RobustnessSpec{config:base,scenarios:vec![(0.0,0.0,0.0),(10.0,0.0,0.0),(0.0,5.0,0.0),(10.0,5.0,0.0),(10.0,5.0,7.0),(20.0,10.0,10.0)],runs:1000,skip_probability:0.1,seed:42,context:json!({"data_quality":quality,"data_gaps_acknowledged":val.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false)})};
    let pipeline=sqx_pipeline::Pipeline{name:format!("{} — stress test",s.name),tasks:vec![sqx_pipeline::Task{kind:sqx_pipeline::TaskKind::Sensitivity{
        strategy:s,scenarios:spec.scenarios.clone(),mc_runs:spec.runs,mc_seed:spec.seed,skip_probability:spec.skip_probability,
    }}]};
    let request=json!({"research_kind":"cli_pipeline_started","origin":"web_robustness","attempt_id":format!("{:032x}",rand::random::<u128>()),
        "web_request":val,"config":spec.config,"seed":spec.seed,"periods_per_year":pyp_for(&series.bars)});
    let dataset=json!({"symbol":series.symbol,"timeframe":series.timeframe,"instrument":inst,"calendar":series.calendar,"source":series.source,
        "normalization":series.normalization,"bars":series.bars,"source_context":spec.context});
    let specification=json!({"pipeline":pipeline,"generator":GeneratorConfig::default()});
    let started=match retained_engine_identity(state).and_then(|engine|state.archive.save(engine,dataset,specification,request,json!({"status":"execution_not_recorded"}))) {
        Ok(id)=>id,Err(error)=>return json!({"error":format!("Stress test could not be started in the research archive: {error}")}).to_string()
    };
    drop(creation_guard);
    let recovered=match sqx_project::pipeline_archive::recover(&state.archive,&started,true){
        Ok(result)=>result,Err(error)=>return json!({"error":format!("Stress test stopped: {error}. Inspect Saved research before retrying."),"archive":{"started_run_id":started}}).to_string()
    };
    let mut response=match &recovered.report.robustness {
        Some(study)=>match &study.monte_carlo {
            Some(mc)=>render_robustness_report(&study.base,&study.what_if,mc,&spec),
            None=>json!({"error":study.base.errors.join("; ")}),
        },
        None=>json!({"error":recovered.report.errors.join("; ")}),
    };
    response["archive"]=json!({"run_id":recovered.completion_id,"started_run_id":started});response.to_string()
}


pub(super) fn compute_robustness_report(s:&Strategy,series:&SymbolSeries,inst:&Instrument,spec:&RobustnessSpec)->serde_json::Value {
    if spec.runs==0 || spec.runs>10000 || spec.scenarios.len()>100 {return json!({"error":"Invalid robustness workload"});}
    let r = backtest(s, &series.bars, inst, &spec.config);
    if !r.errors.is_empty(){return json!({"error":r.errors.join("; ")});}
    let rows = what_if(s, &series.bars, inst, &spec.config, &spec.scenarios);
    let mc = monte_carlo_trade_manipulation(&r.trades, spec.runs, spec.skip_probability, spec.seed);
    render_robustness_report(&r,&rows,&mc,spec)
}

pub(super) fn render_robustness_report(r:&BacktestResult,rows:&[sqx_robustness::WhatIfRow],mc:&sqx_robustness::MonteCarloReport,spec:&RobustnessSpec)->serde_json::Value {
    json!({
        "data_quality":spec.context["data_quality"],
        "data_gaps_acknowledged":spec.context["data_gaps_acknowledged"],
        "interpretation":"Exploratory sensitivity analysis; resampling observed trades does not establish independence, statistical power or live execution parity.",
        "what_if": rows.iter().map(|w| json!({
            "spread": w.spread, "slippage": w.slippage, "commission": w.commission,
            "net_profit": w.net_profit, "profit_factor": w.profit_factor,"errors":w.errors
        })).collect::<Vec<_>>(),
        "mc": {
            "errors":mc.errors,
            "runs": mc.runs,
            "seed":spec.seed,"skip_probability":spec.skip_probability,"samples":monte_carlo_samples_json(&mc),
            "net_p5": mc.net_profit_5pct,
            "net_p50": mc.net_profit_50pct,
            "net_p95": mc.net_profit_95pct,
            "losing_pct": mc.losing_runs_pct,
            "positive_pct":mc.positive_runs_pct,"flat_pct":mc.flat_runs_pct,
            "max_dd_95": mc.max_drawdown_95pct
        },
        "trades": r.trades.len()
    })
}
