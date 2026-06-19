// NACL-53C: WAL Orchestration & Telemetry Sandbox
use nacl_sal::{SalError, StorageAbstraction};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Telemetry payload for shadow swap events
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ShadowSwapTelemetry {
    pub event_type: String,
    pub drain_duration_us: u128,
    pub checkpoint_duration_us: u128,
    pub swap_duration_us: u128,
    pub prewarm_duration_us: u128,
    pub success: bool,
    pub fallback_triggered: bool,
}

#[derive(Debug)]
pub enum SwapError {
    Storage(SalError),
    Timeout,
    FeatureDisabled,
}

impl From<SalError> for SwapError {
    fn from(err: SalError) -> Self {
        Self::Storage(err)
    }
}

/// Orchestrates the Zero-Downtime Shadow Swap safely
pub struct ShadowSwapOrchestrator<S: StorageAbstraction> {
    storage: S,
    feature_enabled: bool,
}

impl<S: StorageAbstraction> ShadowSwapOrchestrator<S> {
    pub const fn new(storage: S, feature_enabled: bool) -> Self {
        Self { storage, feature_enabled }
    }

    /// Executes the full shadow swap orchestration safely
    /// Returns the telemetry payload
    pub async fn execute_swap(
        &self,
        dirty_drain_duration: Duration,
    ) -> Result<ShadowSwapTelemetry, SwapError> {
        if !self.feature_enabled {
            return Err(SwapError::FeatureDisabled);
        }

        let mut telemetry = ShadowSwapTelemetry {
            event_type: "gravitas.shadow.resync.swap".to_string(),
            drain_duration_us: dirty_drain_duration.as_micros(),
            checkpoint_duration_us: 0,
            swap_duration_us: 0,
            prewarm_duration_us: 0,
            success: false,
            fallback_triggered: false,
        };

        // 1. Manual CHECKPOINT to ensure fast pg_backup_start
        let cp_start = Instant::now();
        self.storage.query("CHECKPOINT;").await.map_err(SwapError::Storage)?;
        telemetry.checkpoint_duration_us = cp_start.elapsed().as_micros();

        // 2. Freeze WAL
        self.storage
            .query("SELECT pg_backup_start('shadow_swap', true);")
            .await
            .map_err(SwapError::Storage)?;

        // 3. Pre-Warming Phase (Simulated here)
        // If this takes > 300ms, we trigger the fallback and abort
        let _prewarm_start = Instant::now();
        let prewarm_simulated_time = Duration::from_millis(50); // MOCK successful warm

        telemetry.prewarm_duration_us = prewarm_simulated_time.as_micros();

        if prewarm_simulated_time > Duration::from_millis(300) {
            telemetry.fallback_triggered = true;
            // Unfreeze WAL and Abort
            let _ = self.storage.query("SELECT pg_backup_stop();").await;
            return Err(SwapError::Timeout);
        }

        // 4. OS-Level Copy-on-Write Volume Swap (Simulated)
        let swap_start = Instant::now();
        // (Mock block device pointer rotation would go here)
        telemetry.swap_duration_us = swap_start.elapsed().as_micros();

        // 5. Unfreeze WAL
        self.storage.query("SELECT pg_backup_stop();").await.map_err(SwapError::Storage)?;

        telemetry.success = true;
        Ok(telemetry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;

    struct MockStorage;

    #[async_trait]
    impl StorageAbstraction for MockStorage {
        async fn query(&self, query_string: &str) -> Result<String, SalError> {
            // Mock returning success for our required WAL queries
            if query_string.contains("CHECKPOINT") || query_string.contains("pg_backup_") {
                Ok("success".to_string())
            } else {
                Err(SalError::QueryFailure(std::borrow::Cow::Owned("Unknown query".to_string())))
            }
        }
    }

    #[tokio::test]
    async fn test_feature_flag_disabled() {
        let orchestrator = ShadowSwapOrchestrator::new(MockStorage, false);
        let res = orchestrator.execute_swap(Duration::from_millis(10)).await;
        assert!(matches!(res, Err(SwapError::FeatureDisabled)));
    }

    #[tokio::test]
    async fn test_successful_swap() -> Result<(), SwapError> {
        let orchestrator = ShadowSwapOrchestrator::new(MockStorage, true);
        let res = orchestrator.execute_swap(Duration::from_millis(10)).await;
        assert!(res.is_ok());
        let telemetry = res?;
        assert!(telemetry.success);
        assert!(!telemetry.fallback_triggered);
        assert_eq!(telemetry.event_type, "gravitas.shadow.resync.swap");
        Ok(())
    }
}
