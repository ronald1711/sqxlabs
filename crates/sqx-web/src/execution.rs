use super::*;

#[cfg(test)]
pub(super) fn backtest_json(body: &str, state: &State) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let series = match find_series(state, &symbol) {
        Some(s) => s,
        None => return json!({ "error": "no data" }).to_string(),
    };
    backtest_series_json(body, &series, &instrument_for(&series.symbol))
}

pub(super) fn backtest_series_json(body: &str, series: &SymbolSeries, inst: &Instrument) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) { Ok(v)=>v,Err(e)=>return json!({"error":e.to_string()}).to_string() };
    let s: Strategy = match serde_json::from_str(body) {
        Ok(s) => s,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let pyp = pyp_for(&series.bars);
    let cfg = match val.get("_resolved_config") {
        Some(value)=>match serde_json::from_value::<BacktestConfig>(value.clone()){Ok(c)=>c,Err(e)=>return json!({"error":e.to_string()}).to_string()},
        None=>match config_for_series(&val,&series){Ok(config)=>config,Err(error)=>return json!({"error":error}).to_string()},
    };
    let cutoff=val.get("_data_as_of_ms").and_then(|v|v.as_i64()).unwrap_or_else(sqx_data::quality::now_ms);
    let quality=match research_data_quality(series,&val,cutoff) {Ok(quality)=>quality,Err(error)=>return error.to_string()};
    let result = backtest(&s, &series.bars, &inst, &cfg);
    if !result.errors.is_empty() { return json!({"error": result.errors.join("; ")}).to_string(); }
    let m = compute_metrics(&result, series.bars.len(), pyp);
    let path_sensitivity: Vec<_> = if val.get("compare_paths").and_then(|v|v.as_bool()).unwrap_or(false) {
        sqx_backtest::backtest_path_scenarios(&s, &series.bars, &inst, &cfg).into_iter().map(|(policy, run)| {
            let metrics = compute_metrics(&run, series.bars.len(), pyp);
            json!({"policy":policy, "final_equity":run.final_equity, "trades":run.trades.len(),
                "ambiguous_candles":run.ambiguous_bars.len(), "metrics":metrics_json(&metrics), "errors":run.errors})
        }).collect()
    } else { Vec::new() };
    let equity = result.equity.clone();
    json!({
        "metrics": metrics_json(&m),
        "final_equity": result.final_equity,
        "equity": equity,
        "trades": result.trades.len(),
        "ambiguous_bars": result.ambiguous_bars,
        "path_sensitivity": path_sensitivity,
        "rejected_orders": result.rejected_orders.iter().map(|r| json!({"time":r.time, "direction":format!("{:?}", r.direction), "requested_lots":r.requested_lots, "reason":r.reason})).collect::<Vec<_>>(),
        "trade_details": result.trades.iter().map(|t| json!({
            "id": t.id, "direction": format!("{:?}", t.direction),
            "open_time": t.open_time, "close_time": t.close_time,
            "open_price": t.open_price, "close_price": t.close_price,
            "size": t.size, "pnl": t.pnl, "commission": t.commission, "financing": t.financing,
            "exit_reason": format!("{:?}", t.exit_reason)
        })).collect::<Vec<_>>(),
        "run_context": {
            "engine_version": env!("CARGO_PKG_VERSION"),
            "normalization":normalization_status(series),
            "data_quality":quality,
            "data_gaps_acknowledged":val.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false),
            "account": cfg.account,
            "account_currency": cfg.account.currency, "max_leverage": cfg.account.max_leverage,
            "stop_out_ratio": cfg.account.stop_out_ratio,
            "long_financing_per_lot": cfg.account.long_financing_per_lot,
            "short_financing_per_lot": cfg.account.short_financing_per_lot,
            "symbol": series.symbol, "timeframe": series.timeframe, "calendar":series.calendar,"source":series.source,
            "bars": series.bars.len(), "data_fingerprint": bars_fingerprint(&series.bars),
            "first_time": series.bars.first().map(|b| b.time),
            "last_time": series.bars.last().map(|b| b.time),
            "initial_deposit": cfg.initial_deposit, "spread_points": cfg.spread_points,
            "slippage_points": cfg.slippage_points, "commission_per_lot": cfg.commission_per_lot,
            "intrabar_policy": cfg.intrabar_policy,
            "entry_timing": "next_bar_open", "signal_exit_timing": "next_bar_open",
            "mode": result.execution.mode, "execution": result.execution, "seed": null
        },
        "pseudocode": render_pseudocode(&s),
        "symbol": series.symbol
    })
    .to_string()
}

pub(super) fn generate_json(body: &str, state: &State) -> String {
    #[derive(serde::Deserialize)]
    struct Req {
        count: usize,
        requirements: Option<search_requirements::Requirements>,
        seed: u64,
        #[serde(default)]
        symbol: String,
        #[serde(default)]
        min_conditions: Option<usize>,
        #[serde(default)]
        max_conditions: Option<usize>,
        #[serde(default)]
        sl_min: Option<f64>,
        #[serde(default)]
        sl_max: Option<f64>,
        #[serde(default)]
        pt_min: Option<f64>,
        #[serde(default)]
        pt_max: Option<f64>,
        #[serde(default)]
        size: Option<f64>,
        #[serde(default)]
        long: Option<bool>,
        #[serde(default)]
        short: Option<bool>,
        #[serde(default)]
        param_ranges: Vec<ParamRange>,
    }
    #[derive(serde::Deserialize)]
    struct ParamRange {
        indicator: String,
        param: String,
        min: f64,
        max: f64,
    }
    let req: Req = match serde_json::from_str(body) {
        Ok(r) => r,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let val:serde_json::Value=serde_json::from_str(body).expect("request already parsed");
    if !(1..=2000).contains(&req.count){return json!({"error":"count must be between 1 and 2000"}).to_string();}
    if let Some(requirements) = &req.requirements {
        if let Err(error) = requirements.validate() {
            return json!({"error": error}).to_string();
        }
    }
    let (creation_guard,existing)=match reserve_web_research_request("web_generation",&val,state){Ok(result)=>result,Err(error)=>return json!({"error":error}).to_string()};
    if let Some(id)=existing{return json!({"recovery_required":true,"message":"This request already has a saved generation study. Inspect Saved research before retrying.","archive":{"started_run_id":id}}).to_string();}
    let series = match find_series(state, &req.symbol) {
        Some(s) => s,
        None => return json!({ "error": "no data" }).to_string(),
    };

    let quality=match research_data_quality(&series,&val,sqx_data::quality::now_ms()) {Ok(quality)=>quality,Err(error)=>return error.to_string()};
    let mut research_context=json!({"data_quality":quality,"data_gaps_acknowledged":val.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false),"scope":"Exploratory research; candidate selection and data reuse require separate final-test validation."});
    let inst = instrument_for(&series.symbol);
    let cfg = match config_for_series(&val,&series){Ok(config)=>config,Err(error)=>return json!({"error":error}).to_string()};
    research_context["config"]=json!(cfg);
    research_context["symbol"]=json!(series.symbol);
    research_context["timeframe"]=json!(series.timeframe);
    if let Err(error)=sqx_backtest::validate_backtest_inputs(&series.bars,&inst,&cfg){return json!({"error":error}).to_string();}
    let pyp = pyp_for(&series.bars);
    let count = req.count;
    let gen = GeneratorConfig {
        min_conditions: req.min_conditions.unwrap_or(1),
        max_conditions: req.max_conditions.unwrap_or(3),
        sl_points: (req.sl_min.unwrap_or(0.0), req.sl_max.unwrap_or(200.0)),
        pt_points: (req.pt_min.unwrap_or(0.0), req.pt_max.unwrap_or(400.0)),
        fixed_size: req.size.unwrap_or(0.1),
        long: req.long.unwrap_or(true),
        short: req.short.unwrap_or(true),
        param_ranges: req.param_ranges.into_iter().map(|r| (r.indicator, r.param, r.min, r.max)).collect(),
    };
    if let Err(error)=gen.validate(){return json!({"error":error}).to_string();}
    let min_trades = req.requirements.as_ref().map_or(5, |requirements| requirements.min_trades as usize);
    let pipeline=sqx_pipeline::Pipeline{name:"Dashboard quick search".into(),tasks:vec![sqx_pipeline::Task{kind:sqx_pipeline::TaskKind::Generate{count,min_trades}}]};
    let request=json!({"research_kind":"cli_pipeline_started","origin":"web_generation","attempt_id":format!("{:032x}",rand::random::<u128>()),"web_request":val,"config":cfg,"seed":req.seed,"periods_per_year":pyp});
    let dataset=json!({"symbol":series.symbol,"timeframe":series.timeframe,"instrument":inst,"calendar":series.calendar,"source":series.source,"normalization":series.normalization,"bars":series.bars,"source_context":research_context});
    let started=match retained_engine_identity(state).and_then(|engine|state.archive.save(engine,dataset,json!({"pipeline":pipeline,"generator":gen}),request,json!({"status":"execution_not_recorded"}))){Ok(id)=>id,Err(error)=>return json!({"error":format!("Generation could not be archived: {error}")}).to_string()};
    drop(creation_guard);
    let recovered=match sqx_project::pipeline_archive::recover(&state.archive,&started,true){Ok(result)=>result,Err(error)=>return json!({"error":format!("Generation stopped: {error}. Inspect Saved research before retrying."),"archive":{"started_run_id":started}}).to_string()};
    let receipt=json!({"started_run_id":started,"run_id":recovered.completion_id});
    if !recovered.report.errors.is_empty(){return json!({"error":recovered.report.errors.join("; "),"research_context":research_context,"archive":receipt}).to_string();}
    let assessments = &recovered.search_assessments;
    let rows:Vec<_>=recovered.report.databank.iter().filter_map(|strategy|recovered.report.builds.iter().find(|r|r.evaluation.strategy==*strategy).map(|row|{
        let m=&row.evaluation.metrics;json!({"name":strategy.name,"research_context":research_context,"profit_factor":m.profit_factor,"net_profit":m.net_profit,"trades":m.number_of_trades,"dd_pct":m.max_drawdown_pct,"strategy":strategy,"source_run_id":receipt["run_id"],"source_started_run_id":started,"source_candidate_index":row.candidate_index})
    })).filter(|row| {
        assessments.as_ref().is_none_or(|checks| checks.iter().any(|assessment| {
            row["source_candidate_index"].as_u64() == Some(assessment.candidate_index as u64) && assessment.passed
        }))
    }).take(20).collect();
    databank_push(state,&rows);
    json!({"research_context":research_context,"results":rows,"assessments":assessments,"symbol":series.symbol,"archive":receipt}).to_string()
}

pub(super) fn portfolio_json(body: &str, state: &State) -> String {
    #[derive(serde::Deserialize)]
    struct Req {
        count: usize,
        seed: u64,
        top: usize,
        min_k: usize,
        max_k: usize,
        #[serde(default)]
        symbol: String,
    }
    let req: Req = match serde_json::from_str(body) {
        Ok(r) => r,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let val:serde_json::Value=serde_json::from_str(body).expect("request already parsed");
    if !(10..=2000).contains(&req.count) || !(2..=12).contains(&req.top) || req.min_k<2 || req.min_k>req.max_k || req.max_k>req.top {
        return json!({"error":"Portfolio requires 10..2000 candidates, a shortlist of 2..12, and 2 <= min_k <= max_k <= top"}).to_string();
    }
    let (creation_guard,existing)=match reserve_web_research_request("web_portfolio",&val,state){Ok(result)=>result,Err(error)=>return json!({"error":error}).to_string()};
    if let Some(id)=existing{return json!({"recovery_required":true,"message":"This request already has a saved portfolio study. Inspect Saved research before retrying.","archive":{"started_run_id":id}}).to_string();}
    let series = match find_series(state, &req.symbol) {
        Some(s) => s,
        None => return json!({ "error": "no data" }).to_string(),
    };
    let quality=match research_data_quality(&series,&val,sqx_data::quality::now_ms()) {Ok(quality)=>quality,Err(error)=>return error.to_string()};
    let inst = instrument_for(&series.symbol);
    let pyp = pyp_for(&series.bars);
    let cfg=match config_for_series(&val,&series){Ok(config)=>config,Err(error)=>return json!({"error":error}).to_string()};
    if let Err(error)=sqx_backtest::validate_backtest_inputs(&series.bars,&inst,&cfg){return json!({"error":error}).to_string();}
    let research_context=json!({"data_quality":quality,"config":cfg,"data_gaps_acknowledged":val.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false),"scope":"Exploratory analysis; portfolio combinations are weighted independent simulations, not shared-account execution or independent validation."});
    let count = req.count.clamp(10, 2000);
    let gen = GeneratorConfig::default();
    let mut rng = rand::rngs::StdRng::seed_from_u64(req.seed);
    let strategies: Vec<Strategy> = (0..count)
        .map(|i| random_strategy(&mut rng, &format!("p{i:04}"), &gen))
        .collect();
    let pipeline=sqx_pipeline::Pipeline{name:"Dashboard portfolio search".into(),tasks:vec![sqx_pipeline::Task{kind:sqx_pipeline::TaskKind::Portfolio{
        strategies,selection:sqx_portfolio::SearchConfig{min_trades:5,shortlist_limit:req.top,min_subset:req.min_k,max_subset:req.max_k},
    }}]};
    let request=json!({"research_kind":"cli_pipeline_started","origin":"web_portfolio","attempt_id":format!("{:032x}",rand::random::<u128>()),"web_request":val,"config":cfg,"seed":req.seed,"periods_per_year":pyp});
    let dataset=json!({"symbol":series.symbol,"timeframe":series.timeframe,"instrument":inst,"calendar":series.calendar,"source":series.source,"normalization":series.normalization,"bars":series.bars,"source_context":research_context});
    let specification=json!({"pipeline":pipeline,"generator":gen});
    let started=match retained_engine_identity(state).and_then(|engine|state.archive.save(engine,dataset,specification,request,json!({"status":"execution_not_recorded"}))){
        Ok(id)=>id,Err(error)=>return json!({"error":format!("Portfolio could not be archived: {error}")}).to_string()
    };
    drop(creation_guard);
    let recovered=match sqx_project::pipeline_archive::recover(&state.archive,&started,true){Ok(result)=>result,Err(error)=>return json!({"error":format!("Portfolio stopped: {error}. Inspect Saved research before retrying."),"archive":{"started_run_id":started}}).to_string()};
    let receipt=json!({"started_run_id":started,"run_id":recovered.completion_id});
    let study=match recovered.report.portfolio{Some(study)=>study,None=>return json!({"error":recovered.report.errors.join("; "),"archive":receipt}).to_string()};
    if !study.errors.is_empty(){return json!({"error":study.errors.join("; "),"research_context":research_context,"archive":receipt}).to_string();}
    let pf=match study.combined{Some(pf)=>pf,None=>return json!({"error":"Portfolio has no combined result","archive":receipt}).to_string()};
    let comps: Vec<_> = pf
        .components
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "weight": c.weight,
                "net_profit": c.net_profit,
                "max_drawdown_pct": c.max_drawdown_pct,
                "trades": c.trades
            })
        })
        .collect();
    json!({
        "archive":receipt,
        "research_context":research_context,
        "account_currency":pf.account_currency,
        "metrics": metrics_json(&pf.metrics),
        "equity": pf.equity,
        "correlation": pf.correlation,
        "components": comps,
        "symbol": series.symbol
    })
    .to_string()
}

pub(super) fn pseudocode_json(body: &str) -> String {
    let s: Strategy = match serde_json::from_str(body) {
        Ok(s) => s,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    json!({ "pseudocode": render_pseudocode(&s) }).to_string()
}
