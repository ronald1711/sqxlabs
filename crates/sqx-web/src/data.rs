use super::*;

pub(super) fn series_key(symbol:&str,timeframe:&str)->String {
    format!("series-{}",sqx_project::archive::content_id(json!([symbol,timeframe]).to_string().as_bytes()))
}
pub(super) fn find_series(state: &State, symbol: &str) -> Option<SymbolSeries> {
    let st = state.store.read().unwrap();
    if symbol.is_empty() { return st.series.first().cloned(); }
    if let Some(s)=st.series.iter().find(|s|series_key(&s.symbol,s.timeframe.label())==symbol){return Some(s.clone());}
    let mut matches=st.series.iter().filter(|s|s.symbol==symbol);
    let first=matches.next()?;
    if matches.next().is_some(){None}else{Some(first.clone())}
}

pub(super) fn instrument_for(symbol: &str) -> Instrument {
    Instrument::fx(symbol)
}

pub(super) fn pyp_for(bars: &[Bar]) -> f64 {
    if bars.len() < 2 {
        return 252.0;
    }
    let mut diffs: Vec<i64> = bars.windows(2).map(|w| (w[1].time - w[0].time) / 1000).collect();
    diffs.sort_unstable();
    let secs = diffs[diffs.len() / 2] as f64;
    if secs > 0.0 {
        (365.25 * 24.0 * 3600.0 / secs).min(bars.len() as f64).max(1.0)
    } else {
        252.0
    }
}

pub(super) fn indicators_json() -> String {
    let list: Vec<_> = sqx_strategy::indicator_catalog()
        .iter()
        .map(|s| json!({ "name": s.name, "label": s.label, "oscillator": s.is_oscillator }))
        .collect();
    json!({ "indicators": list }).to_string()
}

pub(super) fn catalog_json() -> String {
    let indicators: Vec<_> = sqx_strategy::indicator_catalog()
        .iter()
        .map(|s| {
            let params: Vec<_> = s.params.iter().map(|(n, v)| json!({ "name": n, "value": v })).collect();
            json!({ "name": s.name, "label": s.label, "oscillator": s.is_oscillator, "params": params })
        })
        .collect();
    let mm = json!([
        {"type": "FixedSize", "label": "Fixed size", "params": [{"name": "size", "value": 0.1}]},
        {"type": "CryptoFixedBalancePct", "label": "Crypto fixed % balance", "params": [{"name": "risk", "value": 5}]},
        {"type": "RiskFixedBalancePct", "label": "Risk fixed % balance", "params": [{"name": "risk", "value": 5}]},
        {"type": "AtrRiskBased", "label": "ATR Risk-Based Sizing", "params": [{"name": "risk", "value": 1}, {"name": "atr_period", "value": 14}, {"name": "atr_mult", "value": 2}]},
        {"type": "RiskFixedPctOfAccount", "label": "Risk fixed % of account", "params": [{"name": "risk", "value": 5}, {"name": "stop_loss_points", "value": 100}]},
        {"type": "CryptoFixedAmount", "label": "Crypto fixed amount", "params": [{"name": "amount", "value": 500}]},
        {"type": "FixedAmount", "label": "Fixed amount", "params": [{"name": "amount", "value": 500}]},
        {"type": "CryptoSizeByPrice", "label": "Crypto size by price", "params": [{"name": "risk", "value": 5}]},
        {"type": "StocksSizeByPrice", "label": "Stocks size by price", "params": [{"name": "risk", "value": 5}]},
        {"type": "SimpleMartingale", "label": "Simple Martingale MM", "params": [{"name": "lots_start", "value": 0.1}, {"name": "lots_multiplier", "value": 2}, {"name": "lots_reset", "value": 1}]}
    ]);
    json!({
        "indicators": indicators,
        "comparators": ["Gt", "Gte", "Lt", "Lte", "Eq", "Neq", "CrossAbove", "CrossBelow", "Rising", "Falling"],
        "price_fields": ["Open", "High", "Low", "Close", "Typical", "Volume"],
        "signal_kinds": ["LongEntry", "ShortEntry", "LongExit", "ShortExit"],
        "money_management": mm,
        "trading_options": {"exit_at_end_of_day": false, "exit_on_friday": false, "max_trades_per_day": null, "limit_hours": null}
    })
    .to_string()
}

pub(super) fn datasources_json(state: &State) -> String {
    let st = state.store.read().unwrap();
    let list: Vec<_> = st
        .list()
        .iter()
        .map(|s| json!({ "key":series_key(&s.symbol,&s.timeframe), "symbol": s.symbol, "timeframe": s.timeframe, "bars": s.bars, "first": s.first, "last": s.last }))
        .collect();
    let default = st.series.first().map(|s| series_key(&s.symbol,s.timeframe.label())).unwrap_or_default();
    json!({ "symbols": list, "default": default }).to_string()
}

pub(super) fn questdb_symbols_json(state: &State) -> String {
    let client = match &state.questdb {
        None => return json!({ "error": "QuestDB not configured (start with --questdb)" }).to_string(),
        Some(c) => c,
    };
    match client.list_symbols() {
        Ok(syms) => json!({ "symbols": syms }).to_string(),
        Err(e) => json!({ "error": e }).to_string(),
    }
}

pub(super) fn questdb_load_json(body: &str, state: &State) -> String {
    let client = match &state.questdb {
        None => return json!({ "error": "QuestDB not configured (start with --questdb)" }).to_string(),
        Some(c) => c,
    };
    let val: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return json!({ "error": format!("{e}") }).to_string(),
    };
    let symbol = val.get("symbol").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if symbol.is_empty() {
        return json!({ "error": "symbol required" }).to_string();
    }
    let timeframe: Timeframe = match val.get("timeframe").and_then(|v| v.as_str()).unwrap_or("M5").parse() {
        Ok(t) => t,
        Err(e) => return json!({ "error": e }).to_string(),
    };
    let limit = val.get("limit").and_then(|v| v.as_u64()).unwrap_or(5000).clamp(100, 100_000) as usize;
    match client.fetch_bars(&symbol, timeframe, None, None, Some(limit)) {
        Ok(bars) => {
            let n = bars.len();
            let mut series=SymbolSeries{symbol:symbol.clone(),timeframe,calendar:None,source:None,normalization:None,bars};
            let selection=match calendar_settings::for_import(state,&symbol){Ok(s)=>s,Err(error)=>return json!({"error":error}).to_string()};
            if let Err(error)=selection.apply(&mut series){return json!({"error":error}).to_string();}
            let review=calendar_settings::report(&series,sqx_data::quality::now_ms());
            let saved=sqx_project::datasets::Datasets::new(state.archive.root());
            let snapshot=match saved.save(&series){Ok(id)=>id,Err(error)=>return json!({"error":error,"review":review}).to_string()};
            let mut store=state.store.write().unwrap();
            if let Some(old)=store.series.iter().find(|s|s.symbol==symbol&&s.timeframe==timeframe){
                if let Err(error)=saved.save(old){return json!({"error":format!("Previous dataset could not be preserved: {error}")}).to_string();}
            }
            store.series.retain(|s|!(s.symbol==symbol&&s.timeframe==timeframe));store.series.push(series);
            json!({ "ok": true, "symbol": symbol, "timeframe": timeframe.label(), "bars": n,"snapshot_id":snapshot,"review":review }).to_string()
        }
        Err(e) => json!({ "error": e }).to_string(),
    }
}

// The databank stores observations, not just unique rule trees. Preserve the
// same strategy evaluated with another dataset, account, cost model or run.
