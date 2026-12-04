use super::*;

pub(super) fn metrics_json(m: &Metrics) -> serde_json::Value {
    json!({
        "net_profit": m.net_profit,
        "profit_factor": m.profit_factor,
        "return_dd": m.return_dd_ratio,
        "max_drawdown_pct": m.max_drawdown_pct,
        "number_of_trades": m.number_of_trades,
        "winning_pct": m.winning_pct,
        "avg_trade": m.avg_trade,
        "sharpe": m.sharpe_ratio,
        "sqn": m.sqn,
        "cagr": m.cagr,
        "stability": m.stability,
        "exposure_pct": m.exposure_pct
    })
}

pub(super) fn gen_config_from(val:&serde_json::Value)->Result<GeneratorConfig,String> {
    let f=|key:&str,default:f64| match val.get(key){None=>Ok(default),Some(v)=>v.as_f64().ok_or_else(||format!("{key} must be numeric"))};
    let u=|key:&str,default:usize| match val.get(key){None=>Ok(default),Some(v)=>v.as_u64().and_then(|n|usize::try_from(n).ok()).ok_or_else(||format!("{key} must be a nonnegative integer"))};
    let flag=|key:&str| match val.get(key){None=>Ok(true),Some(v)=>v.as_bool().ok_or_else(||format!("{key} must be boolean"))};
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Range {indicator:String,param:String,min:f64,max:f64}
    let ranges:Vec<Range>=match val.get("param_ranges"){None=>Vec::new(),Some(value)=>serde_json::from_value(value.clone()).map_err(|e|format!("Invalid parameter ranges: {e}"))?};
    let config=GeneratorConfig{min_conditions:u("min_conditions",1)?,max_conditions:u("max_conditions",3)?,
        sl_points:(f("sl_min",0.0)?,f("sl_max",200.0)?),pt_points:(f("pt_min",0.0)?,f("pt_max",400.0)?),
        fixed_size:f("size",0.1)?,long:flag("long")?,short:flag("short")?,
        param_ranges:ranges.into_iter().map(|r|(r.indicator,r.param,r.min,r.max)).collect()};
    config.validate()?;Ok(config)
}

pub(super) fn config_from(val:&serde_json::Value)->Result<BacktestConfig,String> {
    fn field<T:serde::de::DeserializeOwned>(value:&serde_json::Value,key:&str,default:T)->Result<T,String>{
        match value.get(key){None=>Ok(default),Some(raw)=>serde_json::from_value(raw.clone()).map_err(|error|format!("Invalid {key}: {error}"))}
    }
    let config=BacktestConfig{
        initial_deposit:field(val,"deposit",10000.0)?,spread_points:field(val,"spread",0.0)?,
        slippage_points:field(val,"slippage",0.0)?,commission_per_lot:field(val,"commission",0.0)?,
        bar_duration_ms:field(val,"bar_duration_ms",None)?,allow_tick_fallback:field(val,"allow_tick_fallback",false)?,
        intrabar_policy:field(val,"intrabar_policy",Default::default())?,account:field(val,"account",Default::default())?,
    };
    config.account.validate()?;
    Ok(config)
}

// Bind fresh research to dataset metadata, never to a caller-invented bar width.
// Archived resolved configurations are replayed unchanged under their engine identity.
pub(super) fn config_for_series(value:&serde_json::Value,series:&SymbolSeries)->Result<BacktestConfig,String> {
    let mut config=config_from(value)?;
    let duration=match series.timeframe {
        Timeframe::Tick=>return Err("Tick timeframe cannot describe OHLC source candles".into()),
        Timeframe::MN1=>None, // Calendar months must never become nominal 30-day candles.
        timeframe=>timeframe.minutes().and_then(|minutes|minutes.checked_mul(60000)),
    };
    if config.bar_duration_ms.is_some() && config.bar_duration_ms!=duration {
        return Err(format!("bar_duration_ms conflicts with source timeframe {}",series.timeframe));
    }
    config.bar_duration_ms=duration;
    Ok(config)
}

// A single gate keeps dashboard backtests, stress tests and assistant research
// consistent. Gap acknowledgment never overrides malformed/incomplete candles.
pub(super) fn normalization_bar_duration(timeframe:Timeframe)->Option<i64> {
    // The normalization format describes fixed-width candles only. Calendar
    // months cannot be verified by substituting a nominal thirty-day duration.
    match timeframe {Timeframe::MN1|Timeframe::Tick=>None,tf=>tf.minutes().and_then(|m|m.checked_mul(60000))}
}
pub(super) fn normalization_status(series:&SymbolSeries)->serde_json::Value {
    match &series.normalization {
        None=>json!({"status":"not_supplied","scope":"No clock-normalization evidence supplied; UTC timestamps are user-declared."}),
        Some(bundle)=>match bundle.verify_bars(&series.bars,normalization_bar_duration(series.timeframe)) {
            Ok(verification)=>json!({"status":"verified_transformation","verification":verification}),
            Err(error)=>json!({"status":"invalid","error":error}),
        },
    }
}

pub(super) fn research_data_quality(series:&SymbolSeries, request:&serde_json::Value, as_of_ms:i64) -> Result<sqx_data::quality::QualityReport,serde_json::Value> {
    if let Err(error)=series.validate_calendar_context(){return Err(json!({"error":error}));}
    let normalization=normalization_status(series);
    if normalization["status"]=="invalid" {return Err(json!({"error":normalization["error"],"normalization":normalization}));}

    let quality=match calendar_settings::reviewed_quality(series,request){Ok(Some(q))=>q,Ok(None)=>sqx_data::quality::audit(&series.bars,series.timeframe,as_of_ms,series.calendar.as_ref()),Err(error)=>return Err(json!({"error":error}))};
    if !quality.errors.is_empty(){return Err(json!({"error":quality.errors.join("; "),"data_quality":quality}));}
    if (quality.missing_open_intervals>0 || quality.unclassified_intervals>0 || quality.irregular_steps>0)
        && !request.get("allow_data_gaps").and_then(|v|v.as_bool()).unwrap_or(false) {
        return Err(json!({"error":"Unresolved data gaps or irregular timestamps. Inspect the data-quality report and calendar; explicitly allow_data_gaps only for exploratory runs.","data_quality":quality}));
    }
    Ok(quality)
}
