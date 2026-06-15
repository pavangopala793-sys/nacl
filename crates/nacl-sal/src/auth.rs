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

impl JwtClaims {
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.contains(&role.to_string())
    }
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
}

impl SreAdminToken {
    pub fn verify_and_mint(claims: &JwtClaims) -> Option<Self> {
        if claims.roles.contains(&"ROLE_SRE".to_string()) {
            Some(Self(()))
        } else {
            None
        }
    }

    /// WARNING: This forcefully bypasses the cryptographic firewall.
    /// It MUST ONLY be used by the local CLI sandbox connecting to localhost.
    pub const fn forge_for_local_sandbox_only() -> Self {
        Self(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_claims(roles: Vec<&str>) -> JwtClaims {
        JwtClaims {
            sub: "test_user".into(),
            tenant_id: "test_tenant".into(),
            roles: roles.into_iter().map(String::from).collect(),
            exp: 1_000_000_000,
            nbf: 0,
            iss: "test_issuer".into(),
            aud: "test_audience".into(),
        }
    }

    #[test]
    fn test_agent_token_minting() {
        // Valid roles for agent token
        assert!(AgentToken::verify_and_mint(&dummy_claims(vec!["ROLE_AGENT"])).is_some());
        assert!(AgentToken::verify_and_mint(&dummy_claims(vec!["ROLE_SRE"])).is_some());
        assert!(
            AgentToken::verify_and_mint(&dummy_claims(vec!["ROLE_USER", "ROLE_AGENT"])).is_some()
        );

        // Invalid roles
        assert!(AgentToken::verify_and_mint(&dummy_claims(vec!["ROLE_USER"])).is_none());
        assert!(AgentToken::verify_and_mint(&dummy_claims(vec![])).is_none());
    }

    #[test]
    fn test_sre_admin_token_minting() {
        // Valid roles for SRE token
        assert!(SreAdminToken::verify_and_mint(&dummy_claims(vec!["ROLE_SRE"])).is_some());
        assert!(
            SreAdminToken::verify_and_mint(&dummy_claims(vec!["ROLE_AGENT", "ROLE_SRE"])).is_some()
        );

        // Invalid roles
        assert!(SreAdminToken::verify_and_mint(&dummy_claims(vec!["ROLE_AGENT"])).is_none());
        assert!(SreAdminToken::verify_and_mint(&dummy_claims(vec!["ROLE_USER"])).is_none());
        assert!(SreAdminToken::verify_and_mint(&dummy_claims(vec![])).is_none());
    }
}
