use super::*;

fn research_state() -> State {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut store = DataStore::new();
    store.add("EURUSD", Timeframe::M1, sqx_data::synthetic_bars("EURUSD", 200));
    State { assistant_gate: std::sync::Mutex::new(()), archive: sqx_project::archive::Archive::new(std::env::temp_dir().join(format!("sqx-web-research-{}-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed)))), store: RwLock::new(store), databank: RwLock::new(Vec::new()), questdb: None, external_host: None }
}

const LOOP:std::net::IpAddr=std::net::IpAddr::V4(std::net::Ipv4Addr::new(127,0,0,1));
const REMOTE:std::net::IpAddr=std::net::IpAddr::V4(std::net::Ipv4Addr::new(192,0,2,1));
const CGNAT:std::net::IpAddr=std::net::IpAddr::V4(std::net::Ipv4Addr::new(100,64,0,1));
fn gate(host:&str,origin:Option<&str>,peer:std::net::IpAddr,port:u16,ext:Option<&str>)->Option<&'static str>{
    gate_decision(host,origin,None,peer,port,ext)
}

#[test]
fn default_accepts_only_loopback_hosts(){
    assert_eq!(gate("localhost:8080",None,LOOP,8080,None),None);
    assert_eq!(gate("127.0.0.1:8080",None,LOOP,8080,None),None);
    assert_eq!(gate("attacker.example:8080",None,LOOP,8080,None),Some("Unrecognized local Host"));
}

#[test]
fn external_host_accepts_exact_match_only(){
    let ext=Some("dashboard.tailnet.ts.net");
    // Exact host, bare and with the local port.
    assert_eq!(gate("dashboard.tailnet.ts.net:8080",None,LOOP,8080,ext),None);
    assert_eq!(gate("dashboard.tailnet.ts.net",None,LOOP,8080,ext),None);
    // Host matching is case-insensitive.
    assert_eq!(gate("Dashboard.Tailnet.ts.net:8080",None,LOOP,8080,ext),None);
    // Any other host is rejected, including prefix/suffix lookalikes.
    assert_eq!(gate("attacker.example:8080",None,LOOP,8080,ext),Some("Unrecognized local Host"));
    assert_eq!(gate("dashboard.tailnet.ts.net.evil.example:8080",None,LOOP,8080,ext),Some("Unrecognized local Host"));
    assert_eq!(gate("evil-dashboard.tailnet.ts.net:8080",None,LOOP,8080,ext),Some("Unrecognized local Host"));
    // Without the flag the same host is still rejected (default unchanged).
    assert_eq!(gate("dashboard.tailnet.ts.net:8080",None,LOOP,8080,None),Some("Unrecognized local Host"));
}

#[test]
fn non_loopback_source_is_always_rejected(){
    for ext in [None,Some("dashboard.tailnet.ts.net")] {
        assert_eq!(gate("localhost:8080",None,REMOTE,8080,ext),Some("Remote connections are not allowed"));
        // CGNAT (100.64.0.0/10) is not authorization: still not loopback.
        assert_eq!(gate("localhost:8080",None,CGNAT,8080,ext),Some("Remote connections are not allowed"));
        assert_eq!(gate("dashboard.tailnet.ts.net:8080",None,REMOTE,8080,ext),Some("Remote connections are not allowed"));
    }
}

#[test]
fn cross_origin_requests_are_rejected(){
    let ext=Some("dashboard.tailnet.ts.net");
    // Same-origin over http or https is accepted for the served host.
    assert_eq!(gate_decision("dashboard.tailnet.ts.net",Some("https://dashboard.tailnet.ts.net"),None,LOOP,8080,ext),None);
    assert_eq!(gate_decision("localhost:8080",Some("http://localhost:8080"),None,LOOP,8080,ext),None);
    // A foreign origin is rejected.
    assert_eq!(gate_decision("dashboard.tailnet.ts.net",Some("https://attacker.example"),None,LOOP,8080,ext),Some("Cross-origin requests are not allowed"));
    // sec-fetch-site: cross-site is rejected even without an Origin.
    assert_eq!(gate_decision("dashboard.tailnet.ts.net",None,Some("cross-site"),LOOP,8080,ext),Some("Cross-origin requests are not allowed"));
}

#[test]
fn mcp_generation_records_do_not_offer_dashboard_replay(){
    let state=research_state();
    for kind in ["mcp_generation","mcp_generation_started","mcp_generation_trial","mcp_generation_trial_started"] {
        let id=state.archive.save(engine_identity().unwrap(),json!({}),json!({}),json!({"research_kind":kind}),json!({})).unwrap();
        let response:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":id}).to_string(),&state)).unwrap();
        assert!(response["error"].as_str().unwrap().contains("dashboard replay and restart are not implemented"),"{response}");
    }
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn dashboard_pipeline_restores_and_recovers_without_live_data(){
    let state=research_state();
    let bars=vec![Bar::new(0,1.1,1.1,1.1,1.1,1.0),Bar::new(60000,1.1,1.1,1.1,1.1,1.0)];
    let pipeline=sqx_pipeline::Pipeline{name:"dashboard recovery".into(),tasks:vec![sqx_pipeline::Task{kind:sqx_pipeline::TaskKind::Build{count:2,keep:1}}]};
    let id=state.archive.save(engine_identity().unwrap(),json!({"bars":bars,"instrument":Instrument::fx("EURUSD"),"timeframe":"M1"}),
        json!({"pipeline":pipeline,"generator":sqx_optimizer::GeneratorConfig::default()}),
        json!({"research_kind":"cli_pipeline_started","config":BacktestConfig::default(),"seed":42,"periods_per_year":525600.0}),json!({"status":"execution_not_recorded"})).unwrap();
    let request=json!({"run_id":id}).to_string();
    let status:serde_json::Value=serde_json::from_str(&pipeline_action_json("status",&request,&state)).unwrap();
    assert_eq!(status["status"],"incomplete");assert_eq!(status["engine_matches"],true);
    let denied:serde_json::Value=serde_json::from_str(&pipeline_action_json("replay",&request,&state)).unwrap();assert!(denied["error"].as_str().unwrap().contains("incomplete"));
    let backup=pipeline_action_json("backup",&request,&state);
    std::fs::remove_dir_all(state.archive.root()).unwrap();
    let target=research_state();target.store.write().unwrap().series.clear();
    let restored:serde_json::Value=serde_json::from_str(&pipeline_action_json("restore",&backup,&target)).unwrap();assert_eq!(restored["started_run_id"],id);
    let resumed:serde_json::Value=serde_json::from_str(&pipeline_action_json("replay",&json!({"run_id":id,"resume":true}).to_string(),&target)).unwrap();
    assert_eq!(resumed["matches"],true,"{resumed}");assert_eq!(resumed["execution_valid"],true);assert!(resumed["appended_events"].as_u64().unwrap()>0);
    let again:serde_json::Value=serde_json::from_str(&pipeline_action_json("replay",&request,&target)).unwrap();assert_eq!(again["appended_events"],0);assert_eq!(again["completion_id"],resumed["completion_id"]);
    let root=target.archive.load(&id).unwrap();
    let wrong=target.archive.save("f".repeat(64),root.dataset,root.strategy,root.run.request,root.run.result).unwrap();
    let wrong_request=json!({"run_id":wrong,"resume":true}).to_string();
    let mismatch:serde_json::Value=serde_json::from_str(&pipeline_action_json("status",&wrong_request,&target)).unwrap();assert_eq!(mismatch["engine_matches"],false);
    let before=target.archive.list().unwrap();
    let rejected:serde_json::Value=serde_json::from_str(&pipeline_action_json("replay",&wrong_request,&target)).unwrap();assert!(rejected["error"].as_str().unwrap().contains("engine executable differs"));assert_eq!(target.archive.list().unwrap(),before);
    std::fs::remove_dir_all(target.archive.root()).unwrap();
}

#[test]
fn cli_pipeline_records_are_labeled_and_cannot_replay_as_single_backtests(){
    let state=research_state();
    for kind in ["cli_pipeline_started","cli_pipeline_event","cli_pipeline"] {
        let id=state.archive.save(engine_identity().unwrap(),json!({"instrument":{"name":"EURUSD"}}),json!({"pipeline":{}}),json!({"research_kind":kind}),json!({})).unwrap();
        let response:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":id}).to_string(),&state)).unwrap();
        assert!(response["error"].as_str().unwrap().contains("complete ordered archive"),"{response}");
    }
    let listed:serde_json::Value=serde_json::from_str(&research_list_json(&state)).unwrap();
    assert_eq!(listed["runs"].as_array().unwrap().len(),3);
    for run in listed["runs"].as_array().unwrap(){assert_eq!(run["name"],"CLI pipeline");assert_eq!(run["symbol"],"EURUSD");}
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn assistant_candidate_archive_survives_restore_without_live_data(){
    let state=research_state();
    let series=state.store.read().unwrap().series[0].clone();
    let cfg=sqx_assistant::LlmConfig{base_url:"http://127.0.0.1:1".into(),model:"fixture".into(),api_key:"never-archive-this-key".into(),max_rounds:1};
    let mut assistant=sqx_assistant::Assistant::new(cfg,&series.symbol,series.bars.clone(),instrument_for(&series.symbol),pyp_for(&series.bars))
        .with_trial_archive(state.archive.clone(),engine_identity().unwrap(),json!({"fixture":true}));
    assistant.dispatch("generate",&json!({"count":8}));
    assert_eq!(assistant.candidate_evaluations().len(),8);
    assistant.dispatch("details",&json!({"index":0}));
    let listed:serde_json::Value=serde_json::from_str(&research_list_json(&state)).unwrap();
    assert_eq!(listed["runs"].as_array().unwrap().len(),18);
    for run in listed["runs"].as_array().unwrap() {
        assert!(matches!(run["kind"].as_str(),Some("assistant_trial"|"assistant_trial_started")));
        let resume=run["kind"]=="assistant_trial_started";
        let replay:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":run["run_id"],"resume":resume}).to_string(),&state)).unwrap();
        assert_eq!(replay[if resume {"resumed"}else{"matches"}],true,"{replay}");
    }
    for completed in [true,false] {
        let archive=archive_assistant_candidates(&state,&series,assistant.research_context(),json!({"fixture":true}),assistant.candidate_evaluations(),assistant.detail_evaluations(),assistant.trial_executions(),completed).unwrap();
        let id=archive["run_id"].as_str().unwrap();
        let bundle=state.archive.load(id).unwrap();
        assert_eq!(bundle.run.result["candidate_evaluations"],json!(assistant.candidate_evaluations()));
        assert_eq!(bundle.run.result["detail_evaluations"],json!(assistant.detail_evaluations()));
        assert_eq!(bundle.run.result["detail_evaluations"].as_array().unwrap().len(),1);
        assert_eq!(bundle.run.result["trial_executions"],json!(assistant.trial_executions()));
        assert_eq!(bundle.run.result["trial_executions"].as_array().unwrap().len(),9);
        assert_eq!(bundle.run.result["session_completed"],completed);
        let bytes=serde_json::to_vec(&bundle).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("never-archive-this-key"));
        let restored=research_state();restored.archive.restore(&serde_json::from_slice(&bytes).unwrap()).unwrap();
        restored.store.write().unwrap().series.clear();
        let reloaded=sqx_project::archive::Archive::new(restored.archive.root()).load(id).unwrap();
        assert_eq!(json!(reloaded),json!(bundle));
        let replay:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":id}).to_string(),&restored)).unwrap();
        assert!(replay["error"].as_str().unwrap().contains("replay is not implemented"));
        std::fs::remove_dir_all(restored.archive.root()).unwrap();
    }
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn gap_allowance_does_not_authorize_overlapping_candles(){
    let state=research_state();state.store.write().unwrap().series[0].timeframe=Timeframe::M5;
    let ga=sqx_optimizer::GeneticConfig{population_size:6,elite_count:2,generations:1,min_trades:1,..Default::default()};
    for allow in [false,true]{
        let request=json!({"symbol":"EURUSD","request_key":"overlap","seed":42,"ga":ga,"allow_data_gaps":allow});
        let response:serde_json::Value=serde_json::from_str(&evolution_json("start",&request.to_string(),&state)).unwrap();
        assert!(response["error"].as_str().unwrap().contains("overlapping candle"),"{response}");
        assert!(sqx_project::evolution::EvolutionJobs::new(state.archive.root()).list().unwrap().is_empty());
    }
}

#[test]
fn evolution_api_freezes_inputs_and_rejects_duplicate_advances() {
    let state=research_state();
    let call=|action:&str,value:serde_json::Value|->serde_json::Value {
        serde_json::from_str(&evolution_json(action,&value.to_string(),&state)).unwrap()
    };
    let ga=sqx_optimizer::GeneticConfig{population_size:6,elite_count:2,generations:1,min_trades:1,..Default::default()};
    let request=json!({"request_key":"evolution-api-retry","seed":42,"ga":ga,"symbol":"EURUSD","allow_data_gaps":true});
    let created=call("start",request.clone());
    assert!(created.get("error").is_none(),"{created}");
    let id=created["status"]["job_id"].as_str().unwrap();
    assert_eq!(created["status"]["committed_generations"],0);
    assert_eq!(call("start",request.clone())["status"],created["status"]);
    let mut different=request.clone();different["seed"]=json!(43);
    assert!(call("start",different)["error"].is_string());
    let mut invalid=request.clone();invalid["seed"]=json!("42");
    assert!(call("start",invalid)["error"].is_string());
    assert_eq!(call("list",json!({}))["jobs"].as_array().unwrap().len(),1);
    state.store.write().unwrap().series.clear();
    let advance=json!({"job_id":id,"expected_sequence":0});
    let result=call("advance",advance.clone());
    assert!(result.get("error").is_none(),"{result}");
    assert_eq!(result["status"]["committed_generations"],1);
    assert_eq!(result["evaluations"].as_array().unwrap().len(),6);
    assert!(call("advance",advance)["error"].is_string());
    let snapshot=call("status",json!({"job_id":id}));
    assert_eq!(snapshot["status"],result["status"]);
    let replay=call("replay",json!({"job_id":id}));assert_eq!(replay["evaluations"],6);assert_eq!(replay["checkpoint_id"],snapshot["status"]["checkpoint_id"]);
    assert_eq!(snapshot["latest"]["evaluations"],result["evaluations"]);
    assert_eq!(snapshot["metadata"]["population_size"],6);
    let backup=call("backup",json!({"job_id":id}));
    let backup:sqx_project::evolution::EvolutionBackup=serde_json::from_value(backup).unwrap();
    backup.verify().unwrap();assert_eq!(backup.generations.len(),1);assert_eq!(backup.claims.len(),1);
    let restored=research_state();restored.store.write().unwrap().series.clear();
    let restored_result:serde_json::Value=serde_json::from_str(&evolution_json("restore",&serde_json::to_string(&backup).unwrap(),&restored)).unwrap();
    assert_eq!(restored_result["status"],snapshot["status"]);
    assert_eq!(restored_result["metadata"],snapshot["metadata"]);
    std::fs::remove_dir_all(restored.archive.root()).unwrap();


    assert_eq!(snapshot["metadata"]["context"]["seed"],42);
    assert_eq!(snapshot["metadata"]["context"]["data_quality"],created["data_quality"]);
    assert_eq!(snapshot["metadata"]["context"]["allow_data_gaps"],true);
    assert!(state.databank.read().unwrap().is_empty());
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

fn attach_normalization(state:&State)->sqx_data::normalization::Bundle{
        let mut store=state.store.write().unwrap();let series=&mut store.series[0];
        let mut utc=String::from("timestamp,open,high,low,close,volume\n");
        for b in &series.bars {utc.push_str(&format!("{},{},{},{},{},{}\n",b.time/1000,b.open,b.high,b.low,b.close,b.volume));}
        let raw=utc.replacen("timestamp,","timestamp_broker,",1);
        let policy=json!({"schema":1,"server":"synthetic","intervals":[{"raw_start_ms":series.bars[0].time,"raw_end_ms":series.bars.last().unwrap().time+60000,"offset_seconds":0,"source":"synthetic UTC fixture"}]}).to_string();
        let hash=|s:&str|sqx_project::archive::content_id(s.as_bytes());
        let manifest=json!({"schema":1,"server":"synthetic","raw_sha256":hash(&raw),"policy_sha256":hash(&policy),"normalized_sha256":hash(&utc),"rows":series.bars.len(),"bar_duration_ms":60000,"clock":"explicit UTC fixture","scope":"synthetic transformation"}).to_string();
        let bundle=sqx_data::normalization::Bundle{manifest_json:manifest,policy_json:policy,raw_csv:raw,utc_csv:utc};
        series.normalization=Some(bundle.clone());bundle
}

#[test]
fn evolution_creation_preserves_normalization_after_live_data_is_removed(){
    let state=research_state();let bundle=attach_normalization(&state);
    let ga=sqx_optimizer::GeneticConfig{population_size:2,generations:1,elite_count:1,..Default::default()};
    let result:serde_json::Value=serde_json::from_str(&evolution_json("start",&json!({"symbol":"EURUSD","request_key":"normalization","seed":42,"ga":ga}).to_string(),&state)).unwrap();
    let id=result["status"]["job_id"].as_str().expect("evolution job created");
    state.store.write().unwrap().series.clear();
    let jobs=sqx_project::evolution::EvolutionJobs::new(state.archive.root());
    let backup=jobs.backup(id).unwrap();backup.verify().unwrap();
    let job:sqx_project::evolution::EvolutionJob=serde_json::from_str(&backup.job_json).unwrap();
    assert_eq!(serde_json::to_value(job.normalization.unwrap()).unwrap(),json!(bundle));
    let destination=research_state();let restored=sqx_project::evolution::EvolutionJobs::new(destination.archive.root());
    restored.restore(&backup).unwrap();assert_eq!(restored.backup(id).unwrap().job_json,backup.job_json);
    std::fs::remove_dir_all(state.archive.root()).unwrap();std::fs::remove_dir_all(destination.archive.root()).unwrap();
}

#[test]
fn frozen_experiment_uses_saved_data_costs_and_records_all_search_trials() {
    let state=research_state();
    let bundle=attach_normalization(&state);
    let split=state.store.read().unwrap().series[0].bars[140].time;
    let request=json!({"symbol":"EURUSD","holdout_start_time":split,"min_development_trades":1,"min_holdout_trades":1,"prior_exposure_disclosed":true,"deposit":4321.0});
    let created:serde_json::Value=serde_json::from_str(&experiment_json("create",&request.to_string(),&state)).unwrap();
    let id=created["experiment_id"].as_str().expect("experiment must be created");
    assert_eq!(created["plan"]["config"]["initial_deposit"],4321.0);
    let generator = GeneratorConfig {
        min_conditions: 1, max_conditions: 1, fixed_size: 0.02,
        long: false, short: true, ..GeneratorConfig::default()
    };
    state.store.write().unwrap().series.clear();
    let result:serde_json::Value=serde_json::from_str(&experiment_json("search",&json!({"experiment_id":id,"count":3,"seed":42,"generator":generator,"deposit":99999}).to_string(),&state)).unwrap();
    assert_eq!(result["status"]["trials_attempted"],3);
    for trial in result["trials"].as_array().unwrap() {
        assert_eq!(trial["report"]["execution"]["initial_deposit"],4321.0);
        assert!(trial["report"]["execution"]["equity"].as_array().unwrap().iter().all(|p|p[0].as_i64().unwrap()<split));
    }
    let attempt=&result["status"]["events"].as_array().unwrap().iter().find(|e|e["event"]["kind"]=="trial_started").unwrap()["event"];
    assert_eq!(attempt["context"]["seed"],42);
    assert_eq!(attempt["context"]["generator"],json!(generator));
    assert_eq!(attempt["strategy"]["long"],false);
    assert_eq!(attempt["strategy"]["short"],true);
    let again:serde_json::Value=serde_json::from_str(&experiment_json("search",&json!({"experiment_id":id,"count":3,"seed":42,"generator":generator}).to_string(),&state)).unwrap();
    assert_eq!(again["status"]["trials_attempted"],6,"repeated searches count as additional attempts");
    assert_eq!(again["trials"][0]["report"],result["trials"][0]["report"]);
    let backup=experiment_json("backup",&json!({"experiment_id":id}).to_string(),&state);
    let saved:serde_json::Value=serde_json::from_str(&backup).unwrap();
    assert_eq!(saved["data"]["provenance"]["normalization"],json!(bundle));
    let restored=research_state();
    let response:serde_json::Value=serde_json::from_str(&experiment_json("restore",&backup,&restored)).unwrap();
    assert_eq!(response["trials_attempted"],6);
    assert_eq!(response,again["status"]);
    std::fs::remove_dir_all(restored.archive.root()).unwrap();
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn saved_search_api_resumes_restored_job_and_deduplicates_start() {
    let state=research_state();
    let split=state.store.read().unwrap().series[0].bars[140].time;
    let created:serde_json::Value=serde_json::from_str(&experiment_json("create",&json!({"symbol":"EURUSD","holdout_start_time":split,"min_development_trades":1,"min_holdout_trades":1,"prior_exposure_disclosed":true}).to_string(),&state)).unwrap();
    let id=created["experiment_id"].as_str().unwrap();
    let start=json!({"experiment_id":id,"count":2,"seed":42,"request_key":"browser-retry"}).to_string();
    let job:serde_json::Value=serde_json::from_str(&experiment_json("job_start",&start,&state)).unwrap();
    assert_eq!(job["completed"],0);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&experiment_json("job_start",&start,&state)).unwrap(),job);
    let step=json!({"experiment_id":id,"job_id":job["job_id"]}).to_string();
    let first:serde_json::Value=serde_json::from_str(&experiment_json("job_step",&step,&state)).unwrap();
    assert_eq!(first["completed"],1);
    let backup=experiment_json("backup",&json!({"experiment_id":id}).to_string(),&state);
    let restored=research_state();restored.store.write().unwrap().series.clear();
    let response:serde_json::Value=serde_json::from_str(&experiment_json("restore",&backup,&restored)).unwrap();
    assert_eq!(response["trials_attempted"],1);
    let last:serde_json::Value=serde_json::from_str(&experiment_json("job_step",&step,&restored)).unwrap();
    assert_eq!(last["completed"],2);assert_eq!(last["state"],"complete");
    let repeated:serde_json::Value=serde_json::from_str(&experiment_json("job_step",&step,&restored)).unwrap();
    assert_eq!(repeated["completed"],2);assert!(repeated.get("last_trial").is_none());
    std::fs::remove_dir_all(restored.archive.root()).unwrap();
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn simulation_parser_rejects_present_but_invalid_fields() {
    for (key,value) in [("deposit",json!("10000")),("spread",json!(null)),("slippage",json!("bad")),("commission",json!([])),("intrabar_policy",json!("optimistic-unknown")),("allow_tick_fallback",json!("false")),("bar_duration_ms",json!(1.5)),("account",json!({"currency":"INVALID"}))] {
        let mut input=json!({});input[key]=value;
        assert!(config_from(&input).is_err(),"{input}");
    }
    let defaults=config_from(&json!({})).unwrap();assert_eq!(defaults.initial_deposit,10000.0);assert_eq!(defaults.spread_points,0.0);
    let config=config_from(&json!({"deposit":4321.0,"spread":12.5,"slippage":3.0,"commission":7.0,"intrabar_policy":"adverse_first"})).unwrap();
    assert_eq!(config.initial_deposit,4321.0);assert_eq!(config.spread_points,12.5);
}

#[test]
fn source_duration_binding_handles_calendar_and_fixed_timeframes(){
    let mut series=SymbolSeries{symbol:"EURUSD".into(),timeframe:Timeframe::M1,calendar:None,source:None,normalization:None,bars:vec![]};
    for (timeframe,width) in [(Timeframe::M1,60000),(Timeframe::M5,300000),(Timeframe::D1,86400000),(Timeframe::W1,604800000)] {
        series.timeframe=timeframe;
        for request in [json!({}),json!({"bar_duration_ms":null}),json!({"bar_duration_ms":width})] {
            assert_eq!(config_for_series(&request,&series).unwrap().bar_duration_ms,Some(width));
        }
        assert!(config_for_series(&json!({"bar_duration_ms":width/2}),&series).is_err());
    }
    series.timeframe=Timeframe::MN1;
    assert_eq!(config_for_series(&json!({}),&series).unwrap().bar_duration_ms,None);
    assert!(config_for_series(&json!({"bar_duration_ms":2592000000i64}),&series).is_err());
    series.timeframe=Timeframe::Tick;
    assert!(config_for_series(&json!({}),&series).is_err());
}

#[test]
fn fresh_backtests_bind_source_duration_and_reject_conflicting_requests() {
    let state=research_state();let mut request=serde_json::to_value(Strategy::new("source duration")).unwrap();
    request["symbol"]=json!("EURUSD");
    let result:serde_json::Value=serde_json::from_str(&archived_backtest_json(&request.to_string(),&state)).unwrap();
    assert!(result.get("error").is_none(),"{result}");
    assert_eq!(result["run_context"]["execution"]["bar_duration_ms"],60000);
    request["bar_duration_ms"]=json!(30000);
    let invalid:serde_json::Value=serde_json::from_str(&archived_backtest_json(&request.to_string(),&state)).unwrap();
    assert!(invalid["error"].as_str().unwrap().contains("timeframe"),"{invalid}");
    assert!(invalid.get("archive").is_none());
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn invalid_cost_request_cannot_create_an_archived_backtest() {
    let state=research_state();let mut request=serde_json::to_value(Strategy::new("invalid costs")).unwrap();
    request["symbol"]=json!("EURUSD");request["spread"]=json!("not a number");
    let result:serde_json::Value=serde_json::from_str(&archived_backtest_json(&request.to_string(),&state)).unwrap();
    assert!(result["error"].as_str().unwrap().contains("spread"));assert!(result.get("archive").is_none());assert!(!state.archive.root().exists());
}

#[test]
fn walk_forward_routes_honor_requested_candidate_counts() {
    let state=research_state();
    state.store.write().unwrap().series[0].bars=sqx_data::synthetic_bars("EURUSD",1000);
    for kind in ["walk-forward","wf-matrix"] {
        let request=json!({"kind":kind,"symbol":"EURUSD","count":3,"windows":2,"seed":123});
        let response:serde_json::Value=serde_json::from_str(&optimize_json(&request.to_string(),&state)).unwrap();
        assert!(response.get("error").is_none(),"{response}");
        if kind=="walk-forward" {assert_eq!(response["candidates_attempted"],6);assert_eq!(response["seed"],123);}
        else {let rows=response["rows"].as_array().unwrap();assert_eq!(rows.len(),12);
            for row in rows {assert_eq!(row["candidates_attempted"].as_u64().unwrap(),row["windows"].as_u64().unwrap()*3);}}
    }
    assert!(state.databank.read().unwrap().is_empty());
}

#[test]
fn optimization_rejects_invalid_settings_before_any_research() {
    let state=research_state();
    for invalid in [json!({"kind":"typo"}),json!({"count":null}),json!({"count":1.5}),json!({"count":0}),json!({"kind":"walk-forward","count":201}),json!({"seed":-1}),json!({"seed":"42"}),json!({"windows":13}),json!({"oos":0.9}),json!({"min_is_trades":0}),json!({"min_oos_trades":null})] {
        let response:serde_json::Value=serde_json::from_str(&optimize_json(&invalid.to_string(),&state)).unwrap();
        assert!(response["error"].is_string(),"{invalid}: {response}");
        assert_ne!(response["error"],"no data");
    }
    assert!(state.databank.read().unwrap().is_empty());assert!(!state.archive.root().exists());
    let input=OptimizationInputs::parse(&json!({"kind":"wf-matrix","count":17,"seed":123})).unwrap();
    assert_eq!(input.count,17);assert_eq!(input.seed,123);
    assert_eq!(OptimizationInputs::parse(&json!({})).unwrap().count,200);
}

#[test]
fn generator_parser_does_not_silently_drop_invalid_parameter_rules() {
    for value in [json!({"param_ranges":[{"indicator":"RSI","param":"period","min":5}]}),json!({"param_ranges":"RSI.period=5..10"}),json!({"min_conditions":-1}),json!({"sl_min":"wrong"}),json!({"long":"true"})] {assert!(gen_config_from(&value).is_err(),"{value}");}
    let config=gen_config_from(&json!({"param_ranges":[{"indicator":"RSI","param":"period","min":5,"max":10}]})).unwrap();
    assert_eq!(config.param_ranges,vec![("RSI".into(),"period".into(),5.0,10.0)]);
}

#[test]
fn generation_rejects_reversed_ranges_before_saving_candidates() {
    let state=research_state();
    for extra in [json!({"sl_min":20,"sl_max":10}),json!({"min_conditions":4,"max_conditions":1}),json!({"min_conditions":0}),json!({"count":0})] {
        let mut request=json!({"symbol":"EURUSD","count":10,"seed":42});
        for (key,value) in extra.as_object().unwrap(){request[key]=value.clone();}
        let result:serde_json::Value=serde_json::from_str(&generate_json(&request.to_string(),&state)).unwrap();
        assert!(result["error"].is_string(),"{request}: {result}");assert!(state.databank.read().unwrap().is_empty());
    }
}

#[test]
fn discovery_routes_reject_bad_data_before_mutating_databank() {
    let state=research_state();state.store.write().unwrap().series[0].bars.remove(50);
    let routes:[fn(&str,&State)->String;3]=[generate_json,optimize_json,pipeline_json];
    for route in routes {
        for kind in ["simple","walk-forward","wf-matrix"] {
            let request=json!({"symbol":"EURUSD","count":1,"keep":1,"seed":42,"kind":kind});
            let response:serde_json::Value=serde_json::from_str(&route(&request.to_string(),&state)).unwrap();
            assert!(response["error"].as_str().unwrap().contains("data gaps"));
            assert_eq!(response["data_quality"]["unclassified_intervals"],1);
            assert!(state.databank.read().unwrap().is_empty());
            let mut acknowledged=request;acknowledged["allow_data_gaps"]=json!(true);acknowledged["deposit"]=json!(-1.0);
            let invalid:serde_json::Value=serde_json::from_str(&route(&acknowledged.to_string(),&state)).unwrap();
            assert!(invalid["error"].is_string());assert!(!invalid["error"].as_str().unwrap().contains("data gaps"));
            assert!(state.databank.read().unwrap().is_empty());
        }
    }
}

#[test]
fn robustness_data_gate_requires_disclosure_and_never_allows_incomplete_candles() {
    let state=research_state();state.store.write().unwrap().series[0].bars.remove(50);
    let mut request=serde_json::to_value(Strategy::new("quality fixture")).unwrap();request["symbol"]=json!("EURUSD");
    let rejected:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();
    assert!(rejected["error"].as_str().unwrap().contains("data gaps"));assert!(rejected.get("what_if").is_none());
    request["allow_data_gaps"]=json!(true);
    let allowed:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();
    assert!(allowed.get("error").is_none());assert_eq!(allowed["data_gaps_acknowledged"],true);
    assert_eq!(allowed["data_quality"]["unclassified_intervals"],1);
    assert!(allowed["interpretation"].as_str().unwrap().contains("Exploratory"));
    {
        let mut store=state.store.write().unwrap();let bars=&mut store.series[0].bars;
        let start=sqx_data::quality::now_ms()-(bars.len() as i64-1)*60000;
        for (index,bar) in bars.iter_mut().enumerate(){bar.time=start+index as i64*60000;}
    }
    let incomplete:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();
    assert!(incomplete["error"].is_string());assert!(incomplete.get("what_if").is_none());
    assert!(!incomplete["data_quality"]["errors"].as_array().unwrap().is_empty());
}

#[test]
fn robustness_rejects_invalid_base_and_reports_no_trade_resampling() {
    let state=research_state();
    let mut request=serde_json::to_value(Strategy::new("no trades")).unwrap();request["symbol"]=json!("EURUSD");request["spread"]=json!(-1.0);
    let invalid:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();
    assert!(invalid["error"].is_string());assert!(invalid.get("mc").is_none());
    request["spread"]=json!(0.0);
    let empty:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();
    assert_eq!(empty["mc"]["runs"],0);assert!(!empty["mc"]["errors"].as_array().unwrap().is_empty());assert!(empty["mc"]["net_p50"].is_null());
}

#[test]
fn assistant_gate_rejects_overlap_and_releases_after_errors() {
    let state=research_state();
    let guard=state.assistant_gate.lock().unwrap();
    std::thread::scope(|scope| {
        let result=scope.spawn(|| assistant_json("{}",&state)).join().unwrap();
        let response:serde_json::Value=serde_json::from_str(&result).unwrap();
        assert!(response["error"].as_str().unwrap().contains("already running"));
    });
    drop(guard);
    assert!(assistant_json("{}",&state).contains("missing question"));
    assert!(state.assistant_gate.try_lock().is_ok(),"early errors must release the gate");
    assert!(assistant_json("{invalid",&state).contains("error"));
    assert!(state.assistant_gate.try_lock().is_ok());
}

#[test]
fn assistant_refuses_unacknowledged_data_gaps_before_contacting_provider() {
    let state=research_state();state.store.write().unwrap().series[0].bars.remove(50);
    let response:serde_json::Value=serde_json::from_str(&assistant_json(&json!({"symbol":"EURUSD","question":"Generate a strategy"}).to_string(),&state)).unwrap();
    assert!(response["error"].as_str().unwrap().contains("data gaps"));
    assert_eq!(response["data_quality"]["unclassified_intervals"],1);
}

#[test]
fn dataset_identity_never_falls_back_to_another_symbol_or_timeframe(){
    let state=research_state();
    state.store.write().unwrap().add("EURUSD",Timeframe::H1,vec![Bar::new(0,1.0,1.1,0.9,1.0,1.0)]);
    assert!(find_series(&state,"unknown").is_none());
    assert!(find_series(&state,"EURUSD").is_none());
    assert_eq!(find_series(&state,&series_key("EURUSD","H1")).unwrap().bars.len(),1);
    assert_eq!(find_series(&state,&series_key("EURUSD","M1")).unwrap().bars.len(),200);
}

#[test]
fn saved_import_failures_preserve_loaded_data(){
    let state=research_state();let before=state.store.read().unwrap().series[0].bars.clone();
    std::fs::write(state.archive.root(),b"blocked storage").unwrap();
    let request=json!({"symbol":"EURUSD","timeframe":"M1","csv":"timestamp,open,high,low,close,volume\n1700000040,1,1.1,0.9,1,1\n"});
    let failed:serde_json::Value=serde_json::from_str(&import_json(&request.to_string(),&state)).unwrap();
    assert!(failed["error"].as_str().unwrap().contains("could not be saved"));
    assert_eq!(state.store.read().unwrap().series[0].bars,before);
    std::fs::remove_file(state.archive.root()).unwrap();
    let good:serde_json::Value=serde_json::from_str(&import_json(&request.to_string(),&state)).unwrap();
    let id=good["snapshot_id"].as_str().unwrap();let current=state.store.read().unwrap().series[0].bars.clone();
    std::fs::write(state.archive.root().join("imports").join(format!("{id}.json")),b"{}").unwrap();
    let failed:serde_json::Value=serde_json::from_str(&saved_datasets_json("load",&json!({"id":id}).to_string(),&state)).unwrap();
    assert!(failed["error"].as_str().unwrap().contains("integrity"));
    assert_eq!(state.store.read().unwrap().series[0].bars,current);
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn normalized_import_is_bound_to_candles_and_survives_archive_replay() {
    let state=research_state();
    let raw="timestamp_broker,open,high,low,close,volume\n1700000040,1,1.1,0.9,1,1\n1700000100,1,1.1,0.9,1,1\n";
    let utc=raw.replace("timestamp_broker","timestamp").replace("1700000040","1699992840").replace("1700000100","1699992900");
    let policy=json!({"schema":1,"server":"fixture","intervals":[{"raw_start_ms":1700000000000i64,"raw_end_ms":1700000600000i64,"offset_seconds":7200,"source":"synthetic fixture"}]}).to_string();
    let hash=|s:&str|sqx_project::archive::content_id(s.as_bytes());
    let manifest=json!({"schema":1,"server":"fixture","raw_sha256":hash(raw),"policy_sha256":hash(&policy),"normalized_sha256":hash(&utc),"rows":2,"bar_duration_ms":60000,"clock":"broker to UTC","scope":"synthetic fixture"}).to_string();
    let bundle=sqx_data::normalization::Bundle{manifest_json:manifest,policy_json:policy,raw_csv:raw.into(),utc_csv:utc.clone()};
    let request=json!({"symbol":"EURUSD","timeframe":"M1","csv":utc,"normalization_bundle":bundle});
    let import=|v:&serde_json::Value|serde_json::from_str::<serde_json::Value>(&import_json(&v.to_string(),&state)).unwrap();
    let imported=import(&request);assert_eq!(imported["ok"],true);
    let saved_id=imported["snapshot_id"].as_str().unwrap();
    let mut reopened=research_state();reopened.archive=state.archive.clone();reopened.store.write().unwrap().series.clear();
    let loaded:serde_json::Value=serde_json::from_str(&saved_datasets_json("load",&json!({"id":saved_id}).to_string(),&reopened)).unwrap();
    assert_eq!(loaded["ok"],true);assert_eq!(loaded["bars"],2);
    assert_eq!(serde_json::to_value(reopened.store.read().unwrap().series[0].normalization.as_ref().unwrap()).unwrap(),json!(bundle));

    let info:serde_json::Value=serde_json::from_str(&data_json(&state,"EURUSD")).unwrap();
    assert_eq!(info["normalization"]["status"],"verified_transformation");
    for altered in [
        {let mut v=request.clone();v["csv"]=json!(utc.replace("1.1","1.2"));v},
        {let mut v=request.clone();v["timeframe"]=json!("M5");v},
        {let mut v=request.clone();v["normalization_bundle"]["policy_json"]=json!("{}");v},
    ] {assert!(import(&altered)["error"].is_string());}
    let mut monthly=request.clone();monthly["timeframe"]=json!("MN1");
    let mut month_policy:serde_json::Value=serde_json::from_str(&bundle.policy_json).unwrap();
    month_policy["intervals"][0]["raw_end_ms"]=json!(1704000000000i64);
    let month_policy=month_policy.to_string();
    let mut month_manifest:serde_json::Value=serde_json::from_str(&bundle.manifest_json).unwrap();
    month_manifest["policy_sha256"]=json!(hash(&month_policy));month_manifest["bar_duration_ms"]=json!(30i64*86400000);
    monthly["normalization_bundle"]["policy_json"]=json!(month_policy);
    monthly["normalization_bundle"]["manifest_json"]=json!(month_manifest.to_string());
    assert!(import(&monthly)["error"].as_str().unwrap().contains("declared candle timeframe"));
    let after:serde_json::Value=serde_json::from_str(&data_json(&state,"EURUSD")).unwrap();
    assert_eq!(info,after,"failed imports must not replace the dataset");
    let strategy=json!({"symbol":"EURUSD","name":"source fixture","long":true,"short":false,"signals":[],"exits":[],"stop_loss":null,"profit_target":null,"money_management":{"FixedSize":{"size":0.1}}});
    let run:serde_json::Value=serde_json::from_str(&archived_backtest_json(&strategy.to_string(),&state)).unwrap();
    assert!(run["error"].is_null(),"{run}");
    assert_eq!(run["run_context"]["normalization"],info["normalization"]);
    let id=run["archive"]["run_id"].as_str().unwrap();
    let backup=state.archive.load(id).unwrap();
    assert_eq!(backup.dataset["normalization"],serde_json::to_value(&bundle).unwrap());
    state.store.write().unwrap().series.clear();
    let replay:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":id}).to_string(),&state)).unwrap();
    assert_eq!(replay["matches"],true,"{replay}");
    // A freshly rehashed archive with altered candles must still fail the source binding.
    let mut bad_dataset=backup.dataset.clone();bad_dataset["bars"][0]["high"]=json!(1.2);
    let bad_id=state.archive.save(backup.run.engine_id.clone(),bad_dataset,backup.strategy.clone(),backup.run.request.clone(),backup.run.result.clone()).unwrap();
    let bad:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":bad_id}).to_string(),&state)).unwrap();
    assert!(bad["error"].as_str().unwrap().contains("supplied candles"));
    let mut plain=request.clone();plain.as_object_mut().unwrap().remove("normalization_bundle");
    assert_eq!(import(&plain)["ok"],true);
    let info:serde_json::Value=serde_json::from_str(&data_json(&state,"EURUSD")).unwrap();
    assert_eq!(info["normalization"]["status"],"not_supplied");
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn incomplete_import_does_not_replace_existing_data(){
    let state=research_state();
    let time=sqx_data::quality::now_ms()/1000;
    let response:serde_json::Value=serde_json::from_str(&import_json(&json!({"symbol":"EURUSD","timeframe":"H1","csv":format!("{time},1,1.1,0.9,1,1")}).to_string(),&state)).unwrap();
    assert!(response["error"].is_string());
    assert_eq!(state.store.read().unwrap().series.len(),1);
    assert_eq!(state.store.read().unwrap().series[0].bars.len(),200);
}

#[test]
fn data_gaps_require_explicit_acknowledgment_and_are_reported(){
    let state=research_state();state.store.write().unwrap().series[0].bars.remove(50);
    let mut rng=rand::rngs::StdRng::seed_from_u64(42);
    let mut request=serde_json::to_value(random_strategy(&mut rng,"gap check",&GeneratorConfig::default())).unwrap();
    request["symbol"]=json!("EURUSD");
    let response:serde_json::Value=serde_json::from_str(&backtest_json(&request.to_string(),&state)).unwrap();
    assert!(response["error"].is_string());assert_eq!(response["data_quality"]["unclassified_intervals"],1);
    request["allow_data_gaps"]=json!(true);
    let response:serde_json::Value=serde_json::from_str(&backtest_json(&request.to_string(),&state)).unwrap();
    assert!(response.get("error").is_none());assert_eq!(response["run_context"]["data_gaps_acknowledged"],true);
    assert_eq!(response["run_context"]["data_quality"]["unclassified_intervals"],1);
}

#[test]
fn archived_run_replays_after_live_data_changes_and_survives_restore() {
    let state=research_state();
    let mut rng=rand::rngs::StdRng::seed_from_u64(42);
    let strategy=random_strategy(&mut rng,"Archived",&GeneratorConfig::default());
    let mut request=serde_json::to_value(strategy).unwrap();request["symbol"]=json!("EURUSD");
    let response:serde_json::Value=serde_json::from_str(&archived_backtest_json(&request.to_string(),&state)).unwrap();
    let id=response["archive"]["run_id"].as_str().expect("run must be archived");
    let backup=state.archive.load(id).unwrap();
    let retained=state.archive.root().join("engines").join(format!("{}.bin",backup.run.engine_id));
    assert_eq!(std::fs::read(&retained).unwrap(),std::fs::read(std::env::current_exe().unwrap()).unwrap());
    std::fs::write(&retained,b"corrupt engine copy").unwrap();
    let refused:serde_json::Value=serde_json::from_str(&archived_backtest_json(&request.to_string(),&state)).unwrap();
    assert!(refused["error"].as_str().unwrap().contains("integrity"));
    assert!(refused.get("archive").is_none());assert_eq!(state.archive.list().unwrap().len(),1);
    state.store.write().unwrap().series.clear();
    let replay:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":id}).to_string(),&state)).unwrap();
    assert_eq!(replay["matches"],true);
    assert_eq!(replay["replayed"],backup.run.result);
    let restored=research_state();restored.archive.restore(&backup).unwrap();
    assert_eq!(restored.archive.load(id).unwrap().run.result,backup.run.result);
    let mismatch=state.archive.save("different-engine".into(),backup.dataset,backup.strategy,backup.run.request,backup.run.result).unwrap();
    let replay:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":mismatch}).to_string(),&state)).unwrap();
    assert!(replay["error"].as_str().unwrap().contains("differs"));
    std::fs::remove_dir_all(state.archive.root()).unwrap();std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn pipeline_settings_reject_silent_workload_changes() {
    let state=research_state();
    for invalid in [json!({"count":null}),json!({"count":0}),json!({"count":2001}),json!({"count":2.5}),json!({"keep":0}),json!({"keep":201}),json!({"count":5,"keep":6}),json!({"seed":-1}),json!({"seed":"42"})] {
        let response:serde_json::Value=serde_json::from_str(&pipeline_json(&invalid.to_string(),&state)).unwrap();
        assert!(response["error"].as_str().unwrap().contains("pipeline") || response["error"].as_str().unwrap().contains("Pipeline"),"{response}");
    }
    let input=PipelineInputs::parse(&json!({"count":3,"keep":2,"seed":123})).unwrap();
    assert_eq!((input.count,input.keep,input.seed),(3,2,123));
    assert!(state.databank.read().unwrap().is_empty());assert!(!state.archive.root().exists());
}

#[test]
fn quick_search_retains_rejected_executions_and_recovers_without_data(){
    let state=research_state();state.store.write().unwrap().series[0].bars=(0..40).map(|i|Bar::new(i*60000,1.1,1.1,1.1,1.1,1.0)).collect();
    let request=json!({"symbol":"EURUSD","count":4,"seed":123,"allow_data_gaps":true,"request_key":"quick-search-recovery"});
    let response:serde_json::Value=serde_json::from_str(&generate_json(&request.to_string(),&state)).unwrap();assert!(response.get("error").is_none(),"{response}");assert!(response["results"].as_array().unwrap().is_empty());
    let id=response["archive"]["started_run_id"].as_str().unwrap();let completion=response["archive"]["run_id"].as_str().unwrap();let done=state.archive.load(completion).unwrap();let start=state.archive.load(id).unwrap();
    assert_eq!(response["research_context"]["config"],start.run.request["config"]);
    assert_eq!(response["research_context"],start.dataset["source_context"]);
    assert_eq!(response["research_context"]["symbol"],"EURUSD");
    let builds=done.run.result["report"]["builds"].as_array().unwrap();assert_eq!(builds.len(),4);
    let mut rng=rand::rngs::StdRng::seed_from_u64(123);let generator:GeneratorConfig=serde_json::from_value(start.strategy["generator"].clone()).unwrap();
    for (i,row) in builds.iter().enumerate(){assert_eq!(row["evaluation"]["strategy"],json!(random_strategy(&mut rng,&format!("s{i:04}"),&generator)));assert_eq!(row["selected"],false);assert_eq!(row["execution"]["equity"].as_array().unwrap().len(),40);}
    // Even a search with no surviving candidates has exposed its input window.
    // It must not become an apparently untouched holdout for a later study.
    let experiment:serde_json::Value=serde_json::from_str(&experiment_json("create",&json!({"symbol":"EURUSD","holdout_start_time":1200000,"min_development_trades":1,"min_holdout_trades":1,"prior_exposure_disclosed":false,"allow_data_gaps":true}).to_string(),&state)).unwrap();
    assert!(experiment.get("error").is_none(),"{experiment}");
    let audit=&experiment["current_exposure_audit"];
    assert_eq!(audit["classification"],"known_reuse_or_disclosed_exposure","{experiment}");
    assert!(audit["known_overlaps"].as_array().unwrap().iter().any(|row|row["source"]=="archived_pipeline" && row["id"]==id));
    let experiment_backup=experiment_json("backup",&json!({"experiment_id":experiment["experiment_id"]}).to_string(),&state);
    let backup=sqx_project::pipeline_archive::export(&state.archive,id).unwrap();let restored=research_state();restored.store.write().unwrap().series.clear();sqx_project::pipeline_archive::import(&restored.archive,backup).unwrap();std::fs::remove_dir_all(state.archive.root()).unwrap();
    let restored_experiment:serde_json::Value=serde_json::from_str(&experiment_json("restore",&experiment_backup,&restored)).unwrap();
    assert_eq!(restored_experiment["current_exposure_audit"],*audit,"prior-use evidence must survive portable restore without live data");
    let repeated:serde_json::Value=serde_json::from_str(&generate_json(&request.to_string(),&restored)).unwrap();assert_eq!(repeated["recovery_required"],true);assert_eq!(repeated["archive"]["started_run_id"],id);
    let replay=sqx_project::pipeline_archive::recover(&restored.archive,id,true).unwrap();assert_eq!(replay.completion_id,completion);assert_eq!(json!(replay.report),done.run.result["report"]);assert_eq!(replay.appended,0);
    assert!(reserve_web_research_request("web_optimization",&request,&restored).unwrap_err().contains("different inputs"));
    std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn dashboard_pipeline_no_survivors_remains_a_complete_saved_search(){
    let state=research_state();state.store.write().unwrap().series[0].bars=(0..20).map(|i|Bar::new(i*60000,1.1,1.1,1.1,1.1,1.0)).collect();
    let request=json!({"symbol":"EURUSD","count":2,"keep":1,"seed":123,"allow_data_gaps":true,"request_key":"pipeline-no-survivors"});
    let response:serde_json::Value=serde_json::from_str(&pipeline_json(&request.to_string(),&state)).unwrap();assert!(response.get("error").is_none(),"{response}");
    assert_eq!(response["databank"],0);assert_eq!(response["builds"].as_array().unwrap().len(),2);
    let id=response["archive"]["started_run_id"].as_str().unwrap();let completion=response["archive"]["run_id"].as_str().unwrap();let done=state.archive.load(completion).unwrap();
    let root=state.archive.load(id).unwrap();assert_eq!(root.run.request["origin"],"web_pipeline");assert_eq!(root.strategy["pipeline"]["tasks"].as_array().unwrap().len(),4);
    let backup=sqx_project::pipeline_archive::export(&state.archive,id).unwrap();
    let restored=research_state();restored.store.write().unwrap().series.clear();sqx_project::pipeline_archive::import(&restored.archive,backup).unwrap();std::fs::remove_dir_all(state.archive.root()).unwrap();
    let repeated:serde_json::Value=serde_json::from_str(&pipeline_json(&request.to_string(),&restored)).unwrap();assert_eq!(repeated["recovery_required"],true);assert_eq!(repeated["archive"]["started_run_id"],id);
    let replay=sqx_project::pipeline_archive::recover(&restored.archive,id,true).unwrap();assert_eq!(replay.completion_id,completion);assert_eq!(json!(replay.report),done.run.result["report"]);assert_eq!(replay.appended,0);
    assert!(reserve_web_research_request("web_optimization",&request,&restored).unwrap_err().contains("different inputs"));
    std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn pipeline_archive_replays_frozen_inputs_after_backup_restore() {
    let state=research_state();
    let series=state.store.read().unwrap().series[0].clone();
    let inst=instrument_for(&series.symbol);
    let cfg=BacktestConfig::default();let gen=GeneratorConfig::default();
    let pyp=pyp_for(&series.bars);let context=json!({"scope":"exploratory fixture"});
    // Exercise both a completed search and an explicitly failed report.
    for count in [10,0] {
        let result=compute_pipeline_report(&series,&inst,&cfg,pyp,&gen,count,2,123,&context);
        assert!(result["optimizations"].is_array());
        assert_eq!(result["builds"].as_array().unwrap().len(),count);
        if count==0 {assert!(result["error"].is_string());}
        let request=json!({"research_kind":"pipeline","config":cfg,"generator":gen,"count":count,"keep":2,"seed":123,"periods_per_year":pyp,"research_context":context});
        let dataset=json!(ArchivedDataset{symbol:series.symbol.clone(),timeframe:series.timeframe,instrument:inst.clone(),calendar:series.calendar.clone(),source:series.source.clone(),normalization:series.normalization.clone(),bars:series.bars.clone()});
        let id=state.archive.save(engine_identity().unwrap(),dataset,json!({"name":"Pipeline","kind":"pipeline"}),request,result.clone()).unwrap();
        let bytes=serde_json::to_vec(&state.archive.load(&id).unwrap()).unwrap();
        let restored=research_state();
        restored.archive.restore(&serde_json::from_slice(&bytes).unwrap()).unwrap();
        restored.store.write().unwrap().series.clear();
        let replay:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":id}).to_string(),&restored)).unwrap();
        assert_eq!(replay["matches"],true,"{replay}");assert_eq!(replay["replayed"],result);
        assert!(restored.databank.read().unwrap().is_empty());
        std::fs::remove_dir_all(restored.archive.root()).unwrap();
    }
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn robustness_archive_replays_after_restore_without_live_data() {
    let state=research_state();
    let mut strategy=Strategy::new("Archived stress fixture");strategy.long=true;strategy.short=false;
    strategy.money_management=sqx_strategy::MoneyManagement::FixedSize{size:0.1};
    strategy.signals.push(sqx_strategy::Signal::new(sqx_strategy::SignalKind::LongEntry,vec![sqx_strategy::Condition::new(sqx_strategy::Operand::Const(1.0),sqx_strategy::Comparator::Gt,sqx_strategy::Operand::Const(0.0))],sqx_strategy::Join::And));
    let mut request=json!(strategy);request["symbol"]=json!(state.store.read().unwrap().series[0].symbol);request["allow_data_gaps"]=json!(true);
    let response:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();
    assert!(response.get("error").is_none(),"{response}");
    assert_eq!(response["mc"]["samples"].as_array().unwrap().len(),1000);
    let id=response["archive"]["run_id"].as_str().unwrap();
    let bundle=state.archive.load(id).unwrap();assert_eq!(bundle.run.request["research_kind"],"cli_pipeline");
    let started=response["archive"]["started_run_id"].as_str().unwrap();
    let backup:serde_json::Value=serde_json::from_str(&pipeline_action_json("backup",&json!({"run_id":started}).to_string(),&state)).unwrap();
    assert_eq!(backup["events"].as_array().unwrap().len(),2016); // step start, base pair, 6 cost pairs, 1000 MC pairs, selection.
    let restored=research_state();
    let imported:serde_json::Value=serde_json::from_str(&pipeline_action_json("restore",&backup.to_string(),&restored)).unwrap();assert!(imported.get("error").is_none(),"{imported}");
    std::fs::remove_dir_all(state.archive.root()).unwrap();
    restored.store.write().unwrap().series.clear();
    let replay:serde_json::Value=serde_json::from_str(&pipeline_action_json("replay",&json!({"run_id":started}).to_string(),&restored)).unwrap();
    assert_eq!(replay["matches"],true,"{replay}");assert_eq!(replay["completion_id"],id);
    assert_eq!(restored.archive.load(id).unwrap().run.result,bundle.run.result);
    let listing:serde_json::Value=serde_json::from_str(&research_list_json(&restored)).unwrap();
    assert!(listing["runs"].as_array().unwrap().iter().all(|r|r["workflow_kind"]=="robustness"));
    assert!(restored.databank.read().unwrap().is_empty());
    std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn stress_request_identity_survives_missing_sources_and_restore(){
    let state=research_state();let mut request=json!(Strategy::new("deduplicated study"));
    request["symbol"]=json!("EURUSD");request["allow_data_gaps"]=json!(true);request["request_key"]=json!("request-1");
    let (guard,existing)=reserve_stress_request(&request,&state).unwrap();assert!(existing.is_none());
    let busy:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();assert!(busy["error"].as_str().unwrap().contains("busy"));
    assert!(state.archive.list().unwrap().is_empty());drop(guard);
    let first:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();
    let id=first["archive"]["started_run_id"].as_str().expect("study recorded");let count=state.archive.list().unwrap().len();
    let start=state.archive.load(id).unwrap();state.store.write().unwrap().series.clear();
    let repeated:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&state)).unwrap();
    assert_eq!(repeated["recovery_required"],true);assert_eq!(repeated["archive"]["started_run_id"],id);assert_eq!(state.archive.list().unwrap().len(),count);
    let restored=research_state();restored.store.write().unwrap().series.clear();restored.archive.restore(&start).unwrap();
    let repeated:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&restored)).unwrap();assert_eq!(repeated["archive"]["started_run_id"],id);
    request["name"]=json!("changed inputs");
    let conflict:serde_json::Value=serde_json::from_str(&robustness_json(&request.to_string(),&restored)).unwrap();assert!(conflict["error"].as_str().unwrap().contains("different inputs"));assert_eq!(restored.archive.list().unwrap().len(),1);
    request["request_key"]=json!("../invalid");assert!(reserve_stress_request(&request,&restored).is_err());
    // Two valid content-addressed starts can arrive from separate backups.
    // Keep both as evidence, but never pick one arbitrarily on a retry.
    let original=start.run.request["web_request"].clone();
    let mut conflicting_request=start.run.request.clone();conflicting_request["attempt_id"]=json!("another-archived-attempt");
    let conflicting_id=state.archive.save(start.run.engine_id.clone(),start.dataset.clone(),start.strategy.clone(),conflicting_request,start.run.result.clone()).unwrap();
    assert_ne!(conflicting_id,id);
    let conflicting_bundle=state.archive.load(&conflicting_id).unwrap();
    let rejected:serde_json::Value=serde_json::from_str(&research_restore_json(&serde_json::to_string(&conflicting_bundle).unwrap(),&restored)).unwrap();
    assert!(rejected["error"].as_str().unwrap().contains("conflicts with an existing study"));assert_eq!(restored.archive.list().unwrap().len(),1);
    // Simulate a pre-existing ambiguous archive through the low-level content store.
    restored.archive.restore(&conflicting_bundle).unwrap();
    let before=restored.archive.list().unwrap();
    let ambiguous:serde_json::Value=serde_json::from_str(&robustness_json(&original.to_string(),&restored)).unwrap();
    assert!(ambiguous["error"].as_str().unwrap().contains("Conflicting studies"));assert!(ambiguous.get("archive").is_none());
    assert_eq!(restored.archive.list().unwrap(),before,"conflict must not execute, delete or replace either study");
    std::fs::remove_dir_all(state.archive.root()).unwrap();std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn legacy_robustness_report_remains_replayable() {
    let state=research_state();let series=state.store.read().unwrap().series[0].clone();
    let instrument=instrument_for(&series.symbol);let strategy=Strategy::new("legacy stress report");
    let spec=RobustnessSpec{config:BacktestConfig::default(),scenarios:vec![(0.0,0.0,0.0)],runs:2,skip_probability:0.1,seed:42,context:json!({})};
    let result=compute_robustness_report(&strategy,&series,&instrument,&spec);
    let dataset=json!(ArchivedDataset{symbol:series.symbol,timeframe:series.timeframe,instrument,calendar:series.calendar,source:series.source,normalization:series.normalization,bars:series.bars});
    let id=state.archive.save(engine_identity().unwrap(),dataset,json!(strategy),json!({"research_kind":"robustness","spec":spec}),result.clone()).unwrap();
    state.store.write().unwrap().series.clear();
    let replay:serde_json::Value=serde_json::from_str(&research_replay_json(&json!({"run_id":id}).to_string(),&state)).unwrap();
    assert_eq!(replay["matches"],true,"{replay}");assert_eq!(replay["replayed"],result);
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn comparison_endpoints_import_read_restore_without_live_state(){
    let state=research_state();let series=state.store.read().unwrap().series[0].clone();let inst=instrument_for(&series.symbol);
    let strategy=Strategy::new("No trades does not certify parity");let mut request=json!(strategy);request["allow_data_gaps"]=json!(true);
    let report:serde_json::Value=serde_json::from_str(&backtest_series_json(&request.to_string(),&series,&inst)).unwrap();assert!(report.get("error").is_none(),"{report}");
    let dataset=json!(ArchivedDataset{symbol:series.symbol.clone(),timeframe:series.timeframe,instrument:inst.clone(),calendar:series.calendar.clone(),source:series.source.clone(),normalization:series.normalization.clone(),bars:series.bars.clone()});
    let run_id=state.archive.save(engine_identity().unwrap(),dataset,json!(strategy),request,report).unwrap();
    let source=json!({"schema":1,"source_label":"Synthetic empty fixture","scope":{"market":inst.name,"quote_currency":inst.quote_currency,"account_currency":"USD","contract_size":inst.contract_size,"start_ms":series.bars.first().unwrap().time,"end_ms":series.timeframe.bucket_bounds(series.bars.last().unwrap().time).unwrap().1-1},"trades":[]}).to_string();
    let import=json!({"run_id":run_id,"source_json":source,"tolerances":{"time_ms":0,"price":0.0,"size":0.0,"money":0.0}});
    let result:serde_json::Value=serde_json::from_str(&comparison_import_json(&import.to_string(),&state)).unwrap();assert!(result.get("error").is_none(),"{result}");assert_eq!(result["deployment_ready"],false);
    let id=result["comparison_id"].as_str().unwrap();let backup=comparison_read_json(id,&state);
    let restored=research_state();restored.store.write().unwrap().series.clear();
    let response:serde_json::Value=serde_json::from_str(&comparison_restore_json(&backup,&restored)).unwrap();assert_eq!(response["comparison_id"],id);
    let rows:serde_json::Value=serde_json::from_str(&comparison_list_json(&restored)).unwrap();assert_eq!(rows["comparisons"].as_array().unwrap().len(),1);assert_eq!(rows["comparisons"][0]["matches_within_tolerance"],false);assert_eq!(rows["comparisons"][0]["source_label"],"Synthetic empty fixture");assert_eq!(rows["comparisons"][0]["differing_pairs"],0);
    assert_eq!(comparison_read_json(id,&restored),backup);assert!(restored.archive.list().unwrap().is_empty());
    let invalid=json!({"run_id":run_id,"source_json":source,"tolerances":{"time_ms":-1,"price":0,"size":0,"money":0}});
    assert!(serde_json::from_str::<serde_json::Value>(&comparison_import_json(&invalid.to_string(),&state)).unwrap()["error"].is_string());
    let mut tampered:serde_json::Value=serde_json::from_str(&backup).unwrap();tampered["record"]["source_json"]=json!("{}");
    assert!(serde_json::from_str::<serde_json::Value>(&comparison_restore_json(&tampered.to_string(),&restored)).unwrap()["error"].is_string());
    std::fs::remove_dir_all(state.archive.root()).unwrap();std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn fingerprint_detects_content_and_order_changes() {
    let bars = sqx_data::synthetic_bars("EURUSD", 20);
    assert_eq!(bars_fingerprint(&bars), bars_fingerprint(&bars.clone()));
    let mut changed = bars.clone();
    changed[0].volume += 1.0;
    assert_ne!(bars_fingerprint(&bars), bars_fingerprint(&changed));
    changed = bars.clone();
    changed.swap(0, 1);
    assert_ne!(bars_fingerprint(&bars), bars_fingerprint(&changed));
}

#[test]
fn run_evidence_records_actual_costs_and_data() {
    let state = research_state();
    let mut rng = rand::rngs::StdRng::seed_from_u64(42);
    let strategy = random_strategy(&mut rng, "Evidence", &GeneratorConfig::default());
    let mut request = serde_json::to_value(strategy).unwrap();
    request["symbol"] = json!("EURUSD");
    request["spread"] = json!(3.0);
    request["deposit"] = json!(25000.0);
    request["compare_paths"] = json!(true);
    let response: serde_json::Value = serde_json::from_str(&backtest_json(&request.to_string(), &state)).unwrap();
    assert_eq!(response["run_context"]["spread_points"], 3.0);
    assert_eq!(response["run_context"]["initial_deposit"], 25000.0);
    assert_eq!(response["run_context"]["bars"], 200);
    assert_eq!(response["run_context"]["execution"]["mode"], "ohlc_bars");
    assert_eq!(response["path_sensitivity"].as_array().unwrap().len(), 4);
    assert_eq!(response["run_context"]["data_fingerprint"], bars_fingerprint(&state.store.read().unwrap().series[0].bars));
    assert_eq!(response["trade_details"].as_array().unwrap().len(), response["trades"].as_u64().unwrap() as usize);
    assert_eq!(backtest_json(&request.to_string(), &state), backtest_json(&request.to_string(), &state));
}

#[test]
fn portfolio_and_analyzer_share_quality_and_component_error_gates() {
    let state=research_state();state.store.write().unwrap().series[0].bars.remove(50);
    let request=json!({"symbol":"EURUSD","count":10,"seed":42,"top":2,"min_k":2,"max_k":2}).to_string();
    for route in [portfolio_json as fn(&str,&State)->String,portfolio_databank_json,analyze_json] {
        let result:serde_json::Value=serde_json::from_str(&route(&request,&state)).unwrap();
        assert!(result["error"].as_str().unwrap().contains("data gaps"));
    }
    let state=research_state();let mut invalid=Strategy::new("missing close time");invalid.trading_options.exit_at_end_of_day=true;
    let request=json!({"symbol":"EURUSD","strategies":[invalid.clone(),Strategy::new("valid")]});
    let result:serde_json::Value=serde_json::from_str(&portfolio_databank_json(&request.to_string(),&state)).unwrap();
    assert!(result["error"].as_str().unwrap().contains("invalid component"));
    assert_eq!(result["components"][0]["strategy"],"missing close time");assert!(result.get("metrics").is_none());
    let mut request=serde_json::to_value(invalid).unwrap();request["symbol"]=json!("EURUSD");
    let result:serde_json::Value=serde_json::from_str(&analyze_json(&request.to_string(),&state)).unwrap();
    assert!(result["error"].is_string());assert!(result.get("markdown").is_none());
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn invalid_matrix_keeps_all_cells_and_replays_as_invalid(){
    let state=research_state();
    let request=json!({"symbol":"EURUSD","kind":"wf-matrix","count":1,"seed":123,"allow_data_gaps":true});
    let response:serde_json::Value=serde_json::from_str(&optimize_json(&request.to_string(),&state)).unwrap();
    assert!(response["error"].is_string(),"{response}");
    let id=response["archive"]["started_run_id"].as_str().unwrap();
    let completion=response["archive"]["run_id"].as_str().unwrap();
    let done=state.archive.load(completion).unwrap();
    assert_eq!(done.run.result["report"]["walk_forward_studies"].as_array().unwrap().len(),12);
    let backup=sqx_project::pipeline_archive::export(&state.archive,id).unwrap();
    let restored=research_state();restored.store.write().unwrap().series.clear();sqx_project::pipeline_archive::import(&restored.archive,backup).unwrap();std::fs::remove_dir_all(state.archive.root()).unwrap();
    let replay=sqx_project::pipeline_archive::recover(&restored.archive,id,true).unwrap();
    assert!(!replay.report.errors.is_empty());assert_eq!(replay.completion_id,completion);assert_eq!(json!(replay.report),done.run.result["report"]);
    std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn optimization_retains_all_modes_and_restores_without_live_inputs(){
    for kind in ["simple","walk-forward","wf-matrix"] {
        let state=research_state();state.store.write().unwrap().series[0].bars=(0..1500).map(|i|{let p=1.1+(i as f64*0.3).sin()*0.01;Bar::new(i*60000,p,p+0.003,p-0.003,p+0.0002,10.0)}).collect();
        let request=json!({"symbol":"EURUSD","kind":kind,"count":2,"seed":123,"windows":2,"oos":0.3,"min_is_trades":999,"min_oos_trades":777,"allow_data_gaps":true,"request_key":format!("optimization-{kind}")});
        let response:serde_json::Value=serde_json::from_str(&optimize_json(&request.to_string(),&state)).unwrap();
        assert!(response.get("error").is_none(),"{response}");
        let id=response["archive"]["started_run_id"].as_str().unwrap();let completion=response["archive"]["run_id"].as_str().unwrap();
        let done=state.archive.load(completion).unwrap();
        assert_eq!(state.archive.load(id).unwrap().run.request["origin"],"web_optimization");
        if kind=="simple"{assert_eq!(done.run.result["report"]["builds"].as_array().unwrap().len(),2);}else{
            let cells=done.run.result["report"]["walk_forward_studies"].as_array().unwrap();assert_eq!(cells.len(),if kind=="wf-matrix"{12}else{1});
            for cell in cells {assert_eq!(cell["specification"]["criteria"]["min_is_trades"],999);assert_eq!(cell["specification"]["criteria"]["min_oos_trades_per_window"],777);assert_eq!(cell["report"]["evidence_sufficient"],false);}
        }
        let backup=sqx_project::pipeline_archive::export(&state.archive,id).unwrap();
        let restored=research_state();restored.store.write().unwrap().series.clear();sqx_project::pipeline_archive::import(&restored.archive,backup).unwrap();std::fs::remove_dir_all(state.archive.root()).unwrap();
        let repeated:serde_json::Value=serde_json::from_str(&optimize_json(&request.to_string(),&restored)).unwrap();assert_eq!(repeated["recovery_required"],true);assert_eq!(repeated["archive"]["started_run_id"],id);
        let replay=sqx_project::pipeline_archive::recover(&restored.archive,id,true).unwrap();assert_eq!(replay.completion_id,completion);assert_eq!(json!(replay.report),done.run.result["report"]);assert_eq!(replay.appended,0);
        let mut changed=request.clone();changed["seed"]=json!(124);assert!(reserve_web_research_request("web_optimization",&changed,&restored).unwrap_err().contains("different inputs"));
        assert!(reserve_web_research_request("web_portfolio",&request,&restored).unwrap_err().contains("different inputs"));
        std::fs::remove_dir_all(restored.archive.root()).unwrap();
    }
}

#[test]
fn generated_portfolio_freezes_all_trials_and_request_identity_through_restore(){
    let state=research_state();state.store.write().unwrap().series[0].bars=(0..1500).map(|i|{let p=1.1+(i as f64*0.07).sin()*0.01;Bar::new((1700000000+i*60)*1000,p,p+0.001,p-0.001,p,1.0)}).collect();
    let mut request=json!({"symbol":"EURUSD","count":40,"seed":123,"top":4,"min_k":2,"max_k":3,"allow_data_gaps":true,"request_key":"portfolio-request-1"});
    let response:serde_json::Value=serde_json::from_str(&portfolio_json(&request.to_string(),&state)).unwrap();assert!(response.get("error").is_none(),"{response}");
    let id=response["archive"]["started_run_id"].as_str().unwrap();let completion=response["archive"]["run_id"].as_str().unwrap();
    let done=state.archive.load(completion).unwrap();let study=&done.run.result["report"]["portfolio"];
    assert_eq!(study["candidates"].as_array().unwrap().len(),40);assert_eq!(study["subset"]["attempted"],10);
    assert_eq!(state.archive.load(id).unwrap().run.request["origin"],"web_portfolio");
    let backup=sqx_project::pipeline_archive::export(&state.archive,id).unwrap();
    state.store.write().unwrap().series.clear();let before=state.archive.list().unwrap();
    let repeated:serde_json::Value=serde_json::from_str(&portfolio_json(&request.to_string(),&state)).unwrap();assert_eq!(repeated["recovery_required"],true);assert_eq!(repeated["archive"]["started_run_id"],id);assert_eq!(state.archive.list().unwrap(),before);
    let restored=research_state();restored.store.write().unwrap().series.clear();sqx_project::pipeline_archive::import(&restored.archive,backup).unwrap();std::fs::remove_dir_all(state.archive.root()).unwrap();
    let repeated:serde_json::Value=serde_json::from_str(&portfolio_json(&request.to_string(),&restored)).unwrap();assert_eq!(repeated["archive"]["started_run_id"],id);
    let replay=sqx_project::pipeline_archive::recover(&restored.archive,id,true).unwrap();assert_eq!(replay.completion_id,completion);assert_eq!(json!(replay.report),done.run.result["report"]);assert_eq!(replay.appended,0);
    request["seed"]=json!(124);assert!(reserve_web_research_request("web_portfolio",&request,&restored).unwrap_err().contains("different inputs"));
    request["seed"]=json!(123);assert!(reserve_web_research_request("web_robustness",&request,&restored).unwrap_err().contains("different inputs"));
    std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn selected_portfolio_uses_explicit_strategies_without_databank_rows() {
    let state = research_state();
    let mut rng = rand::rngs::StdRng::seed_from_u64(42);
    let a = random_strategy(&mut rng, "Selected A", &GeneratorConfig::default());
    let b = random_strategy(&mut rng, "Selected B", &GeneratorConfig::default());
    let request = json!({"symbol":"EURUSD", "strategies":[a,b],"deposit":4321.0,"spread":12.0,"commission":7.0});
    let response: serde_json::Value = serde_json::from_str(&portfolio_databank_json(&request.to_string(), &state)).unwrap();
    assert_eq!(response["components"], json!(["Selected A", "Selected B"]));
    assert_eq!(response["research_context"]["config"]["initial_deposit"],4321.0);
    assert_eq!(response["research_context"]["config"]["spread_points"],12.0);
    assert_eq!(response["research_context"]["config"]["commission_per_lot"],7.0);
    let response: serde_json::Value = serde_json::from_str(&portfolio_databank_json(r#"{"symbol":"EURUSD","strategies":[]}"#, &state)).unwrap();
    assert!(response["error"].is_string());
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn selected_portfolio_keeps_twenty_components_and_recovers_without_databank_or_data(){
    let state=research_state();state.store.write().unwrap().series[0].bars=(0..20).map(|i|Bar::new(i*60000,1.1,1.1,1.1,1.1,1.0)).collect();
    let strategies:Vec<_>=(0..20).map(|i|Strategy::new(&format!("Selected {i}"))).collect();
    let request=json!({"symbol":"EURUSD","strategies":strategies,"request_key":"selected-portfolio-1","allow_data_gaps":true});
    let response:serde_json::Value=serde_json::from_str(&portfolio_databank_json(&request.to_string(),&state)).unwrap();assert!(response.get("error").is_none(),"{response}");assert_eq!(response["components"].as_array().unwrap().len(),20);assert_eq!(response["no_trade_components"].as_array().unwrap().len(),20);
    let id=response["archive"]["started_run_id"].as_str().unwrap();let done=state.archive.load(response["archive"]["run_id"].as_str().unwrap()).unwrap();let study=&done.run.result["report"]["portfolio_combination"];
    assert_eq!(study["components"].as_array().unwrap().len(),20);assert_eq!(study["weights"],json!(vec![0.05;20]));assert!(done.run.result["report"].get("portfolio").is_none());
    let backup=sqx_project::pipeline_archive::export(&state.archive,id).unwrap();let restored=research_state();restored.store.write().unwrap().series.clear();sqx_project::pipeline_archive::import(&restored.archive,backup).unwrap();std::fs::remove_dir_all(state.archive.root()).unwrap();
    let repeated:serde_json::Value=serde_json::from_str(&portfolio_databank_json(&request.to_string(),&restored)).unwrap();assert_eq!(repeated["recovery_required"],true);assert_eq!(repeated["archive"]["started_run_id"],id);
    let replay=sqx_project::pipeline_archive::recover(&restored.archive,id,true).unwrap();assert_eq!(replay.completion_id,done.run_id);assert_eq!(json!(replay.report),done.run.result["report"]);
    let listing:serde_json::Value=serde_json::from_str(&research_list_json(&restored)).unwrap();assert!(listing["runs"].as_array().unwrap().iter().all(|row|row["workflow_kind"]=="portfolio"));
    std::fs::remove_dir_all(restored.archive.root()).unwrap();
}

#[test]
fn databank_composition_freezes_display_names_and_selection_rows(){
    let state=research_state();let rows=json!([{"name":"Alias A","strategy":Strategy::new("Rules A"),"source_run_id":"declared-unverified-origin"},{"name":"Alias B","strategy":Strategy::new("Rules B")}]);
    *state.databank.write().unwrap()=rows.as_array().unwrap().clone();
    let response:serde_json::Value=serde_json::from_str(&portfolio_databank_json(&json!({"symbol":"EURUSD","top":2,"allow_data_gaps":true}).to_string(),&state)).unwrap();assert!(response.get("error").is_none(),"{response}");assert_eq!(response["components"],json!(["Alias A","Alias B"]));
    let start=state.archive.load(response["archive"]["started_run_id"].as_str().unwrap()).unwrap();assert_eq!(start.dataset["source_context"]["databank_rows"],rows);assert_eq!(start.dataset["source_context"]["selection_origin"],"databank_order");
    assert_eq!(start.strategy["pipeline"]["tasks"][0]["kind"]["PortfolioCombination"]["strategies"][0]["name"],"Rules A");
    std::fs::remove_dir_all(state.archive.root()).unwrap();
}

#[test]
fn safe_name_strips_separators() {
    assert_eq!(safe_name("my strategy/v1"), "my_strategy_v1");
    assert_eq!(safe_name("ok-name_1"), "ok-name_1");
}

#[test]
fn query_param_reads_values() {
    assert_eq!(query_param("/x?name=foo&a=1", "name"), "foo");
    assert_eq!(query_param("/x", "name"), "");
    assert_eq!(query_param("/x?name=", "name"), "");
}

#[test]
fn dedupe_push_keeps_unique_recorded_results() {
    let mut db = Vec::new();
    let row = json!({ "name": "a", "strategy": { "name": "a" } });
    let row2 = json!({ "name": "b", "strategy": { "name": "b" } });
    dedupe_push(&mut db, &[row.clone(), row.clone(), row2.clone()]);
    assert_eq!(db.len(), 2);
    dedupe_push(&mut db, &[row]);
    assert_eq!(db.len(), 2);
}

#[test]
fn same_rules_preserve_changed_metrics_costs_and_archived_origins() {
    let original=json!({"name":"same","strategy":{"name":"rules"},"net_profit":10,
        "research_context":{"config":{"spread":2}},"source_run_id":"first"});
    let mut metric=original.clone();metric["net_profit"]=json!(20);
    let mut cost=original.clone();cost["research_context"]["config"]["spread"]=json!(4);
    let mut origin=original.clone();origin["source_run_id"]=json!("second");
    let rows=vec![original,metric,cost,origin];let mut db=Vec::new();
    dedupe_push(&mut db,&rows);assert_eq!(db,rows);
    // A saved/reloaded result set must still deduplicate exact retries.
    let bytes=serde_json::to_vec(&db).unwrap();
    let mut restored:Vec<serde_json::Value>=serde_json::from_slice(&bytes).unwrap();
    dedupe_push(&mut restored,&rows);assert_eq!(restored,rows);
    dedupe_push(&mut restored,&[json!({"name":"invalid without strategy"})]);
    assert_eq!(restored,rows);
}

#[test]
fn export_json_produces_code() {
    let body = r#"{"engine":"mql5","strategy":{"name":"t","long":true,"short":false,"signals":[],"exits":[],"stop_loss":null,"profit_target":null,"money_management":{"FixedSize":{"size":0.1}}}}"#;
    let out = export_json(body);
    let response: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(response["status"],"reference_draft");
    assert_eq!(response["deployment_ready"],false);
    assert!(response["code"].as_str().unwrap().contains("REFERENCE DRAFT ONLY"));
    let mut request: serde_json::Value = serde_json::from_str(body).unwrap();
    request["strategy"]["stop_loss"] = json!({"Points":100.0});
    let response: serde_json::Value = serde_json::from_str(&export_json(&request.to_string())).unwrap();
    assert_eq!(response["status"],"blocked");
    assert!(response["code"].is_null());
    assert!(response["error"].as_str().unwrap().contains("Stop/target"));
    request["engine"] = json!("typo");
    assert!(export_json(&request.to_string()).contains("Unknown export engine"));
}
