use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::time::Instant;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BlastRadiusLevel {
    Trivial,
    Moderate,
    High,
    Critical,
}

#[allow(clippy::struct_field_names)]
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CompilerSpans {
    pub frontend_parse_us: u128,
    pub topological_sort_us: u128,
    pub ddl_generation_us: u128,
    pub total_compilation_us: u128,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BlastRadiusMatrix {
    pub risk_level: BlastRadiusLevel,
    pub risk_score: f64,
    pub mutated_tables_count: usize,
    pub heavy_rewrites_detected: bool,
    pub infrastructure_exclusive_locks: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct NaclTelemetryFrame<'a> {
    pub execution_id: Cow<'a, str>,
    pub timestamp_utc: String,
    pub nacl_engine_version: Cow<'a, str>,
    pub environment: Cow<'a, str>,
    pub lineage_epoch_hash: Cow<'a, str>,
    pub compiler_metrics: CompilerSpans,
    pub blast_radius: BlastRadiusMatrix,
    pub reclaimed_bytes: u64,
}

pub struct TelemetryTracker {
    start_time: Instant,
    frontend_done: Option<Instant>,
    sort_done: Option<Instant>,
}

impl TelemetryTracker {
    #[must_use]
    pub fn start() -> Self {
        Self { start_time: Instant::now(), frontend_done: None, sort_done: None }
    }

    pub fn record_frontend_complete(&mut self) {
        self.frontend_done = Some(Instant::now());
    }

    pub fn record_sort_complete(&mut self) {
        self.sort_done = Some(Instant::now());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finalize(
        self,
        execution_id: &str,
        version: &str,
        env: &str,
        epoch: &str,
        risk_level: BlastRadiusLevel,
        risk_score: f64,
        tables_count: usize,
        rewrites: bool,
        locked_entities: Vec<String>,
        reclaimed_bytes: u64,
    ) -> Result<String, serde_json::Error> {
        let now = Instant::now();
        let f_done = self.frontend_done.unwrap_or(now);
        let s_done = self.sort_done.unwrap_or(now);
        let frontend_parse_us = f_done.saturating_duration_since(self.start_time).as_micros();
        let topological_sort_us = s_done.saturating_duration_since(f_done).as_micros();
        let ddl_generation_us = now.saturating_duration_since(s_done).as_micros();
        let total_compilation_us = now.saturating_duration_since(self.start_time).as_micros();

        let frame = NaclTelemetryFrame {
            execution_id: Cow::Borrowed(execution_id),
            timestamp_utc: chrono::Utc::now().to_rfc3339(),
            nacl_engine_version: Cow::Borrowed(version),
            environment: Cow::Borrowed(env),
            lineage_epoch_hash: Cow::Borrowed(epoch),
            compiler_metrics: CompilerSpans {
                frontend_parse_us,
                topological_sort_us,
                ddl_generation_us,
                total_compilation_us,
            },
            blast_radius: BlastRadiusMatrix {
                risk_level,
                risk_score,
                mutated_tables_count: tables_count,
                heavy_rewrites_detected: rewrites,
                infrastructure_exclusive_locks: locked_entities,
            },
            reclaimed_bytes,
        };

        // Serialize cleanly without panicking
        serde_json::to_string_pretty(&frame)
    }
}
