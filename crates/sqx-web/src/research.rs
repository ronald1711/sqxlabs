use super::*;

pub(super) fn bars_fingerprint(bars: &[Bar]) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for b in bars {
        for word in [b.time as u64, b.open.to_bits(), b.high.to_bits(), b.low.to_bits(), b.close.to_bits(), b.volume.to_bits()] {
            for byte in word.to_le_bytes() {
                hash ^= byte as u64;
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
    }
    format!("fnv1a64:{hash:016x}")
}



pub(super) fn engine_identity() -> Result<String, String> {
    static ID: std::sync::OnceLock<Result<String,String>> = std::sync::OnceLock::new();
    ID.get_or_init(sqx_project::archive::current_engine_identity).clone()
}

pub(super) fn retained_engine_identity(state:&State)->Result<String,String>{
    let expected=engine_identity()?;
    let bytes=std::fs::read(std::env::current_exe().map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    state.archive.retain_engine(&bytes,&expected)
}

pub(super) fn archived_backtest_json(body: &str, state: &State) -> String {
    let execute = || -> Result<serde_json::Value,String> {
        let value: serde_json::Value=serde_json::from_str(body).map_err(|e|e.to_string())?;
        let strategy: Strategy=serde_json::from_value(value.clone()).map_err(|e|e.to_string())?;
        let symbol=value.get("symbol").and_then(|v|v.as_str()).unwrap_or("");
        let series=find_series(state,symbol).ok_or("no data")?;
        let instrument=instrument_for(&series.symbol);
        let mut request=serde_json::to_value(&strategy).map_err(|e|e.to_string())?;
        request["symbol"]=json!(series.symbol);
        request["_resolved_config"]=json!(config_for_series(&value,&series)?);
        request["_data_as_of_ms"]=json!(sqx_data::quality::now_ms());
        request["allow_data_gaps"]=json!(value.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false));
        request["compare_paths"]=json!(value.get("compare_paths").and_then(|v|v.as_bool()).unwrap_or(false));
        let mut report:serde_json::Value=serde_json::from_str(&backtest_series_json(&request.to_string(),&series,&instrument)).map_err(|e|e.to_string())?;
        if report.get("error").is_some(){return Ok(report);}
        let dataset=json!(ArchivedDataset{symbol:series.symbol,timeframe:series.timeframe,instrument,calendar:series.calendar,source:series.source,normalization:series.normalization,bars:series.bars});
        let engine=retained_engine_identity(state)?;
        let id=state.archive.save(engine.clone(),dataset,json!(strategy),request,report.clone())?;
        let stored=state.archive.load(&id)?;
        report["archive"]=json!({"run_id":id,"dataset_id":stored.run.dataset_id,"strategy_id":stored.run.strategy_id,"engine_id":engine});
        Ok(report)
    };
    execute().unwrap_or_else(|e|json!({"error":format!("Research run could not be recorded: {e}")})).to_string()
}

pub(super) fn pipeline_action_json(action:&str,body:&str,state:&State)->String {
    let result=(||->Result<serde_json::Value,String>{
        let value:serde_json::Value=serde_json::from_str(body).map_err(|e|e.to_string())?;
        if action=="restore"{return sqx_project::pipeline_archive::import(&state.archive,value);}
        let id=value["run_id"].as_str().ok_or("missing pipeline start ID")?;
        match action {
            "status"=>{
                let mut status=sqx_project::pipeline_archive::summary(&state.archive,id)?;
                status["engine_matches"]=json!(status["engine_id"]==engine_identity()?);Ok(status)
            },
            "search_candidate"=>{
                let index=value["candidate"].as_str().and_then(|index|index.parse::<usize>().ok())
                    .ok_or("Valid candidate index required")?;
                sqx_project::pipeline_archive::search_candidate(&state.archive,id,index)
            },
            "search_assessments"=>sqx_project::pipeline_archive::search_assessments(&state.archive,id),
            "backup"=>sqx_project::pipeline_archive::export(&state.archive,id),
            "replay"=>{
                let recovered=sqx_project::pipeline_archive::recover(&state.archive,id,value["resume"]==true)?;
                Ok(json!({"started_run_id":id,"completion_id":recovered.completion_id,"matches":true,
                    "replayed_events":recovered.replayed,"appended_events":recovered.appended,
                    "execution_valid":recovered.report.errors.is_empty(),"errors":recovered.report.errors,
                    "scope":"Exact-engine replay; not independent validation or untouched holdout evidence."}))
            },
            _=>Err("unknown pipeline action".into()),
        }
    })();
    match result{Ok(value)=>value.to_string(),Err(error)=>json!({"error":error}).to_string()}
}

pub(super) fn research_list_json(state:&State)->String{
    let list=||->Result<Vec<serde_json::Value>,String>{
        state.archive.list()?.iter().map(|id|{
            let bundle=state.archive.load(id)?;
            let kind=bundle.run.request.get("research_kind").and_then(|v|v.as_str()).unwrap_or("backtest");
            let pipeline=matches!(kind,"cli_pipeline_started"|"cli_pipeline_event"|"cli_pipeline");
            let tasks=bundle.strategy["pipeline"]["tasks"].as_array();
            let workflow_kind=if pipeline {
                match tasks.filter(|tasks|tasks.len()==1).and_then(|tasks|tasks.first()).map(|task|&task["kind"]) {
                    Some(task) if task.get("Portfolio").is_some() || task.get("PortfolioCombination").is_some()=>"portfolio",
                    Some(task) if task.get("Backtest").is_some()=>"backtest",
                    Some(task) if task.get("Generate").is_some()=>"generation",
                    Some(task) if task.get("DiscoverWalkForward").is_some() || task.get("WalkForwardStudy").is_some()=>"walk_forward",
                    Some(task) if task.get("Sensitivity").is_some_and(|s|s["scenarios"].as_array().is_some_and(|rows|rows.is_empty()))=>"monte_carlo",
                    Some(task) if task.get("Robustness").is_some() || task.get("Sensitivity").is_some()=>"robustness",
                    _=>"pipeline",
                }
            }else{""};
            let name=if pipeline{json!(bundle.strategy["pipeline"]["name"].as_str().filter(|s|!s.trim().is_empty()).unwrap_or("CLI pipeline"))}else{bundle.strategy["name"].clone()};
            let symbol=bundle.dataset.get("symbol").filter(|v|v.is_string()).cloned()
                .unwrap_or_else(||bundle.dataset["instrument"]["name"].clone());
            Ok(json!({"run_id":id,"name":name,"workflow_kind":workflow_kind,"symbol":symbol,"started_run_id":bundle.run.request["started_run_id"],"dataset_id":bundle.run.dataset_id,"engine_id":bundle.run.engine_id,"metrics":bundle.run.result["metrics"],"kind":bundle.run.request.get("research_kind").and_then(|v|v.as_str()).unwrap_or("backtest")}))
        }).collect()
    };
    match list(){Ok(runs)=>json!({"runs":runs}).to_string(),Err(e)=>json!({"error":e}).to_string()}
}

pub(super) fn evolution_json(action:&str,body:&str,state:&State)->String {
    let execute=||->Result<serde_json::Value,String>{
        let jobs=sqx_project::evolution::EvolutionJobs::new(state.archive.root());
        let value:serde_json::Value=serde_json::from_str(body).map_err(|e|e.to_string())?;
        match action {
            "start"=>{
                #[derive(serde::Deserialize)]
                struct Input {request_key:String,seed:u64,ga:sqx_optimizer::GeneticConfig}
                let input:Input=serde_json::from_value(value.clone()).map_err(|e|format!("Invalid evolution settings: {e}"))?;
                let symbol=value["symbol"].as_str().unwrap_or("");let series=find_series(state,symbol).ok_or("no data")?;
                let quality=research_data_quality(&series,&value,sqx_data::quality::now_ms()).map_err(|e|e.to_string())?;
                let config=config_for_series(&value,&series)?;let generator=gen_config_from(&value)?;let instrument=instrument_for(&series.symbol);
                let initial=sqx_optimizer::EvolutionState::new(input.seed,&generator,&input.ga,sqx_optimizer::Fitness::ProfitFactor,&series.bars,&instrument,&config,pyp_for(&series.bars))?;
                let context=json!({"source":"web","seed":input.seed,"timeframe":series.timeframe,"calendar":series.calendar,"data_source":series.source,"data_quality":quality,"allow_data_gaps":value.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false)});
                let id=jobs.create_with_normalization(&retained_engine_identity(state)?,&input.request_key,&initial,context,series.normalization.clone())?;
                Ok(json!({"status":jobs.status(&id)?,"data_quality":quality,"interpretation":"Frozen exploratory search over all supplied data; not an untouched final test."}))
            },
            "advance"=>{
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {job_id:String,expected_sequence:usize}
                let input:Input=serde_json::from_value(value).map_err(|e|e.to_string())?;
                let record=jobs.advance(&input.job_id,&engine_identity()?,input.expected_sequence)?;
                Ok(json!({"status":record.committed_status()?,"metadata":jobs.metadata(&input.job_id)?,"generation":record.generation,"evaluations":record.evaluations,"ranked":record.ranked}))
            },
            "replay"=>{
                let id=value["job_id"].as_str().ok_or("job_id required")?;
                let backup=jobs.backup(id)?;
                let evaluations=backup.verify_replay(&engine_identity()?)?;
                Ok(json!({"job_id":id,"checkpoint_id":backup.generations.last().map(|v|&v.0),"generations":backup.generations.len(),"evaluations":evaluations,"interpretation":"Exact replay of this saved checkpoint; not independent strategy validation or verification of source provenance."}))
            },
            "restore"=>{
                let backup:sqx_project::evolution::EvolutionBackup=serde_json::from_value(value).map_err(|e|e.to_string())?;
                let id=jobs.restore(&backup)?;
                Ok(json!({"status":jobs.status(&id)?,"metadata":jobs.metadata(&id)?,"interpretation":"Archive integrity checked; research correctness and origin are not independently verified."}))
            },
            "backup"=>{
                let id=value["job_id"].as_str().ok_or("job_id required")?;
                serde_json::to_value(jobs.backup(id)?).map_err(|e|e.to_string())
            },
            "status"=>{
                let id=value["job_id"].as_str().ok_or("job_id required")?;
                let (status,latest)=jobs.snapshot(id)?;
                Ok(json!({"status":status,"metadata":jobs.metadata(id)?,"engine_retention":jobs.engine_retention(id)?,"latest":latest.map(|record|json!({"generation":record.generation,"evaluations":record.evaluations,"ranked":record.ranked}))}))
            },
            "list"=>{
                let engine=engine_identity()?;let mut rows=Vec::new();for id in jobs.list()?{let metadata=jobs.metadata(&id)?;let compatible=metadata["engine_id"].as_str()==Some(engine.as_str());rows.push(json!({"status":jobs.status(&id)?,"metadata":metadata,"compatible_engine":compatible}));}Ok(json!({"jobs":rows}))
            },
            _=>Err("Unknown evolution action".into()),
        }
    };
    execute().unwrap_or_else(|error|json!({"error":error})).to_string()
}



pub(super) fn comparison_import_json(body:&str,state:&State)->String {
    let result=serde_json::from_str::<ComparisonImportRequest>(body).map_err(|e|e.to_string()).and_then(|request|sqx_project::reconciliation::save_comparison(&state.archive,&request.run_id,&request.source_json,&request.tolerances));
    match result {Ok(id)=>json!({"comparison_id":id,"deployment_ready":false}).to_string(),Err(e)=>json!({"error":e}).to_string()}
}
pub(super) fn comparison_read_json(id:&str,state:&State)->String {
    match sqx_project::reconciliation::load_comparison(&state.archive,id){Ok(record)=>json!(ComparisonBackup{comparison_id:id.into(),record}).to_string(),Err(e)=>json!({"error":e}).to_string()}
}
pub(super) fn comparison_restore_json(body:&str,state:&State)->String {
    let result=serde_json::from_str::<ComparisonBackup>(body).map_err(|e|e.to_string()).and_then(|backup|sqx_project::reconciliation::restore_comparison(&state.archive,&backup.comparison_id,&backup.record));
    match result {Ok(id)=>json!({"comparison_id":id,"deployment_ready":false}).to_string(),Err(e)=>json!({"error":e}).to_string()}
}
pub(super) fn comparison_list_json(state:&State)->String {
    let list=||->Result<Vec<serde_json::Value>,String>{
        sqx_project::reconciliation::list_comparisons(&state.archive)?.into_iter().map(|id|{
            let record=sqx_project::reconciliation::load_comparison(&state.archive,&id)?;
            let report=&record.result.comparison.report;
            let source:sqx_project::reconciliation::PaperImport=serde_json::from_str(&record.source_json).map_err(|e|e.to_string())?;
            Ok(json!({"comparison_id":id,"run_id":record.result.run_id,"source_id":record.source_id,"source_label":source.source_label,"differing_pairs":report.comparisons.iter().filter(|pair|!pair.differences.is_empty()).count(),"matches_within_tolerance":report.matches_within_tolerance,"matched_pairs":report.comparisons.len(),"missing_trades":report.missing_expected_ids.len(),"unexpected_trades":report.unexpected_tickets.len(),"end_of_data_liquidations":record.result.end_of_data_trade_ids.len(),"deployment_ready":false}))
        }).collect()
    };
    match list(){Ok(rows)=>json!({"comparisons":rows,"interpretation":"Closed-trade correspondence only; source declarations are not authenticated and matching is not deployment approval."}).to_string(),Err(e)=>json!({"error":e}).to_string()}
}

pub(super) fn research_replay_json(body:&str,state:&State)->String{
    let replay=||->Result<serde_json::Value,String>{
        let value:serde_json::Value=serde_json::from_str(body).map_err(|e|e.to_string())?;
        let id=value.get("run_id").and_then(|v|v.as_str()).ok_or("missing run_id")?;
        let bundle=state.archive.load(id)?;
        if bundle.run.engine_id!=engine_identity()?{return Err("The engine executable differs from the recorded run. Use the matching build; the original report remains available.".into());}
        if matches!(bundle.run.request["research_kind"].as_str(),Some("mcp_generation"|"mcp_generation_started"|"mcp_generation_trial"|"mcp_generation_trial_started")) {
            return Err("MCP generation records are available for inspection; dashboard replay and restart are not implemented for these records.".into());
        }
        if matches!(bundle.run.request["research_kind"].as_str(),Some("cli_pipeline_started"|"cli_pipeline_event"|"cli_pipeline")) {
            return Err("Pipeline recovery requires the complete ordered archive and the original CLI executable. Use pipeline-history or replay-pipeline with the start record ID; this dashboard action cannot replay a single pipeline record.".into());
        }
        if matches!(bundle.run.request["research_kind"].as_str(),Some("cli_backtest"|"cli_backtest_started")) {return Err("CLI backtest records contain full inputs and execution evidence; dashboard replay is not implemented for this record type.".into());}
        if matches!(bundle.run.request["research_kind"].as_str(),Some("assistant_trial"|"assistant_trial_started")) {
            return sqx_project::assistant_trials::execute(&state.archive,id,&engine_identity()?,value["resume"]==true);
        }
        if bundle.run.request["research_kind"]=="assistant_candidates" {
            return Err("AI candidate summaries are archived for inspection and backup; deterministic replay is not implemented for this record type.".into());
        }
        let data:ArchivedDataset=serde_json::from_value(bundle.dataset).map_err(|e|e.to_string())?;
        let series=SymbolSeries{symbol:data.symbol,timeframe:data.timeframe,calendar:data.calendar,source:data.source,normalization:data.normalization,bars:data.bars};
        let normalization=normalization_status(&series);
        if normalization["status"]=="invalid" {return Err(normalization["error"].as_str().unwrap_or("Invalid normalization evidence").into());}
        let actual:serde_json::Value=if bundle.run.request["research_kind"]=="pipeline" {
            let request=&bundle.run.request;
            let config:BacktestConfig=serde_json::from_value(request["config"].clone()).map_err(|e|e.to_string())?;
            let generator:GeneratorConfig=serde_json::from_value(request["generator"].clone()).map_err(|e|e.to_string())?;
            let count=request["count"].as_u64().filter(|n|*n<=2000).ok_or("invalid archived count")? as usize;
            let keep=request["keep"].as_u64().filter(|n|*n<=200).ok_or("invalid archived keep")? as usize;
            let pyp=request["periods_per_year"].as_f64().ok_or("invalid annualization")?;
            let seed=request["seed"].as_u64().ok_or("invalid archived pipeline seed")?;
            compute_pipeline_report(&series,&data.instrument,&config,pyp,&generator,count,keep,seed,&request["research_context"])
        }else if bundle.run.request["research_kind"]=="robustness" {
            let spec:RobustnessSpec=serde_json::from_value(bundle.run.request["spec"].clone()).map_err(|e|e.to_string())?;
            let strategy:Strategy=serde_json::from_value(bundle.strategy).map_err(|e|e.to_string())?;
            compute_robustness_report(&strategy,&series,&data.instrument,&spec)
        }else{serde_json::from_str(&backtest_series_json(&bundle.run.request.to_string(),&series,&data.instrument)).map_err(|e|e.to_string())?};
        Ok(json!({"run_id":id,"matches":actual==bundle.run.result,"recorded":bundle.run.result,"replayed":actual}))
    };
    replay().unwrap_or_else(|e|json!({"error":e})).to_string()
}
