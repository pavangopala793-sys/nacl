#[derive(Debug, serde::Serialize, serde::Deserialize, Clone, PartialEq)]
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
            GovernanceError::InvalidPublicKeyFormat(s) => {
                write!(f, "Invalid public key format: {s}")
            }
            GovernanceError::InvalidSignatureFormat(s) => {
                write!(f, "Invalid signature format: {s}")
            }
            GovernanceError::CryptographicVerificationFailed => {
                write!(f, "Cryptographic verification failed")
            }
            GovernanceError::QuorumNotReached { required, valid_found } => {
                write!(f, "Quorum not reached: required {required}, valid found {valid_found}")
            }
            GovernanceError::MissingRequiredSignatures => write!(f, "Missing required signatures"),
        }
    }
}

impl std::error::Error for GovernanceError {}

impl From<GovernanceError> for LedgerError {
    fn from(err: GovernanceError) -> Self {
        match err {
            GovernanceError::QuorumNotReached { required, valid_found } => {
                LedgerError::GovernanceQuorumViolation { expected: required, actual: valid_found }
            }
            _ => LedgerError::Governance(err.to_string()),
        }
    }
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
