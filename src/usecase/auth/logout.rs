use crate::domain::refresh_token::repository::RefreshTokenRepository;
use crate::usecase::auth::token::hash_refresh_token;
use crate::usecase::error::UsecaseError;
use std::sync::Arc;

pub struct LogoutInput {
    pub refresh_token: String,
}

#[async_trait::async_trait]
pub trait LogoutUsecase: Send + Sync {
    async fn execute(&self, input: LogoutInput) -> Result<(), UsecaseError>;
}

pub struct LogoutUsecaseImpl<RT: RefreshTokenRepository> {
    refresh_token_repository: Arc<RT>,
}

impl<RT: RefreshTokenRepository> LogoutUsecaseImpl<RT> {
    pub fn new(refresh_token_repository: Arc<RT>) -> Self {
        Self {
            refresh_token_repository,
        }
    }
}

#[async_trait::async_trait]
impl<RT> LogoutUsecase for LogoutUsecaseImpl<RT>
where
    RT: RefreshTokenRepository + Send + Sync,
{
    async fn execute(&self, input: LogoutInput) -> Result<(), UsecaseError> {
        let token_hash = hash_refresh_token(&input.refresh_token);

        if let Some(stored_token) = self
            .refresh_token_repository
            .find_by_hash(&token_hash)
            .await
            .map_err(UsecaseError::Repository)?
        {
            self.refresh_token_repository
                .revoke_if_active(stored_token.id)
                .await
                .map_err(UsecaseError::Repository)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::refresh_token::RefreshToken;
    use crate::domain::refresh_token::repository::MockRefreshTokenRepository;
    use crate::domain::refresh_token::vo::{RefreshTokenId, TokenHash};
    use crate::domain::user::vo::UserId;
    use chrono::Utc;
    use std::sync::Arc;

    fn make_usecase(
        mock_rt: MockRefreshTokenRepository,
    ) -> LogoutUsecaseImpl<MockRefreshTokenRepository> {
        LogoutUsecaseImpl::new(Arc::new(mock_rt))
    }

    fn make_token() -> RefreshToken {
        RefreshToken {
            id: RefreshTokenId::new(1),
            user_id: UserId::new(1),
            token_hash: TokenHash::from_hashed("hash"),
            expires_at: Utc::now() + chrono::Duration::days(30),
            created_at: Utc::now(),
            revoked_at: None,
        }
    }

    #[tokio::test]
    async fn active_token_is_revoked() {
        let mut mock_rt = MockRefreshTokenRepository::new();
        mock_rt
            .expect_find_by_hash()
            .returning(|_| Ok(Some(make_token())));
        mock_rt
            .expect_revoke_if_active()
            .times(1)
            .returning(|_| Ok(true));

        let result = make_usecase(mock_rt)
            .execute(LogoutInput {
                refresh_token: "t".to_string(),
            })
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn unknown_token_is_ok_and_not_revoked() {
        let mut mock_rt = MockRefreshTokenRepository::new();
        mock_rt.expect_find_by_hash().returning(|_| Ok(None));

        let result = make_usecase(mock_rt)
            .execute(LogoutInput {
                refresh_token: "t".to_string(),
            })
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn already_revoked_is_ok() {
        let mut mock_rt = MockRefreshTokenRepository::new();
        mock_rt
            .expect_find_by_hash()
            .returning(|_| Ok(Some(make_token())));
        mock_rt.expect_revoke_if_active().returning(|_| Ok(false));

        let result = make_usecase(mock_rt)
            .execute(LogoutInput {
                refresh_token: "t".to_string(),
            })
            .await;
        assert!(result.is_ok());
    }
}
