use super::*;

pub(super) fn research_restore_json(body:&str,state:&State)->String {
    let result=(||->Result<String,String>{
        let bundle:sqx_project::archive::ResearchBundle=serde_json::from_str(body).map_err(|e|e.to_string())?;
        let _request_guard=if bundle.run.request["research_kind"]=="cli_pipeline_started" && matches!(bundle.run.request["origin"].as_str(),Some("web_robustness"|"web_portfolio"|"web_portfolio_combination"|"web_optimization"|"web_pipeline"|"web_generation")) {
            let (guard,existing)=reserve_web_research_request(bundle.run.request["origin"].as_str().unwrap(),&bundle.run.request["web_request"],state)?;
            if existing.is_some_and(|id|id!=bundle.run_id){return Err("Restored stress-test request key conflicts with an existing study".into());}
            guard
        }else{None};
        state.archive.restore(&bundle)
    })();
    match result{Ok(id)=>json!({"run_id":id}).to_string(),Err(error)=>json!({"error":error}).to_string()}
}

// Serialize creation for a caller-supplied request identity. The identity is
// carried inside the immutable start record, so backup/restore retains it.
pub(super) fn reserve_stress_request(value:&serde_json::Value,state:&State)->Result<(Option<std::fs::File>,Option<String>),String>{
    reserve_web_research_request("web_robustness",value,state)
}
pub(super) fn reserve_web_research_request(origin:&str,value:&serde_json::Value,state:&State)->Result<(Option<std::fs::File>,Option<String>),String>{
    let Some(key)=value.get("request_key") else{return Ok((None,None));};
    let key=key.as_str().ok_or("Invalid stress-test request key")?;
    let file=sqx_project::pipeline_archive::stress_request_lock(&state.archive,key)?;
    let mut existing=None;
    for id in state.archive.list()? {
        let record=state.archive.load(&id)?;
        if record.run.request["research_kind"]=="cli_pipeline_started" && matches!(record.run.request["origin"].as_str(),Some("web_robustness"|"web_portfolio"|"web_portfolio_combination"|"web_optimization"|"web_pipeline"|"web_generation")) && record.run.request["web_request"]["request_key"]==key {
            if record.run.request["origin"]!=origin || record.run.request["web_request"]!=*value{return Err("Research request key already belongs to different inputs or workflow".into());}
            if existing.replace(id).is_some(){return Err("Conflicting studies share this stress-test request key".into());}
        }
    }
    Ok((Some(file),existing))
}
