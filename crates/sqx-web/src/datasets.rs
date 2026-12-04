use super::*;

pub(super) fn import_json(body: &str, state: &State) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let csv = val.get("csv").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if symbol.is_empty() || csv.is_empty() {
        return json!({ "error": "symbol and csv are required" }).to_string();
    }
    let bars = match sqx_data::read_csv_bars_str(&csv) {
        Ok(b) => b,
        Err(e) => return json!({ "error": e }).to_string(),
    };
    let timeframe=match val.get("timeframe") {Some(v)=>match serde_json::from_value::<Timeframe>(v.clone()){Ok(tf)=>tf,Err(e)=>return json!({"error":e.to_string()}).to_string()},None=>Timeframe::M1};
    let calendar=match val.get("calendar").filter(|v|!v.is_null()) {Some(v)=>match serde_json::from_value::<sqx_data::quality::MarketCalendar>(v.clone()){Ok(c)=>Some(c),Err(e)=>return json!({"error":e.to_string()}).to_string()},None=>None};
    let normalization=match val.get("normalization_bundle").filter(|v|!v.is_null()) {
        Some(v)=>match serde_json::from_value::<sqx_data::normalization::Bundle>(v.clone()) {
            Ok(bundle)=>{if let Err(error)=bundle.verify_bars(&bars,normalization_bar_duration(timeframe)) {return json!({"error":error}).to_string();} Some(bundle)},
            Err(error)=>return json!({"error":error.to_string()}).to_string(),
        },None=>None,
    };
    let quality=sqx_data::quality::audit(&bars,timeframe,sqx_data::quality::now_ms(),calendar.as_ref());
    if !quality.errors.is_empty(){return json!({"error":quality.errors.join("; "),"data_quality":quality}).to_string();}
    let n = bars.len();
    let series=SymbolSeries{symbol:symbol.clone(),timeframe,calendar,source:None,normalization,bars};
    let snapshot_id=match sqx_project::datasets::Datasets::new(state.archive.root()).save(&series) {
        Ok(id)=>id,Err(error)=>return json!({"error":format!("Dataset could not be saved: {error}")}).to_string(),
    };
    let mut store=state.store.write().unwrap();store.series.retain(|s|!(s.symbol==symbol && s.timeframe==timeframe));store.series.push(series);
    json!({ "ok": true, "symbol": symbol, "key":series_key(&symbol,timeframe.label()), "bars": n, "snapshot_id":snapshot_id, "data_quality":quality }).to_string()
}

pub(super) fn saved_datasets_json(action:&str,body:&str,state:&State)->String{
    let run=||->Result<serde_json::Value,String>{
        let saved=sqx_project::datasets::Datasets::new(state.archive.root());
        if action=="list" {return Ok(json!({"datasets":saved.list()?}));}
        let input:serde_json::Value=serde_json::from_str(body).map_err(|e|e.to_string())?;
        let id=input["id"].as_str().ok_or("saved dataset id is required")?;
        let series=saved.load(id)?;
        let response=json!({"ok":true,"snapshot_id":id,"symbol":series.symbol,"bars":series.bars.len(),"key":series_key(&series.symbol,series.timeframe.label())});
        let mut store=state.store.write().unwrap();store.series.retain(|s|!(s.symbol==series.symbol && s.timeframe==series.timeframe));store.series.push(series);
        Ok(response)
    };
    run().unwrap_or_else(|error|json!({"error":error})).to_string()
}

pub(super) fn delete_json(body: &str, state: &State) -> String {
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if symbol.is_empty() {
        return json!({ "error": "symbol required" }).to_string();
    }
    let target=match find_series(state,&symbol){Some(s)=>s,None=>return json!({"error":"unknown or ambiguous dataset"}).to_string()};
    state.store.write().unwrap().series.retain(|s| !(s.symbol == target.symbol && s.timeframe == target.timeframe));
    json!({ "ok": true }).to_string()
}

pub(super) fn data_json(state: &State, symbol: &str) -> String {
    match find_series(state, symbol) {
        Some(s) => json!({
            "symbol": s.symbol,
            "timeframe": s.timeframe,
            "bars": s.bars.len(),
            "fingerprint": bars_fingerprint(&s.bars),
            "calendar":s.calendar,"source":s.source,
            "normalization":normalization_status(&s),
            "data_quality":sqx_data::quality::audit(&s.bars,s.timeframe,sqx_data::quality::now_ms(),s.calendar.as_ref()),
            "first_time": s.bars.first().map(|b| b.time).unwrap_or(0),
            "last_time": s.bars.last().map(|b| b.time).unwrap_or(0)
        })
        .to_string(),
        None => json!({ "error": "no data" }).to_string(),
    }
}
