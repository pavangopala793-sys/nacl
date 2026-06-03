#[derive(Debug, serde::Serialize, serde::Deserialize, Clone, PartialEq, Eq)]
pub enum GovernanceError {
    InvalidPublicKeyFormat(String),
    InvalidSignatureFormat(String),
    CryptographicVerificationFailed,
    QuorumNotReached { required: u32, valid_found: u32 },
    MissingRequiredSignatures,
}

impl std::fmt::Display for GovernanceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPublicKeyFormat(s) => {
                write!(f, "Invalid public key format: {s}")
            }
            Self::InvalidSignatureFormat(s) => {
                write!(f, "Invalid signature format: {s}")
            }
            Self::CryptographicVerificationFailed => {
                write!(f, "Cryptographic verification failed")
            }
            Self::QuorumNotReached { required, valid_found } => {
                write!(f, "Quorum not reached: required {required}, valid found {valid_found}")
            }
            Self::MissingRequiredSignatures => write!(f, "Missing required signatures"),
        }
    }
}

impl std::error::Error for GovernanceError {}

impl From<GovernanceError> for LedgerError {
    fn from(err: GovernanceError) -> Self {
        match err {
            GovernanceError::QuorumNotReached { required, valid_found } => {
                Self::GovernanceQuorumViolation { expected: required, actual: valid_found }
            }
            _ => Self::Governance(err.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerError {
    FileNotFound,
    IoError(String),
    SerializationError(String),
    CryptographicMismatchedChain(String),
    InvalidEpochSequence(String),
    Other(String),
    Governance(String),
    GovernanceQuorumViolation { expected: u32, actual: u32 },
    EmergencyBypassTriggered { ticket_id: String },
    RollbackExpired { ticket_id: String, expired_at: i64 },
}

impl std::fmt::Display for LedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FileNotFound => write!(f, "Ledger file not found"),
            Self::IoError(s) => write!(f, "I/O Error: {s}"),
            Self::SerializationError(s) => write!(f, "Serialization Error: {s}"),
            Self::CryptographicMismatchedChain(s) => {
                write!(f, "Cryptographic Chain Mismatch: {s}")
            }
            Self::InvalidEpochSequence(s) => write!(f, "Invalid Epoch Sequence: {s}"),
            Self::Other(s) => write!(f, "Error: {s}"),
            Self::Governance(s) => write!(f, "Governance Error: {s}"),
            Self::GovernanceQuorumViolation { expected, actual } => {
                write!(
                    f,
                    "Governance Quorum Violation: Expected {expected} valid signatures, but only found {actual}"
                )
            }
            Self::EmergencyBypassTriggered { ticket_id } => {
                write!(f, "Emergency Bypass Triggered: Outage Ticket {ticket_id}")
            }
            Self::RollbackExpired { ticket_id, expired_at } => {
                write!(f, "Rollback Expired: Outage Ticket {ticket_id} has expired at {expired_at}")
            }
        }
    }
}

impl std::error::Error for LedgerError {}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::pedantic
)]
mod error_tests {
    use super::*;

    #[test]
    fn test_error_displays() {
        let ge1 = GovernanceError::InvalidPublicKeyFormat("pk".into());
        let ge2 = GovernanceError::InvalidSignatureFormat("sig".into());
        let ge3 = GovernanceError::CryptographicVerificationFailed;
        let ge4 = GovernanceError::QuorumNotReached { required: 3, valid_found: 1 };
        let ge5 = GovernanceError::MissingRequiredSignatures;

        assert!(ge1.to_string().contains("Invalid public key format"));
        assert!(ge2.to_string().contains("Invalid signature format"));
        assert!(ge3.to_string().contains("Cryptographic verification failed"));
        assert!(ge4.to_string().contains("Quorum not reached"));
        assert!(ge5.to_string().contains("Missing required signatures"));

        let le1 = LedgerError::FileNotFound;
        let le2 = LedgerError::IoError("io".into());
        let le3 = LedgerError::SerializationError("ser".into());
        let le4 = LedgerError::CryptographicMismatchedChain("mismatch".into());
        let le5 = LedgerError::InvalidEpochSequence("seq".into());
        let le6 = LedgerError::Other("other".into());
        let le7 = LedgerError::Governance("gov".into());
        let le8 = LedgerError::GovernanceQuorumViolation { expected: 3, actual: 1 };
        let le9 = LedgerError::EmergencyBypassTriggered { ticket_id: "ticket".into() };

        assert!(le1.to_string().contains("file not found"));
        assert!(le2.to_string().contains("I/O Error"));
        assert!(le3.to_string().contains("Serialization Error"));
        assert!(le4.to_string().contains("Cryptographic Chain Mismatch"));
        assert!(le5.to_string().contains("Invalid Epoch Sequence"));
        assert!(le6.to_string().contains("Error: other"));
        assert!(le7.to_string().contains("Governance Error"));
        assert!(le8.to_string().contains("Governance Quorum Violation"));
        assert!(le9.to_string().contains("Emergency Bypass Triggered"));

        let _ = le1;
        let _ = ge1;
    }

    #[test]
    fn test_error_conversions() {
        let ge1 = GovernanceError::InvalidPublicKeyFormat("pk".into());
        let ge2 = GovernanceError::QuorumNotReached { required: 3, valid_found: 1 };

        let le1: LedgerError = ge1.into();
        let le2: LedgerError = ge2.into();

        assert!(matches!(le1, LedgerError::Governance(_)));
        assert!(matches!(le2, LedgerError::GovernanceQuorumViolation { .. }));
    }
}
