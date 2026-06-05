use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JwtClaims {
    pub sub: String,
    pub tenant_id: String,
    pub roles: Vec<String>,
    pub exp: u64,
    pub nbf: u64,
    pub iss: String,
    pub aud: String,
}

#[derive(Debug, Clone, Copy)]
pub struct AgentToken(());

#[derive(Debug, Clone, Copy)]
pub struct SreAdminToken(());

impl AgentToken {
    pub fn verify_and_mint(claims: &JwtClaims) -> Option<Self> {
        if claims.roles.contains(&"ROLE_AGENT".to_string())
            || claims.roles.contains(&"ROLE_SRE".to_string())
        {
            Some(Self(()))
        } else {
            None
        }
    }
    #[cfg(feature = "insecure-test-bypass")]
    pub const fn bypass_for_cli() -> Self {
        Self(())
    }
}

impl SreAdminToken {
    pub fn verify_and_mint(claims: &JwtClaims) -> Option<Self> {
        if claims.roles.contains(&"ROLE_SRE".to_string()) {
            Some(Self(()))
        } else {
            None
        }
    }
    #[cfg(feature = "insecure-test-bypass")]
    pub const fn bypass_for_cli() -> Self {
        Self(())
    }

    /// ONLY to be used by the system during recovery of cryptographically verified ledgers.
    pub const fn system_recovery_mint() -> Self {
        Self(())
    }
}
