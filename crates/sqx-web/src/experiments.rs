use super::*;

pub(super) fn experiment_json(action:&str,body:&str,state:&State)->String {
    use sqx_project::experiment::{Experiments,ExperimentData,ExperimentPlan};
    let run=||->Result<serde_json::Value,String>{
        let value:serde_json::Value=serde_json::from_str(body).map_err(|e|e.to_string())?;
        let store=Experiments::new(state.archive.root());
        if action=="list" {return Ok(json!({"experiments":store.list()?}));}
        if action=="restore" {
            let backup:sqx_project::experiment::ExperimentBackup=serde_json::from_value(value).map_err(|e|e.to_string())?;
            let id=store.restore(&backup)?;return store.status(&id);
        }
        if action=="create" {
            let series=find_series(state,value["symbol"].as_str().unwrap_or("")).ok_or("dataset not found or ambiguous")?;
            let quality=sqx_data::quality::audit(&series.bars,series.timeframe,sqx_data::quality::now_ms(),series.calendar.as_ref());
            if !quality.errors.is_empty() || quality.missing_open_intervals>0 || quality.unclassified_intervals>0 || quality.irregular_steps>0 {
                return Err("Resolve data-quality errors and gaps before reserving a holdout".into());
            }
            let time=value["holdout_start_time"].as_i64().ok_or("holdout_start_time is required")?;
            let split=series.bars.partition_point(|bar|bar.time<time);
            let validation_start = value.get("validation_start_time").filter(|v| !v.is_null())
                .map(|v| v.as_i64().ok_or("validation_start_time must be a UTC timestamp")
                    .map(|time| series.bars.partition_point(|bar| bar.time < time)))
                .transpose()?;
            let requirements = serde_json::from_value::<Option<search_requirements::Requirements>>(
                value["requirements"].clone(),
            ).map_err(|e| e.to_string())?;
            let minimum=|key:&str|value[key].as_u64().filter(|n|*n>0).map(|n|n as usize).ok_or_else(||format!("{key} must be positive"));
            let disclosure=value["prior_exposure_disclosed"].as_bool().ok_or("Disclose whether these data have already been inspected or tested")?;
            let config=config_for_series(&value,&series)?;
            let plan=ExperimentPlan{schema:1,engine_id:retained_engine_identity(state)?,dataset_id:String::new(),validation_start,requirements,holdout_start:split,config,
                min_development_trades:minimum("min_development_trades")?,min_holdout_trades:minimum("min_holdout_trades")?,
                periods_per_year:pyp_for(&series.bars[..validation_start.unwrap_or(split)]),prior_exposure_disclosed:disclosure};
            let data=ExperimentData{instrument:instrument_for(&series.symbol),bars:series.bars,
                provenance:json!({"symbol":series.symbol,"timeframe":series.timeframe,"calendar":series.calendar,"source":series.source,"quality":quality,"normalization":series.normalization})};
            let id=store.create(&data,plan)?;
            return store.status(&id);
        }
        let id=value["experiment_id"].as_str().ok_or("experiment_id is required")?;
        match action {
            "status"=>store.status(id),
            "backup"=>serde_json::to_value(store.backup(id)?).map_err(|e|e.to_string()),
            "trial"=>{
                let strategy:Strategy=serde_json::from_value(value["strategy"].clone()).map_err(|e|e.to_string())?;
                store.trial(id,&engine_identity()?,&strategy)
            },
            "search" | "job_start"=>{
                let count=value["count"].as_u64().filter(|n|(1..=2000).contains(n)).ok_or("count must be between 1 and 2000")?;
                let seed=value["seed"].as_u64().ok_or("seed is required")?;
                let config = match value.get("generator") {
                    Some(generator) => serde_json::from_value::<GeneratorConfig>(generator.clone())
                        .map_err(|error| format!("Invalid search space: {error}"))?,
                    None => GeneratorConfig::default(),
                };
                config.validate()?;
                let engine=engine_identity()?;
                let mut rng=rand::rngs::StdRng::seed_from_u64(seed);
                let candidates=(0..count).map(|i|random_strategy(&mut rng,&format!("experiment-{seed}-{i}"),&config)).collect();
                let spec=sqx_project::experiment::SearchSpec{seed,generator:json!(config),candidates};
                static NEXT_SEARCH:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
                let generated_key=format!("{}-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos(),NEXT_SEARCH.fetch_add(1,std::sync::atomic::Ordering::Relaxed));
                let key=value["request_key"].as_str().unwrap_or(&generated_key);
                let mut job=store.start_search(id,&engine,key,&spec)?;
                if action=="job_start" {return Ok(job);}
                let job_id=job["job_id"].as_u64().unwrap() as usize;let mut trials=Vec::new();
                while job["state"]!="complete" {
                    job=store.advance_search(id,&engine,job_id)?;
                    if let Some(trial)=job.get("last_trial"){trials.push(trial.clone());}
                }
                Ok(json!({"trials":trials,"job":job,"status":store.status(id)?}))
            },
            "job_step"=>store.advance_search(id,&engine_identity()?,value["job_id"].as_u64().ok_or("job_id is required")? as usize),

            "reveal"=>store.reveal(id,&engine_identity()?,value["trial"].as_u64().ok_or("trial is required")? as usize),
            _=>Err("unknown experiment operation".into()),
        }
    };
    run().unwrap_or_else(|e|json!({"error":e})).to_string()
}
