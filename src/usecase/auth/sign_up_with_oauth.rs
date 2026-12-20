use crate::domain::error::DomainError;
use crate::domain::refresh_token;
use crate::domain::refresh_token::repository::RefreshTokenRepository;
use crate::domain::repo_error::RepositoryError;
use crate::domain::user::NewUser;
use crate::domain::user::repository::UserRepository;
use crate::domain::user::vo::{Email, OAuthProvider, ProviderUserId, UserName};
use crate::shared::auth::JwtSecret;
use crate::usecase::auth::token::issue_tokens;
use crate::usecase::error::UsecaseError;

use std::sync::Arc;

pub struct SignUpWithOAuthInput {
    pub provider: OAuthProvider,
    pub provider_user_id: String,
    pub name: String,
    pub email: Option<String>,
}

pub struct SignUpWithOAuthOutput {
    pub user_id: i64,
    pub access_token: String,
    pub refresh_token: String,
    pub is_new_user: bool,
}

#[async_trait::async_trait]
pub trait SignUpWithOAuthUsecase: Send + Sync {
    async fn execute(
        &self,
        input: SignUpWithOAuthInput,
    ) -> Result<SignUpWithOAuthOutput, UsecaseError>;
}

pub struct SignUpWithOAuthUsecaseImpl<R: UserRepository, RT: RefreshTokenRepository> {
    user_repository: Arc<R>,
    refresh_token_repository: Arc<RT>,
    jwt_secret: JwtSecret,
}

impl<R: UserRepository, RT: RefreshTokenRepository> SignUpWithOAuthUsecaseImpl<R, RT> {
    pub fn new(
        user_repository: Arc<R>,
        refresh_token_repository: Arc<RT>,
        jwt_secret: JwtSecret,
    ) -> Self {
        Self {
            user_repository,
            refresh_token_repository,
            jwt_secret,
        }
    }
}

#[async_trait::async_trait]
impl<R, RT> SignUpWithOAuthUsecase for SignUpWithOAuthUsecaseImpl<R, RT>
where
    R: UserRepository + Send + Sync,
    RT: RefreshTokenRepository + Send + Sync,
{
    async fn execute(
        &self,
        input: SignUpWithOAuthInput,
    ) -> Result<SignUpWithOAuthOutput, UsecaseError> {
        let provider_user_id = ProviderUserId::new(input.provider_user_id);

        if let Some(existing) = self
            .user_repository
            .find_by_provider(&input.provider, &provider_user_id)
            .await
            .map_err(UsecaseError::Repository)?
        {
            let (access_token, refresh_token) = issue_tokens(
                existing.id,
                &self.jwt_secret,
                existing.plan.as_str(),
                &*self.refresh_token_repository,
            )
            .await?;

            return Ok(SignUpWithOAuthOutput {
                user_id: existing.id.value(),
                access_token,
                refresh_token,
                is_new_user: false,
            });
        }

        let name = UserName::new(input.name).map_err(UsecaseError::Domain)?;
        let email = input
            .email
            .map(Email::new)
            .transpose()
            .map_err(UsecaseError::Domain)?;
        let provider = input.provider.clone();
        let lookup_id = provider_user_id.clone();
        let new_user = NewUser::new_oauth(name, email, input.provider, provider_user_id);

        let created = match self.user_repository.create(new_user).await {
            Ok(u) => u,
            Err(RepositoryError::Conflict) => {
                let existing = self
                    .user_repository
                    .find_by_provider(&provider, &lookup_id)
                    .await
                    .map_err(UsecaseError::Repository)?
                    .ok_or(UsecaseError::Repository(
                        RepositoryError::NotFoundAfterConflict,
                    ))?;

                let (access_token, refresh_token) = issue_tokens(
                    existing.id,
                    &self.jwt_secret,
                    existing.plan.as_str(),
                    &*self.refresh_token_repository,
                )
                .await?;

                return Ok(SignUpWithOAuthOutput {
                    user_id: existing.id.value(),
                    access_token,
                    refresh_token,
                    is_new_user: false,
                });
            }
            Err(e) => return Err(UsecaseError::Repository(e)),
        };

        let (access_token, refresh_token) = issue_tokens(
            created.id,
            &self.jwt_secret,
            created.plan.as_str(),
            &*self.refresh_token_repository,
        )
        .await?;

        Ok(SignUpWithOAuthOutput {
            user_id: created.id.value(),
            access_token,
            refresh_token,
            is_new_user: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::error::DomainError;
    use crate::domain::refresh_token::RefreshToken;
    use crate::domain::refresh_token::repository::MockRefreshTokenRepository;
    use crate::domain::refresh_token::vo::{RefreshTokenId, TokenHash};
    use crate::domain::user::User;
    use crate::domain::user::vo::{UserId, UserPlan};
    use crate::domain::user::{repository::MockUserRepository, user_auth::UserAuth};
    use chrono::Utc;
    use std::sync::Arc;

    fn make_usecase(
        mock: MockUserRepository,
        mock_rt: MockRefreshTokenRepository,
    ) -> SignUpWithOAuthUsecaseImpl<MockUserRepository, MockRefreshTokenRepository> {
        SignUpWithOAuthUsecaseImpl::new(
            Arc::new(mock),
            Arc::new(mock_rt),
            JwtSecret::new("test_secret"),
        )
    }

    fn to_user(new_user: NewUser, id: i64) -> User {
        let user_id = UserId::new(id);
        User {
            id: user_id,
            name: new_user.name,
            auth: UserAuth {
                user_id,
                auth_method: new_user.auth.method,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            },
            plan: UserPlan::Free,
            plan_expires_at: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    fn make_existing_user() -> User {
        let name = UserName::new("testuser").unwrap();
        let email = Email::new("test@example.com".to_string()).unwrap();
        let provider_user_id = ProviderUserId::new("google_123".to_string());
        let new_user =
            NewUser::new_oauth(name, Some(email), OAuthProvider::Google, provider_user_id);
        to_user(new_user, 1)
    }

    fn make_refresh_token() -> RefreshToken {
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
    async fn new_user_is_created() {
        let mut mock = MockUserRepository::new();
        let mut mock_rt = MockRefreshTokenRepository::new();

        mock.expect_find_by_provider().returning(|_, _| Ok(None));
        mock.expect_create()
            .returning(|new_user| Ok(to_user(new_user, 2)));
        mock_rt
            .expect_create()
            .returning(|_, _, _| Ok(make_refresh_token()));

        let result = make_usecase(mock, mock_rt)
            .execute(SignUpWithOAuthInput {
                provider: OAuthProvider::Google,
                provider_user_id: "google_456".to_string(),
                name: "testuser".to_string(),
                email: Some("test@example.com".to_string()),
            })
            .await
            .unwrap();

        assert_eq!(result.user_id, 2);
        assert!(result.is_new_user);
    }

    #[tokio::test]
    async fn existing_user_logs_in() {
        let mut mock = MockUserRepository::new();
        let mut mock_rt = MockRefreshTokenRepository::new();

        mock.expect_find_by_provider()
            .returning(|_, _| Ok(Some(make_existing_user())));
        mock_rt
            .expect_create()
            .returning(|_, _, _| Ok(make_refresh_token()));

        let result = make_usecase(mock, mock_rt)
            .execute(SignUpWithOAuthInput {
                provider: OAuthProvider::Google,
                provider_user_id: "google_123".to_lowercase(),
                name: "testuser".to_string(),
                email: Some("test@example.com".to_string()),
            })
            .await
            .unwrap();

        assert_eq!(result.user_id, 1);
        assert!(!result.is_new_user);
    }

    #[tokio::test]
    async fn invalid_name() {
        let mut mock = MockUserRepository::new();
        let mock_rt = MockRefreshTokenRepository::new();

        mock.expect_find_by_provider().returning(|_, _| Ok(None));

        let result = make_usecase(mock, mock_rt)
            .execute(SignUpWithOAuthInput {
                provider: OAuthProvider::Google,
                provider_user_id: "google_456".to_string(),
                name: "".to_string(),
                email: Some("test@example.com".to_string()),
            })
            .await;

        assert!(matches!(
            result,
            Err(UsecaseError::Domain(DomainError::InvalidUserName(_)))
        ));
    }
}
