use crate::error::LedgerError;
use crate::LineageLedger;

pub struct BreakGlassScheduler;

impl BreakGlassScheduler {
    /// Memory-safe extraction of emergency bypass tokens using zero-allocation window tracking.
    #[must_use]
    pub fn extract_bypass_tag(source: &str) -> Option<String> {
        let pattern = "@break_glass_emergency_bypass";
        let idx = source.find(pattern)?;
        let remaining_text = source.get(idx..)?;
        let line_end = remaining_text.find('\n').unwrap_or(remaining_text.len());
        let current_line = remaining_text.get(..line_end)?;
        let assign_char_idx = current_line.find('=')?;
        let assign_char_idx_plus_1 = assign_char_idx.checked_add(1)?;
        let value_part = current_line.get(assign_char_idx_plus_1..)?;
        let quote_start = value_part.find('"')?;
        let quote_start_plus_1 = quote_start.checked_add(1)?;
        let remaining_value = value_part.get(quote_start_plus_1..)?;
        let quote_end = remaining_value.find('"')?;
        let target_str = remaining_value.get(..quote_end)?;
        if target_str.trim().is_empty() {
            None
        } else {
            Some(target_str.trim().to_string())
        }
    }

    pub fn verify_temporal_bounds(ledger: &LineageLedger) -> Result<(), LedgerError> {
        let current_time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        for epoch in &ledger.epochs {
            if let Some(ref bypass) = epoch.emergency_bypass {
                if !bypass.is_resolved && current_time > bypass.review_deadline {
                    return Err(LedgerError::RollbackExpired {
                        ticket_id: bypass.outage_ticket_id.clone(),
                        expired_at: bypass.review_deadline,
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::pedantic
)]
mod tests {
    use super::*;
    use crate::{EmergencyBypassMetadata, Epoch, GovernanceConfig};
    use std::collections::BTreeMap;

    #[test]
    fn test_extract_bypass_tag_isolated() {
        // Scenario 1: standard extraction
        assert_eq!(
            BreakGlassScheduler::extract_bypass_tag(
                "@break_glass_emergency_bypass = \"OUTAGE-101\""
            ),
            Some("OUTAGE-101".to_string())
        );

        // Scenario 2: multiline extraction
        let source =
            "some comment\n@break_glass_emergency_bypass = \"OUTAGE-102\"\ntable \"users\" {}";
        assert_eq!(BreakGlassScheduler::extract_bypass_tag(source), Some("OUTAGE-102".to_string()));

        // Scenario 3: line-bounded isolation invariant
        let source_malformed = "@break_glass_emergency_bypass\ntable_name = \"users\"";
        assert_eq!(BreakGlassScheduler::extract_bypass_tag(source_malformed), None);
    }

    #[test]
    fn test_verify_temporal_bounds() {
        let mut ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 1,
                trusted_admin_public_keys: vec!["key".to_string()],
            },
            epochs: vec![Epoch {
                id: 0,
                timestamp: 100,
                parent_hash: "genesis".to_string(),
                schema_hash: "hash".to_string(),
                author_metadata: "orchestrator".to_string(),
                rename_mappings: vec![],
                passthrough_entities: BTreeMap::new(),
                emergency_bypass: Some(EmergencyBypassMetadata {
                    outage_ticket_id: "OUTAGE-101".to_string(),
                    timestamp: 100,
                    review_deadline: 200, // expired deadline
                    is_resolved: false,
                }),
            }],
        };

        // 1. Should fail because deadline (200) has expired relative to current system time
        let res = BreakGlassScheduler::verify_temporal_bounds(&ledger);
        assert!(res.is_err());
        let is_rollback_expired = matches!(res, Err(LedgerError::RollbackExpired { ref ticket_id, expired_at }) if ticket_id == "OUTAGE-101" && expired_at == 200);
        assert!(is_rollback_expired);

        // 2. Should pass if resolved
        if let Some(epoch) = ledger.epochs.get_mut(0) {
            if let Some(ref mut bypass) = epoch.emergency_bypass {
                bypass.is_resolved = true;
            }
        }
        assert!(BreakGlassScheduler::verify_temporal_bounds(&ledger).is_ok());

        // 3. Should pass if deadline is in the far future
        let far_future = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64
            + 100_000;

        if let Some(epoch) = ledger.epochs.get_mut(0) {
            if let Some(ref mut bypass) = epoch.emergency_bypass {
                bypass.is_resolved = false;
                bypass.review_deadline = far_future;
            }
        }
        assert!(BreakGlassScheduler::verify_temporal_bounds(&ledger).is_ok());

        assert!(BreakGlassScheduler::extract_bypass_tag("@breakglass(ticket=\"  \")").is_none());
    }

    #[test]
    fn test_error_displays_more() {
        let err1 = LedgerError::EmergencyBypassTriggered { ticket_id: "T123".to_string() };
        assert_eq!(err1.to_string(), "Emergency Bypass Triggered: Outage Ticket T123");
        
        let err2 = LedgerError::RollbackExpired { ticket_id: "T123".to_string(), expired_at: 1000 };
        assert_eq!(err2.to_string(), "Rollback Expired: Outage Ticket T123 has expired at 1000");
    }
}
