use crate::domain::refresh_token::repository::RefreshTokenRepository;
use crate::domain::refresh_token::vo::TokenHash;
use crate::domain::user::vo::UserId;
use crate::shared::auth::{Claims, JwtSecret};
use crate::shared::constants::{ACCESS_TOKEN_TTL_SECS, REFRESH_TOKEN_TTL_DAYS};
use crate::usecase::error::UsecaseError;

use jsonwebtoken::{EncodingKey, Header, encode};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn issue_token(user_id: i64, secret: &JwtSecret, plan: &str) -> Result<String, UsecaseError> {
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| UsecaseError::Token(e.to_string()))?
        .as_secs()
        + ACCESS_TOKEN_TTL_SECS;

    let claims = Claims {
        sub: user_id,
        exp,
        plan: plan.to_string(),
    };

    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| UsecaseError::Token(e.to_string()))
}

pub async fn issue_tokens<RT: RefreshTokenRepository>(
    user_id: UserId,
    jwt_secret: &JwtSecret,
    plan: &str,
    refresh_token_repository: &RT,
) -> Result<(String, String), UsecaseError> {
    let access_token = issue_token(user_id.value(), jwt_secret, plan)?;
    let refresh_token = generate_refresh_token();
    let token_hash = hash_refresh_token(&refresh_token);
    let expires_at = chrono::Utc::now() + chrono::Duration::days(REFRESH_TOKEN_TTL_DAYS);

    refresh_token_repository
        .create(user_id, token_hash, expires_at)
        .await
        .map_err(UsecaseError::Repository)?;

    Ok((access_token, refresh_token))
}

pub fn generate_refresh_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn hash_refresh_token(token: &str) -> TokenHash {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let result = hasher.finalize();
    TokenHash::from_hashed(hex::encode(result))
}
