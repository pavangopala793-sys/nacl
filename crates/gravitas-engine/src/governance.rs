use crate::error::{GovernanceError, LedgerError};
use crate::LineageLedger;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use std::collections::HashSet;

pub struct GravitasGovernanceGate;

impl GravitasGovernanceGate {
    /// Evaluates the input signature list against the trusted admin array.
    /// Rejects duplicates, malformed bytes, and weak curve torsion points natively.
    pub fn verify_signature_bundle(
        ledger: &LineageLedger,
        commit_payload: &[u8],
        raw_signatures: Vec<(String, String)>, // (Hex Public Key, Hex Signature)
        requires_auth: bool,
        emergency_bypass_tag: Option<String>,
    ) -> Result<(), LedgerError> {
        if let Some(outage_ticket_id) = emergency_bypass_tag {
            if outage_ticket_id.trim().is_empty() {
                return Err(LedgerError::from(GovernanceError::InvalidPublicKeyFormat(
                    "Break-glass execution aborted: Empty tag".into(),
                )));
            }
            return Err(LedgerError::EmergencyBypassTriggered {
                ticket_id: outage_ticket_id.trim().to_string(),
            });
        }

        if !requires_auth {
            return Ok(());
        }

        let config = &ledger.governance_configuration;
        // Normalize trusted admin keys to lowercase to be case-insensitive
        let trusted_keys: HashSet<String> =
            config.trusted_admin_public_keys.iter().map(|k| k.to_lowercase()).collect();
        let mut verified_count = 0;
        let mut tracked_signers = HashSet::new();
        let mut first_error: Option<GovernanceError> = None;

        for (pk_hex, sig_hex) in raw_signatures {
            // Early break if the required quorum has already been satisfied
            if verified_count >= config.min_signatures_required {
                break;
            }

            let pk_hex_lower = pk_hex.to_lowercase();
            if !trusted_keys.contains(&pk_hex_lower) {
                continue;
            }
            if !tracked_signers.insert(pk_hex_lower) {
                continue;
            }

            let Ok(pk_bytes) = hex::decode(&pk_hex) else {
                if first_error.is_none() {
                    first_error = Some(GovernanceError::InvalidPublicKeyFormat(format!(
                        "Invalid PK: {pk_hex}"
                    )));
                }
                continue;
            };
            let Ok(sig_bytes) = hex::decode(&sig_hex) else {
                if first_error.is_none() {
                    first_error = Some(GovernanceError::InvalidSignatureFormat(format!(
                        "Invalid Sig: {sig_hex}"
                    )));
                }
                continue;
            };

            let Ok(pk_array) = <[u8; 32]>::try_from(pk_bytes) else {
                if first_error.is_none() {
                    first_error =
                        Some(GovernanceError::InvalidPublicKeyFormat("PK must be 32 bytes".into()));
                }
                continue;
            };
            let Ok(sig_array) = <[u8; 64]>::try_from(sig_bytes) else {
                if first_error.is_none() {
                    first_error = Some(GovernanceError::InvalidSignatureFormat(
                        "Sig must be 64 bytes".into(),
                    ));
                }
                continue;
            };

            let Ok(public_key) = VerifyingKey::from_bytes(&pk_array) else {
                if first_error.is_none() {
                    first_error = Some(GovernanceError::InvalidPublicKeyFormat(
                        "Malformed curve point blocked".into(),
                    ));
                }
                continue;
            };
            let signature = Signature::from_bytes(&sig_array);

            if public_key.verify(commit_payload, &signature).is_ok() {
                verified_count = verified_count.saturating_add(1);
            }
        }

        if verified_count < config.min_signatures_required {
            if let Some(err) = first_error {
                return Err(LedgerError::from(err));
            }
            return Err(LedgerError::from(GovernanceError::QuorumNotReached {
                required: config.min_signatures_required,
                valid_found: verified_count,
            }));
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::pedantic
)]
mod tests {
    use super::*;
    use crate::GovernanceConfig;
    use ed25519_dalek::{Signer, SigningKey};
    use rand_core::OsRng;

    fn setup_test_ledger(min_sigs: u32, trusted_keys: Vec<String>) -> LineageLedger {
        LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: min_sigs,
                trusted_admin_public_keys: trusted_keys,
            },
            epochs: Vec::new(),
        }
    }

    #[test]
    fn test_quorum_reaches_consensus() {
        let mut csprng = OsRng;
        let key1 = SigningKey::generate(&mut csprng);
        let key2 = SigningKey::generate(&mut csprng);

        let pk1_hex = hex::encode(key1.verifying_key().to_bytes());
        let pk2_hex = hex::encode(key2.verifying_key().to_bytes());

        let ledger = setup_test_ledger(2, vec![pk1_hex.clone(), pk2_hex.clone()]);
        let payload = b"migration_payload_with_allow_data_loss";

        let sig1_hex = hex::encode(key1.sign(payload).to_bytes());
        let sig2_hex = hex::encode(key2.sign(payload).to_bytes());

        let raw_sigs = vec![(pk1_hex, sig1_hex), (pk2_hex, sig2_hex)];

        let result =
            GravitasGovernanceGate::verify_signature_bundle(&ledger, payload, raw_sigs, true, None);

        assert!(result.is_ok());
    }

    #[test]
    fn test_insufficient_quorum_halts_pipeline() {
        let mut csprng = OsRng;
        let key1 = SigningKey::generate(&mut csprng);
        let key2 = SigningKey::generate(&mut csprng);

        let pk1_hex = hex::encode(key1.verifying_key().to_bytes());
        let pk2_hex = hex::encode(key2.verifying_key().to_bytes());

        let ledger = setup_test_ledger(2, vec![pk1_hex.clone(), pk2_hex.clone()]);
        let payload = b"migration_payload_with_allow_data_loss";

        let sig1_hex = hex::encode(key1.sign(payload).to_bytes());

        let raw_sigs = vec![(pk1_hex, sig1_hex)];

        let result =
            GravitasGovernanceGate::verify_signature_bundle(&ledger, payload, raw_sigs, true, None);

        assert!(matches!(
            result,
            Err(LedgerError::GovernanceQuorumViolation { expected: 2, actual: 1 })
        ));
    }

    #[test]
    fn test_sybil_signature_replication_rejection() {
        let mut csprng = OsRng;
        let key1 = SigningKey::generate(&mut csprng);

        let pk1_hex = hex::encode(key1.verifying_key().to_bytes());

        let ledger = setup_test_ledger(2, vec![pk1_hex.clone()]);
        let payload = b"migration_payload_with_allow_data_loss";

        let sig1_hex = hex::encode(key1.sign(payload).to_bytes());

        let raw_sigs = vec![(pk1_hex.clone(), sig1_hex.clone()), (pk1_hex, sig1_hex)];

        let result =
            GravitasGovernanceGate::verify_signature_bundle(&ledger, payload, raw_sigs, true, None);

        assert!(matches!(
            result,
            Err(LedgerError::GovernanceQuorumViolation { expected: 2, actual: 1 })
        ));
    }

    #[test]
    fn test_subgroup_malleability_torsion_point_abort() {
        let invalid_pk_hex = "7b00000000000000000000000000000000000000000000000000000000000000";
        let ledger = setup_test_ledger(2, vec![invalid_pk_hex.to_string()]);
        let payload = b"migration_payload_with_allow_data_loss";

        let raw_sigs = vec![
            (invalid_pk_hex.to_string(), "00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000".to_string()),
        ];

        let result =
            GravitasGovernanceGate::verify_signature_bundle(&ledger, payload, raw_sigs, true, None);

        assert!(matches!(result, Err(LedgerError::Governance(_))));
    }

    #[test]
    fn test_emergency_bypass_handling() {
        let ledger = setup_test_ledger(2, vec![]);
        let payload = b"migration_payload_with_allow_data_loss";

        let result = GravitasGovernanceGate::verify_signature_bundle(
            &ledger,
            payload,
            vec![],
            true,
            Some("OUTAGE-101".to_string()),
        );

        assert!(matches!(result, Err(LedgerError::EmergencyBypassTriggered { ticket_id: _ })));

        let empty_result = GravitasGovernanceGate::verify_signature_bundle(
            &ledger,
            payload,
            vec![],
            true,
            Some("   ".to_string()),
        );

        assert!(matches!(empty_result, Err(LedgerError::Governance(_))));
    }

    #[test]
    fn test_untrusted_signer_ignored() {
        let mut csprng = OsRng;
        let key1 = SigningKey::generate(&mut csprng);
        let pk1_hex = hex::encode(key1.verifying_key().to_bytes());
        let payload = b"payload";
        let sig1_hex = hex::encode(key1.sign(payload).to_bytes());

        // Setup ledger where pk1 is NOT in trusted keys
        let ledger = setup_test_ledger(1, vec!["untrusted_key_hex".to_string()]);
        let result = GravitasGovernanceGate::verify_signature_bundle(
            &ledger,
            payload,
            vec![(pk1_hex, sig1_hex)],
            true,
            None,
        );
        assert!(matches!(
            result,
            Err(LedgerError::GovernanceQuorumViolation { expected: 1, actual: 0 })
        ));
    }

    #[test]
    fn test_no_auth_required() {
        let ledger = setup_test_ledger(1, vec![]);
        let result = GravitasGovernanceGate::verify_signature_bundle(
            &ledger,
            b"payload",
            vec![],
            false,
            None,
        );
        assert!(result.is_ok());
    }

    #[test]
    fn test_invalid_hex_ignored_and_first_error_preserved() {
        let pk_hex = "0000000000000000000000000000000000000000000000000000000000000000".to_string();
        let ledger = setup_test_ledger(2, vec![pk_hex.clone()]);
        let raw_sigs = vec![(pk_hex, "invalid_hex_sig".to_string())];
        let result = GravitasGovernanceGate::verify_signature_bundle(
            &ledger, b"payload", raw_sigs, true, None,
        );
        match result {
            Err(LedgerError::Governance(msg)) => {
                assert!(msg.contains("Invalid Sig"));
            }
            _ => panic!("Expected Governance error on invalid hex signature"),
        }
    }

    #[test]
    fn test_early_quorum_break() {
        let mut csprng = OsRng;
        let key1 = SigningKey::generate(&mut csprng);
        let key2 = SigningKey::generate(&mut csprng);
        let key3 = SigningKey::generate(&mut csprng);
        let pk1 = hex::encode(key1.verifying_key().to_bytes());
        let pk2 = hex::encode(key2.verifying_key().to_bytes());
        let pk3 = hex::encode(key3.verifying_key().to_bytes());
        let ledger = setup_test_ledger(2, vec![pk1.clone(), pk2.clone(), pk3.clone()]);
        let payload = b"payload";
        let sig1 = hex::encode(key1.sign(payload).to_bytes());
        let sig2 = hex::encode(key2.sign(payload).to_bytes());
        let sig3 = hex::encode(key3.sign(payload).to_bytes());
        let raw_sigs = vec![(pk1, sig1), (pk2, sig2), (pk3, sig3)];
        assert!(GravitasGovernanceGate::verify_signature_bundle(
            &ledger, payload, raw_sigs, true, None
        )
        .is_ok());
    }

    #[test]
    fn test_invalid_hex_pk_and_lengths() {
        let mut csprng = OsRng;
        let valid_key = SigningKey::generate(&mut csprng);
        let valid_pk = hex::encode(valid_key.verifying_key().to_bytes());

        let ledger =
            setup_test_ledger(1, vec!["invalid".to_string(), "00".to_string(), valid_pk.clone()]);
        let payload = b"payload";

        let sig_invalid_hex = "invalid_sig";
        let sig_short = "00";

        let raw_sigs1 = vec![("invalid".to_string(), "00".to_string())];
        assert!(GravitasGovernanceGate::verify_signature_bundle(
            &ledger, payload, raw_sigs1, true, None
        )
        .is_err());

        let raw_sigs2 = vec![("00".to_string(), "00".to_string())];
        assert!(GravitasGovernanceGate::verify_signature_bundle(
            &ledger, payload, raw_sigs2, true, None
        )
        .is_err());

        let raw_sigs3 = vec![(valid_pk.clone(), sig_invalid_hex.to_string())];
        assert!(GravitasGovernanceGate::verify_signature_bundle(
            &ledger, payload, raw_sigs3, true, None
        )
        .is_err());

        let raw_sigs4 = vec![(valid_pk.clone(), sig_short.to_string())];
        assert!(GravitasGovernanceGate::verify_signature_bundle(
            &ledger, payload, raw_sigs4, true, None
        )
        .is_err());

        assert!(GravitasGovernanceGate::verify_signature_bundle(
            &ledger,
            payload,
            vec![],
            true,
            Some("   ".to_string())
        )
        .is_err());
    }
}
