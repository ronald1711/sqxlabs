//! # sqx-web
//!
//! A dependency-free embedded HTTP server that serves a single-page dashboard
//! over the trading engine, with multi-symbol data from the Data Manager.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{Arc, RwLock};

use rand::SeedableRng;
use serde_json::json;

use sqx_backtest::{backtest, BacktestConfig, BacktestResult};
use sqx_core::{Bar, Instrument, Timeframe};
use sqx_data::{DataStore, QuestdbClient, SymbolSeries};
use sqx_metrics::{compute as compute_metrics, Metrics};
use sqx_optimizer::{random_strategy, GeneratorConfig};
use sqx_robustness::{monte_carlo_trade_manipulation, what_if};
use sqx_strategy::{render as render_pseudocode, Strategy};

mod mcp_settings;
mod calendar_settings;
use sqx_project::search_requirements;

const INDEX: &str = include_str!("../../../frontend/assets/index.html");

struct State {
    assistant_gate: std::sync::Mutex<()>,
    archive: sqx_project::archive::Archive,
    store: RwLock<DataStore>,
    databank: RwLock<Vec<serde_json::Value>>,
    questdb: Option<QuestdbClient>,
    external_host: Option<String>,
}


struct ConnectionPermit(Arc<std::sync::atomic::AtomicUsize>);

mod transport;
pub use transport::serve;
use transport::*;

mod security;
use security::*;

mod http;
use http::*;

mod query;
use query::*;

#[cfg(test)]
mod tests;

mod routes;
use routes::*;

mod data;
use data::*;

mod databank;
use databank::*;

mod profiles;
use profiles::*;

mod projects;
use projects::*;

mod analysis;
use analysis::*;

#[derive(serde::Deserialize)]
#[serde(default)]
struct PipelineInputs {count:usize,keep:usize,seed:u64}

#[derive(serde::Deserialize)]
#[serde(default)]
struct OptimizationInputs {
    kind:String, count:usize, seed:u64, windows:usize, oos:f64,
    min_is_trades:usize, min_oos_trades:usize,
}

mod search;
use search::*;

mod datasets;
use datasets::*;

mod config;
use config::*;

mod recovery;
use recovery::*;

#[derive(serde::Serialize,serde::Deserialize)]
struct RobustnessSpec {
    config:BacktestConfig,
    scenarios:Vec<(f64,f64,f64)>,
    runs:usize,
    skip_probability:f64,
    seed:u64,
    context:serde_json::Value,
}

mod robustness;
use robustness::*;

mod assistant;
use assistant::*;

#[derive(serde::Serialize, serde::Deserialize)]
struct ArchivedDataset {
    symbol: String,
    timeframe: Timeframe,
    instrument: Instrument,
    #[serde(default)]
    calendar: Option<sqx_data::quality::MarketCalendar>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    source: Option<sqx_data::calendar::CalendarBinding>,
    #[serde(default)]
    normalization: Option<sqx_data::normalization::Bundle>,
    bars: Vec<Bar>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ComparisonImportRequest {
    run_id:String,
    source_json:String,
    tolerances:sqx_project::reconciliation::Tolerances,
}

#[derive(serde::Serialize,serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ComparisonBackup {
    comparison_id:String,
    record:sqx_project::reconciliation::ComparisonRecord,
}

mod research;
use research::*;

mod execution;
use execution::*;

mod experiments;
use experiments::*;
