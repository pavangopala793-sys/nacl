#[derive(Debug, serde::Serialize, serde::Deserialize, Clone, PartialEq)]
pub enum GovernanceError {
    InvalidPublicKeyFormat(String),
    InvalidSignatureFormat(String),
    CryptographicVerificationFailed,
    QuorumNotReached { required: u32, valid_found: u32 },
    MissingRequiredSignatures,
}

#[derive(Debug, Clone, PartialEq)]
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
}

impl std::fmt::Display for LedgerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LedgerError::FileNotFound => write!(f, "Ledger file not found"),
            LedgerError::IoError(s) => write!(f, "I/O Error: {s}"),
            LedgerError::SerializationError(s) => write!(f, "Serialization Error: {s}"),
            LedgerError::CryptographicMismatchedChain(s) => {
                write!(f, "Cryptographic Chain Mismatch: {s}")
            }
            LedgerError::InvalidEpochSequence(s) => write!(f, "Invalid Epoch Sequence: {s}"),
            LedgerError::Other(s) => write!(f, "Error: {s}"),
            LedgerError::Governance(s) => write!(f, "Governance Error: {s}"),
            LedgerError::GovernanceQuorumViolation { expected, actual } => {
                write!(
                    f,
                    "Governance Quorum Violation: Expected {expected} valid signatures, but only found {actual}"
                )
            }
            LedgerError::EmergencyBypassTriggered { ticket_id } => {
                write!(f, "Emergency Bypass Triggered: Outage Ticket {ticket_id}")
            }
        }
    }
}

impl std::error::Error for LedgerError {}
