use super::*;



impl Default for PipelineInputs {fn default()->Self{Self{count:300,keep:20,seed:42}}}
impl PipelineInputs {
    pub(super) fn parse(value:&serde_json::Value)->Result<Self,String>{
        let input:Self=serde_json::from_value(value.clone()).map_err(|e|format!("Invalid pipeline settings: {e}"))?;
        if !(1..=2000).contains(&input.count){return Err("Pipeline count must be between 1 and 2000".into());}
        if !(1..=200).contains(&input.keep) || input.keep>input.count{return Err("Pipeline keep must be between 1 and 200 and cannot exceed count".into());}
        Ok(input)
    }
}

pub(super) fn pipeline_json(body: &str, state: &State) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let input=match PipelineInputs::parse(&val){Ok(input)=>input,Err(error)=>return json!({"error":error}).to_string()};
    let (creation_guard,existing)=match reserve_web_research_request("web_pipeline",&val,state){Ok(result)=>result,Err(error)=>return json!({"error":error}).to_string()};
    if let Some(id)=existing{return json!({"recovery_required":true,"message":"This request already has a saved pipeline. Inspect Saved research before retrying.","archive":{"started_run_id":id}}).to_string();}
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let series = match find_series(state, &symbol) {
        Some(s) => s,
        None => return json!({ "error": "no data" }).to_string(),
    };
    let quality=match research_data_quality(&series,&val,sqx_data::quality::now_ms()) {Ok(quality)=>quality,Err(error)=>return error.to_string()};
    let mut research_context=json!({"data_quality":quality,"data_gaps_acknowledged":val.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false),"scope":"Exploratory research; candidate selection and data reuse require separate final-test validation."});
    let inst = instrument_for(&series.symbol);
    let pyp = pyp_for(&series.bars);
    let cfg = match config_for_series(&val,&series){Ok(config)=>config,Err(error)=>return json!({"error":error}).to_string()};
    research_context["config"]=json!(cfg);
    research_context["symbol"]=json!(series.symbol);
    research_context["timeframe"]=json!(series.timeframe);
    if let Err(error)=sqx_backtest::validate_backtest_inputs(&series.bars,&inst,&cfg){return json!({"error":error}).to_string();}
    let count=input.count;
    let keep=input.keep;
    let gen=match gen_config_from(&val){Ok(gen)=>gen,Err(error)=>return json!({"error":error}).to_string()};
    if let Err(error)=gen.validate(){return json!({"error":error}).to_string();}
    let mut pipeline=sqx_pipeline::default_pipeline(count,keep);
    pipeline.tasks.push(sqx_pipeline::Task{kind:sqx_pipeline::TaskKind::EvaluateDatabank});
    let request=json!({"research_kind":"cli_pipeline_started","origin":"web_pipeline","attempt_id":format!("{:032x}",rand::random::<u128>()),"web_request":val,"config":cfg,"seed":input.seed,"periods_per_year":pyp});
    let dataset=json!({"symbol":series.symbol,"timeframe":series.timeframe,"instrument":inst,"calendar":series.calendar,"source":series.source,"normalization":series.normalization,"bars":series.bars,"source_context":research_context});
    let started=match retained_engine_identity(state).and_then(|engine|state.archive.save(engine,dataset,json!({"pipeline":pipeline,"generator":gen}),request,json!({"status":"execution_not_recorded"}))){
        Ok(id)=>id,Err(error)=>return json!({"error":format!("Pipeline could not be archived: {error}")}).to_string()
    };
    drop(creation_guard);
    let recovered=match sqx_project::pipeline_archive::recover(&state.archive,&started,true){Ok(result)=>result,Err(error)=>return json!({"error":format!("Pipeline stopped: {error}. Inspect Saved research before retrying."),"archive":{"started_run_id":started}}).to_string()};
    let receipt=json!({"started_run_id":started,"run_id":recovered.completion_id});
    let mut response=render_pipeline_report(&recovered.report,keep,&research_context,||{
        if recovered.report.final_evaluations.len()!=recovered.report.databank.len(){return Err("Final execution evidence does not cover the selected databank".into());}
        recovered.report.final_evaluations.iter().map(|row|{
            if !row.errors.is_empty(){return Err(row.errors.join("; "));}
            let m=&row.metrics;Ok(json!({"name":row.strategy.name,"research_context":research_context,"profit_factor":m.profit_factor,"net_profit":m.net_profit,"trades":row.execution.trades.len(),"dd_pct":m.max_drawdown_pct,"strategy":row.strategy,"source_run_id":receipt["run_id"],"source_started_run_id":started,"source_candidate_index":row.candidate_index}))
        }).collect()
    });
    if response.get("error").is_none(){databank_push(state,response["results"].as_array().expect("computed pipeline rows"));}
    response["archive"]=receipt;response.to_string()
}

pub(super) fn monte_carlo_samples_json(report:&sqx_robustness::MonteCarloReport)->Vec<serde_json::Value> {
    report.samples.iter().map(|sample|json!({"run_index":sample.run_index,"included_trades":sample.included_trades,"net_profit":sample.net_profit,"max_drawdown":sample.max_drawdown})).collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compute_pipeline_report(series:&SymbolSeries,inst:&Instrument,cfg:&BacktestConfig,pyp:f64,gen:&GeneratorConfig,count:usize,keep:usize,seed:u64,research_context:&serde_json::Value)->serde_json::Value {
    let pipeline = sqx_pipeline::default_pipeline(count, keep);
    let report = sqx_pipeline::run(
        &pipeline,
        &series.bars,
        &inst,
        &cfg,
        pyp,
        &gen,
        seed,
    );
    render_pipeline_report(&report,keep,research_context,||{
    report
        .databank
        .iter()
        .map(|s| {
            let r = backtest(s, &series.bars, &inst, &cfg);
            if !r.errors.is_empty(){return Err(format!("{}: {}",s.name,r.errors.join("; ")));}
            let m = compute_metrics(&r, series.bars.len(), pyp);
            Ok(json!({
                "name": s.name,"research_context":research_context,
                "profit_factor": m.profit_factor,
                "net_profit": m.net_profit,
                "trades": r.trades.len(),
                "dd_pct": m.max_drawdown_pct,
                "strategy": s
            }))
        })
        .collect()
    })
}

pub(super) fn render_pipeline_report(report:&sqx_pipeline::PipelineReport,keep:usize,research_context:&serde_json::Value,rows:impl FnOnce()->Result<Vec<serde_json::Value>,String>)->serde_json::Value{
    let retest_reports:Vec<_>=report.retests.iter().map(|row|json!({"step":row.step,"strategy":row.strategy,"requested_runs":row.requested_runs,"seed":row.seed,"skip_probability":0.1,"minimum_positive_pct":row.minimum_positive_pct,"errors":row.errors,"selected":row.selected,"report":row.report.as_ref().map(|mc|json!({"samples":monte_carlo_samples_json(mc),"runs":mc.runs,"net_p5":mc.net_profit_5pct,"net_p50":mc.net_profit_50pct,"net_p95":mc.net_profit_95pct,"worst_net":mc.worst_net_profit,"best_net":mc.best_net_profit,"losing_pct":mc.losing_runs_pct,"positive_pct":mc.positive_runs_pct,"flat_pct":mc.flat_runs_pct,"max_dd_95":mc.max_drawdown_95pct,"errors":mc.errors}))})).collect();
    let build_reports:Vec<_>=report.builds.iter().map(|row|json!({"step":row.step,"candidate_index":row.candidate_index,"strategy":row.evaluation.strategy,"metrics":metrics_json(&row.evaluation.metrics),"errors":row.evaluation.errors,"selected":row.selected,"selection":{"fitness":"profit_factor","min_trades":5,"keep":keep}})).collect();
    let optimization_reports:Vec<_>=report.optimizations.iter().map(|evaluation|json!({"original":evaluation.original,"family":evaluation.family,"walk_forward":evaluation.report,"scope":"Seeded explicit indicator-parameter and SL/PT distance optimization; exploratory because original discovery reused this dataset"})).collect();
    if !report.errors.is_empty(){return json!({"error":report.errors.join("; "),"log":report.log,"retests":retest_reports,"builds":build_reports,"optimizations":optimization_reports});}
    let rows=rows();
    let rows=match rows {Ok(rows)=>rows,Err(error)=>return json!({"error":error,"log":report.log,"retests":retest_reports,"builds":build_reports,"optimizations":optimization_reports})};

    json!({"research_context":research_context,"retests":retest_reports,"builds":build_reports,"optimizations":optimization_reports, "log": report.log, "databank": rows.len(),"results":rows })
}


impl Default for OptimizationInputs {
    fn default()->Self{Self{kind:"simple".into(),count:200,seed:42,windows:5,oos:0.3,min_is_trades:10,min_oos_trades:10}}
}
impl OptimizationInputs {
    pub(super) fn parse(value:&serde_json::Value)->Result<Self,String>{
        let input:Self=serde_json::from_value(value.clone()).map_err(|e|format!("Invalid optimization settings: {e}"))?;
        if !["simple","walk-forward","wf-matrix"].contains(&input.kind.as_str()){return Err("Unknown optimization kind".into());}
        let max=if input.kind=="simple"{2000}else{200};
        if !(1..=max).contains(&input.count){return Err(format!("count must be between 1 and {max} for {}",input.kind));}
        if !(2..=12).contains(&input.windows){return Err("windows must be between 2 and 12".into());}
        if !input.oos.is_finite() || !(0.05..=0.5).contains(&input.oos){return Err("oos must be between 0.05 and 0.5".into());}
        if input.min_is_trades==0 || input.min_oos_trades==0{return Err("Minimum trade counts must be positive".into());}
        Ok(input)
    }
}

pub(super) fn optimize_json(body: &str, state: &State) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let input=match OptimizationInputs::parse(&val){Ok(input)=>input,Err(error)=>return json!({"error":error}).to_string()};
    let kind=&input.kind;
    let (creation_guard,existing)=match reserve_web_research_request("web_optimization",&val,state){Ok(result)=>result,Err(error)=>return json!({"error":error}).to_string()};
    if let Some(id)=existing{return json!({"recovery_required":true,"message":"This request already has a saved optimization study. Inspect Saved research before retrying.","archive":{"started_run_id":id}}).to_string();}
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let series = match find_series(state, &symbol) {
        Some(s) => s,
        None => return json!({ "error": "no data" }).to_string(),
    };
    let quality=match research_data_quality(&series,&val,sqx_data::quality::now_ms()) {Ok(quality)=>quality,Err(error)=>return error.to_string()};
    let research_context=json!({"data_quality":quality,"data_gaps_acknowledged":val.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false),"scope":"Exploratory research; candidate selection and data reuse require separate final-test validation."});
    let inst = instrument_for(&series.symbol);
    let pyp = pyp_for(&series.bars);
    let cfg = match config_for_series(&val,&series){Ok(config)=>config,Err(error)=>return json!({"error":error}).to_string()};
    if let Err(error)=sqx_backtest::validate_backtest_inputs(&series.bars,&inst,&cfg){return json!({"error":error}).to_string();}
    let count=input.count;
    let seed=input.seed;
    let gen = match gen_config_from(&val){Ok(gen)=>gen,Err(error)=>return json!({"error":error}).to_string()};
    if let Err(error)=gen.validate(){return json!({"error":error}).to_string();}
    let criteria=sqx_optimizer::WalkForwardCriteria{
        min_is_trades:input.min_is_trades,
        min_oos_trades_per_window:input.min_oos_trades,
    };
    let task=if kind=="simple" {
        sqx_pipeline::TaskKind::Generate{count,min_trades:5}
    }else{
        let cells=if kind=="wf-matrix"{[3usize,4,5,6].into_iter().flat_map(|w|[0.2,0.3,0.4].into_iter().map(move |oos|(w,oos))).collect::<Vec<_>>()}else{vec![(input.windows,input.oos)]};
        sqx_pipeline::TaskKind::WalkForwardStudy{studies:cells.into_iter().map(|(windows,oos_fraction)|sqx_pipeline::WalkForwardSpec{windows,candidates:count,oos_fraction,criteria:criteria.clone()}).collect()}
    };
    let pipeline=sqx_pipeline::Pipeline{name:"Dashboard optimization study".into(),tasks:vec![sqx_pipeline::Task{kind:task}]};
    let request=json!({"research_kind":"cli_pipeline_started","origin":"web_optimization","attempt_id":format!("{:032x}",rand::random::<u128>()),"web_request":val,"config":cfg,"seed":seed,"periods_per_year":pyp});
    let dataset=json!({"symbol":series.symbol,"timeframe":series.timeframe,"instrument":inst,"calendar":series.calendar,"source":series.source,"normalization":series.normalization,"bars":series.bars,"source_context":research_context});
    let started=match retained_engine_identity(state).and_then(|engine|state.archive.save(engine,dataset,json!({"pipeline":pipeline,"generator":gen}),request,json!({"status":"execution_not_recorded"}))){
        Ok(id)=>id,Err(error)=>return json!({"error":format!("Optimization could not be archived: {error}")}).to_string()
    };
    drop(creation_guard);
    let recovered=match sqx_project::pipeline_archive::recover(&state.archive,&started,true){Ok(result)=>result,Err(error)=>return json!({"error":format!("Optimization stopped: {error}. Inspect Saved research before retrying."),"archive":{"started_run_id":started}}).to_string()};
    let receipt=json!({"started_run_id":started,"run_id":recovered.completion_id});
    let report=recovered.report;
    if !report.errors.is_empty(){return json!({"error":report.errors.join("; "),"research_context":research_context,"archive":receipt}).to_string();}
    match kind.as_str() {
        "walk-forward"=>{
            let mut response=json!(report.walk_forward_studies[0].report);
            response["kind"]=json!(kind);response["research_context"]=research_context;response["archive"]=receipt;response.to_string()
        },
        "wf-matrix"=>{
            let rows:Vec<_>=report.walk_forward_studies.iter().map(|cell|{let r=&cell.report;json!({
                "windows":cell.specification.windows,"oos":cell.specification.oos_fraction,
                "net":r.oos_net_profit,"pf":r.oos_profit_factor,"trades":r.oos_trades,"dd_pct":r.oos_max_dd_pct,
                "evidence_sufficient":r.evidence_sufficient,"candidates_attempted":r.candidates_attempted,"errors":r.errors
            })}).collect();
            json!({"research_context":research_context,"kind":kind,"seed":seed,"candidates_per_window":count,"rows":rows,"archive":receipt}).to_string()
        },
        _=>{
            let rows:Vec<_>=report.databank.iter().take(20).filter_map(|strategy|report.builds.iter().find(|row|row.evaluation.strategy==*strategy).map(|row|{
                let m=&row.evaluation.metrics;json!({"name":strategy.name,"research_context":research_context,"profit_factor":m.profit_factor,"net_profit":m.net_profit,"trades":m.number_of_trades,"dd_pct":m.max_drawdown_pct,"strategy":strategy})
            })).collect();
            databank_push(state,&rows);
            json!({"research_context":research_context,"kind":kind,"results":rows,"archive":receipt}).to_string()
        }
    }
}
