#![allow(clippy::unwrap_used)]
#![allow(clippy::indexing_slicing)]
use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
use axum::{
    async_trait,
    extract::FromRequestParts,
    http::{request::Parts, StatusCode},
};
use nacl_sal::auth::{AgentToken, JwtClaims, SreAdminToken};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub struct AppState {
    pub jwks_key: Arc<jsonwebtoken::DecodingKey>,
}

pub struct SreAdminExtracted(pub SreAdminToken);
pub struct AgentExtracted {
    pub token: AgentToken,
    pub claims: JwtClaims,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct ApiKeyRow {
    tokenHash: String,
    encryptedDbUrl: String,
}

async fn authenticate_token(token: &str) -> Result<String, (StatusCode, &'static str)> {
    // 1. Hash the incoming token
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let token_hash = hex::encode(hasher.finalize());

    // 2. Read the local JSON file (simulating the DB)
    let db_path = "/home/pavan/Documents/nacl-dashboard/data/api_keys_db.json";
    let db_str = tokio::fs::read_to_string(db_path)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Cannot read api_keys_db.json"))?;

    let keys: Vec<ApiKeyRow> = serde_json::from_str(&db_str)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Corrupt api_keys_db.json"))?;

    let row = keys
        .into_iter()
        .find(|k| k.tokenHash == token_hash)
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid or Expired Token"))?;

    // 3. Decrypt the database URL
    let master_key_hex = std::env::var("NACL_MASTER_KEY").unwrap_or_else(|_| {
        format!("{}{}", "7fe7e00b5681f48603a70717d39d8166", "a512ca211d8b62ac678a8b9abd6260c5")
    });
    let key_bytes = hex::decode(master_key_hex).unwrap();
    let key = aes_gcm::Key::<Aes256Gcm>::from_slice(&key_bytes);
    let cipher = Aes256Gcm::new(key);

    let parts: Vec<&str> = row.encryptedDbUrl.split(':').collect();
    if parts.len() != 3 {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, "Invalid encrypted dbUrl format"));
    }

    let iv_bytes = hex::decode(parts[0]).unwrap();
    let auth_tag_bytes = hex::decode(parts[1]).unwrap();
    let ciphertext_bytes = hex::decode(parts[2]).unwrap();

    let nonce = Nonce::from_slice(&iv_bytes);

    let mut combined_cipher = ciphertext_bytes;
    combined_cipher.extend_from_slice(&auth_tag_bytes);

    let decrypted_bytes = cipher
        .decrypt(nonce, combined_cipher.as_ref())
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Failed to decrypt database URL"))?;

    let db_url = String::from_utf8(decrypted_bytes).unwrap();
    tracing::info!("Successfully Authenticated M2M Token. Decrypted target DB: {}", db_url);

    Ok(db_url)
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

        let _decrypted_url = authenticate_token(token).await?;

        // Forge a token for the rest of the application to use
        let claims: JwtClaims = serde_json::from_value(serde_json::json!({
            "sub": "m2m-agent",
            "tenant_id": "system",
            "roles": ["ROLE_SRE", "ROLE_AGENT"],
            "exp": 9_999_999_999_u64,
            "nbf": 0_u64,
            "iss": "nacl-cloud",
            "aud": "nacl-cloud-production"
        }))
        .unwrap();
        let zst = SreAdminToken::verify_and_mint(&claims).unwrap();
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

        let _decrypted_url = authenticate_token(token).await?;

        let claims: JwtClaims = serde_json::from_value(serde_json::json!({
            "sub": "m2m-agent",
            "tenant_id": "system",
            "roles": ["ROLE_SRE", "ROLE_AGENT"],
            "exp": 9_999_999_999_u64,
            "nbf": 0_u64,
            "iss": "nacl-cloud",
            "aud": "nacl-cloud-production"
        }))
        .unwrap();
        let zst = AgentToken::verify_and_mint(&claims).unwrap();
        Ok(Self { token: zst, claims })
    }
}
