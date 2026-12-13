use crate::domain::error::DomainError;
use crate::domain::refresh_token::repository::RefreshTokenRepository;
use crate::domain::user::repository::UserRepository;
use crate::domain::user::vo::UserPlan;
use crate::shared::auth::JwtSecret;
use crate::shared::constants::REFRESH_REUSE_GRACE_SECS;
use crate::usecase::auth::token::{generate_refresh_token, hash_refresh_token, issue_token};
use crate::usecase::error::UsecaseError;

use chrono::Utc;
use std::sync::Arc;

pub struct RefreshTokenInput {
    pub refresh_token: String,
}

pub struct RefreshTokenOutput {
    pub user_id: i64,
    pub access_token: String,
    pub refresh_token: String,
}

#[async_trait::async_trait]
pub trait RefreshTokenUsecase: Send + Sync {
    async fn execute(&self, input: RefreshTokenInput) -> Result<RefreshTokenOutput, UsecaseError>;
}

pub struct RefreshTokenUsecaseImpl<R: UserRepository, RT: RefreshTokenRepository> {
    user_repository: Arc<R>,
    refresh_token_repository: Arc<RT>,
    jwt_secret: JwtSecret,
}

impl<R: UserRepository, RT: RefreshTokenRepository> RefreshTokenUsecaseImpl<R, RT> {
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
impl<R, RT> RefreshTokenUsecase for RefreshTokenUsecaseImpl<R, RT>
where
    R: UserRepository + Send + Sync,
    RT: RefreshTokenRepository + Send + Sync,
{
    async fn execute(&self, input: RefreshTokenInput) -> Result<RefreshTokenOutput, UsecaseError> {
        let token_hash = hash_refresh_token(&input.refresh_token);
        let stored_token = self
            .refresh_token_repository
            .find_by_hash(&token_hash)
            .await
            .map_err(UsecaseError::Repository)?
            .ok_or(UsecaseError::Domain(DomainError::Unauthorized))?;

        if let Some(revoked_at) = stored_token.revoked_at {
            let within_grace =
                Utc::now() - revoked_at < chrono::Duration::seconds(REFRESH_REUSE_GRACE_SECS);
            if !within_grace {
                self.refresh_token_repository
                    .revoke_all_for_user(stored_token.user_id)
                    .await
                    .map_err(UsecaseError::Repository)?;
            }
            return Err(UsecaseError::Domain(DomainError::Unauthorized));
        }

        if stored_token.expires_at <= Utc::now() {
            return Err(UsecaseError::Domain(DomainError::Unauthorized));
        }

        let revoked = self
            .refresh_token_repository
            .revoke_if_active(stored_token.id)
            .await
            .map_err(UsecaseError::Repository)?;
        if !revoked {
            return Err(UsecaseError::Domain(DomainError::Unauthorized));
        }

        let mut user = self
            .user_repository
            .find_by_id(stored_token.user_id)
            .await
            .map_err(UsecaseError::Repository)?
            .ok_or(UsecaseError::Domain(DomainError::UserNotFound))?;

        if user.plan.is_premium() && !user.is_premium() {
            self.user_repository
                .update_plan(user.id, UserPlan::Free, None)
                .await
                .map_err(UsecaseError::Repository)?;
            user.plan = UserPlan::Free;
            user.plan_expires_at = None
        }

        let plan = user.plan.as_str();
        let access_token = issue_token(user.id.value(), &self.jwt_secret, plan)?;
        let new_refresh_token = generate_refresh_token();
        let new_token_hash = hash_refresh_token(&new_refresh_token);
        let expires_at = Utc::now() + chrono::Duration::days(30);

        self.refresh_token_repository
            .create(user.id, new_token_hash, expires_at)
            .await
            .map_err(UsecaseError::Repository)?;

        Ok(RefreshTokenOutput {
            user_id: user.id.value(),
            access_token,
            refresh_token: new_refresh_token,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::refresh_token::RefreshToken;
    use crate::domain::refresh_token::repository::MockRefreshTokenRepository;
    use crate::domain::refresh_token::vo::{RefreshTokenId, TokenHash};
    use crate::domain::user::User;
    use crate::domain::user::repository::MockUserRepository;
    use crate::domain::user::user_auth::UserAuth;
    use crate::domain::user::vo::{Email, UserId, UserName, UserPlan};
    use crate::shared::auth::JwtSecret;
    use crate::usecase::auth::password_crypto::hash_password;
    use chrono::{DateTime, Duration, Utc};
    use std::sync::Arc;

    fn make_usecase(
        user: MockUserRepository,
        rt: MockRefreshTokenRepository,
    ) -> RefreshTokenUsecaseImpl<MockUserRepository, MockRefreshTokenRepository> {
        RefreshTokenUsecaseImpl::new(Arc::new(user), Arc::new(rt), JwtSecret::new("test_secret"))
    }

    fn make_token(revoked_at: Option<DateTime<Utc>>, expires_at: DateTime<Utc>) -> RefreshToken {
        RefreshToken {
            id: RefreshTokenId::new(1),
            user_id: UserId::new(1),
            token_hash: TokenHash::from_hashed("hash"),
            expires_at,
            created_at: Utc::now(),
            revoked_at,
        }
    }

    fn active_token() -> RefreshToken {
        make_token(None, Utc::now() + Duration::days(30))
    }

    fn make_user() -> User {
        let user_id = UserId::new(1);
        let auth = UserAuth::new_password(
            user_id,
            Email::new("alice@example.com".to_string()).unwrap(),
            hash_password("password123").unwrap(),
        );
        User {
            id: user_id,
            name: UserName::new("Alice").unwrap(),
            auth,
            plan: UserPlan::Free,
            plan_expires_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn input() -> RefreshTokenInput {
        RefreshTokenInput {
            refresh_token: "token".to_string(),
        }
    }

    fn is_unauthorized<T>(r: &Result<T, UsecaseError>) -> bool {
        matches!(r, Err(UsecaseError::Domain(DomainError::Unauthorized)))
    }

    #[tokio::test]
    async fn success_rotates_token() {
        let mut user = MockUserRepository::new();
        let mut rt = MockRefreshTokenRepository::new();
        rt.expect_find_by_hash()
            .returning(|_| Ok(Some(active_token())));
        rt.expect_revoke_if_active()
            .times(1)
            .returning(|_| Ok(true));
        rt.expect_create()
            .times(1)
            .returning(|_, _, _| Ok(active_token()));
        user.expect_find_by_id()
            .returning(|_| Ok(Some(make_user())));

        let result = make_usecase(user, rt).execute(input()).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn unknown_token_is_unauthorized() {
        let user = MockUserRepository::new();
        let mut rt = MockRefreshTokenRepository::new();
        rt.expect_find_by_hash().returning(|_| Ok(None));

        let result = make_usecase(user, rt).execute(input()).await;
        assert!(is_unauthorized(&result));
    }

    #[tokio::test]
    async fn expired_token_is_unauthorized() {
        let user = MockUserRepository::new();
        let mut rt = MockRefreshTokenRepository::new();
        rt.expect_find_by_hash()
            .returning(|_| Ok(Some(make_token(None, Utc::now() - Duration::days(1)))));
        // revoke_if_active / revoke_all_for_user は未設定 = 呼ばれたら失敗

        let result = make_usecase(user, rt).execute(input()).await;
        assert!(is_unauthorized(&result));
    }

    #[tokio::test]
    async fn lost_race_is_unauthorized() {
        let user = MockUserRepository::new();
        let mut rt = MockRefreshTokenRepository::new();
        rt.expect_find_by_hash()
            .returning(|_| Ok(Some(active_token())));
        rt.expect_revoke_if_active().returning(|_| Ok(false));
        // create は未設定 = 新トークンが発行されたら失敗

        let result = make_usecase(user, rt).execute(input()).await;
        assert!(is_unauthorized(&result));
    }

    #[tokio::test]
    async fn reuse_within_grace_does_not_revoke_all() {
        let user = MockUserRepository::new();
        let mut rt = MockRefreshTokenRepository::new();
        rt.expect_find_by_hash().returning(|_| {
            Ok(Some(make_token(
                Some(Utc::now() - Duration::seconds(5)),
                Utc::now() + Duration::days(30),
            )))
        });
        // revoke_all_for_user は未設定 = 呼ばれたら失敗

        let result = make_usecase(user, rt).execute(input()).await;
        assert!(is_unauthorized(&result));
    }

    #[tokio::test]
    async fn reuse_after_grace_revokes_all() {
        let user = MockUserRepository::new();
        let mut rt = MockRefreshTokenRepository::new();
        rt.expect_find_by_hash().returning(|_| {
            Ok(Some(make_token(
                Some(Utc::now() - Duration::minutes(5)),
                Utc::now() + Duration::days(30),
            )))
        });
        rt.expect_revoke_all_for_user()
            .times(1)
            .returning(|_| Ok(()));

        let result = make_usecase(user, rt).execute(input()).await;
        assert!(is_unauthorized(&result));
    }

    #[tokio::test]
    async fn expired_premium_is_downgraded_to_free() {
        let mut user = MockUserRepository::new();
        let mut rt = MockRefreshTokenRepository::new();
        rt.expect_find_by_hash()
            .returning(|_| Ok(Some(active_token())));
        rt.expect_revoke_if_active().returning(|_| Ok(true));
        rt.expect_create().returning(|_, _, _| Ok(active_token()));
        user.expect_find_by_id().returning(|_| {
            let mut u = make_user();
            u.plan = UserPlan::Premium;
            u.plan_expires_at = Some(Utc::now() - Duration::days(1));
            Ok(Some(u))
        });
        user.expect_update_plan()
            .withf(|_, plan, exp| *plan == UserPlan::Free && exp.is_none())
            .times(1)
            .returning(|_, _, _| Ok(()));

        let result = make_usecase(user, rt).execute(input()).await;
        assert!(result.is_ok());
    }
}
