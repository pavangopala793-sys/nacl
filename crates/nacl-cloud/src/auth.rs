use axum::{
    async_trait,
    extract::FromRequestParts,
    http::{request::Parts, StatusCode},
};
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
use nacl_sal::auth::{AgentToken, JwtClaims, SreAdminToken};
use std::sync::Arc;

pub struct AppState {
    pub jwks_key: Arc<DecodingKey>,
}

pub struct SreAdminExtracted(pub SreAdminToken);
pub struct AgentExtracted {
    pub token: AgentToken,
    pub claims: JwtClaims,
}

#[async_trait]
impl<S> FromRequestParts<S> for SreAdminExtracted
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let auth_header = parts
            .headers
            .get("Authorization")
            .and_then(|value| value.to_str().ok())
            .ok_or((StatusCode::UNAUTHORIZED, "Missing Authorization Header"))?;

        if !auth_header.starts_with("Bearer ") {
            return Err((StatusCode::UNAUTHORIZED, "Invalid Token Format"));
        }
        let token = &auth_header[7..];

        let secret = std::env::var("API_TOKEN")
            .unwrap_or_else(|_| "dummy-secret-token-for-local-dev-only-32bytes+".to_string());
        let decoding_key = DecodingKey::from_secret(secret.as_bytes());

        let mut validation = Validation::new(Algorithm::HS256);
        validation.validate_exp = true;
        validation.validate_nbf = true;
        validation.set_audience(&["nacl-cloud-production"]);

        let token_data = decode::<JwtClaims>(token, &decoding_key, &validation)
            .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid or Expired Token"))?;

        let zst = SreAdminToken::verify_and_mint(&token_data.claims)
            .ok_or((StatusCode::FORBIDDEN, "Privilege Escalation Denied: SRE Role Required"))?;

        Ok(Self(zst))
    }
}

#[async_trait]
impl<S> FromRequestParts<S> for AgentExtracted
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let auth_header = parts
            .headers
            .get("Authorization")
            .and_then(|value| value.to_str().ok())
            .ok_or((StatusCode::UNAUTHORIZED, "Missing Authorization Header"))?;

        if !auth_header.starts_with("Bearer ") {
            return Err((StatusCode::UNAUTHORIZED, "Invalid Token Format"));
        }
        let token = &auth_header[7..];

        let secret = std::env::var("API_TOKEN")
            .unwrap_or_else(|_| "dummy-secret-token-for-local-dev-only-32bytes+".to_string());
        let decoding_key = DecodingKey::from_secret(secret.as_bytes());

        let mut validation = Validation::new(Algorithm::HS256);
        validation.validate_exp = true;
        validation.validate_nbf = true;
        validation.set_audience(&["nacl-cloud-production"]);

        let token_data = decode::<JwtClaims>(token, &decoding_key, &validation)
            .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid or Expired Token"))?;

        let zst = AgentToken::verify_and_mint(&token_data.claims)
            .ok_or((StatusCode::FORBIDDEN, "Privilege Escalation Denied: Agent Role Required"))?;

        Ok(Self { token: zst, claims: token_data.claims })
    }
}
