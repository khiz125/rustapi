use crate::domain::error::DomainError;
use crate::domain::refresh_token::repository::RefreshTokenRepository;
use crate::domain::user::repository::UserRepository;
use crate::domain::user::user_auth::AuthMethod;
use crate::domain::user::vo::UserId;
use crate::usecase::auth::password_crypto::{hash_password, verify_password};
use crate::usecase::error::UsecaseError;
use std::sync::Arc;

pub struct UpdatePasswordInput {
    pub user_id: i64,
    pub current_password: String,
    pub new_password: String,
}

#[async_trait::async_trait]
pub trait UpdatePasswordUsecase: Send + Sync {
    async fn execute(&self, input: UpdatePasswordInput) -> Result<(), UsecaseError>;
}

pub struct UpdatePasswordUsecaseImpl<R: UserRepository, RT: RefreshTokenRepository> {
    user_repository: Arc<R>,
    refresh_token_repository: Arc<RT>,
}

impl<R: UserRepository, RT: RefreshTokenRepository> UpdatePasswordUsecaseImpl<R, RT> {
    pub fn new(user_repository: Arc<R>, refresh_token_repository: Arc<RT>) -> Self {
        Self {
            user_repository,
            refresh_token_repository,
        }
    }
}

#[async_trait::async_trait]
impl<R, RT> UpdatePasswordUsecase for UpdatePasswordUsecaseImpl<R, RT>
where
    R: UserRepository + Send + Sync,
    RT: RefreshTokenRepository + Send + Sync,
{
    async fn execute(&self, input: UpdatePasswordInput) -> Result<(), UsecaseError> {
        let user_id = UserId::new(input.user_id);

        let mut user = self
            .user_repository
            .find_by_id(user_id)
            .await
            .map_err(UsecaseError::Repository)?
            .ok_or(UsecaseError::Domain(DomainError::UserNotFound))?;

        let current_hash = match &user.auth.auth_method {
            AuthMethod::Password { password_hash, .. } => password_hash.value().to_string(),
            AuthMethod::OAuth { .. } | AuthMethod::MobileDevice { .. } => {
                return Err(UsecaseError::Domain(DomainError::NotPasswordAuthUser));
            }
        };

        verify_password(&input.current_password, &current_hash)?;

        let new_hash = hash_password(&input.new_password)?;

        user.auth
            .change_password(new_hash)
            .map_err(UsecaseError::Domain)?;

        self.user_repository
            .save_auth(&user.auth)
            .await
            .map_err(UsecaseError::Repository)?;

        self.refresh_token_repository
            .revoke_all_for_user(user_id)
            .await
            .map_err(UsecaseError::Repository)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::refresh_token::repository::MockRefreshTokenRepository;
    use crate::domain::repo_error::RepositoryError;
    use crate::domain::user::User;
    use crate::domain::user::repository::MockUserRepository;
    use crate::domain::user::user_auth::UserAuth;
    use crate::domain::user::vo::{
        Email, OAuthProvider, ProviderUserId, UserId, UserName, UserPlan,
    };
    use crate::usecase::auth::password_crypto::hash_password;
    use std::sync::Arc;

    fn make_usecase(
        mock: MockUserRepository,
        mock_rt: MockRefreshTokenRepository,
    ) -> UpdatePasswordUsecaseImpl<MockUserRepository, MockRefreshTokenRepository> {
        UpdatePasswordUsecaseImpl::new(Arc::new(mock), Arc::new(mock_rt))
    }

    fn make_user(raw_password: &str) -> User {
        let user_id = UserId::new(1);
        let name = UserName::new("testname").unwrap();
        let email = Email::new("test@example.com".to_string()).unwrap();
        let plan = UserPlan::Free;
        let password_hash = hash_password(raw_password).unwrap();
        let auth = UserAuth::new_password(user_id, email, password_hash);
        User::new(user_id, name, auth, plan)
    }

    fn make_oauth_user() -> User {
        let user_id = UserId::new(1);
        let email = Email::new("test@example.com".to_string()).unwrap();
        let name = UserName::new("oauth_user").unwrap();
        let plan = UserPlan::Free;
        let provider_user_id = ProviderUserId::new("google_user".to_string());
        let auth = UserAuth::new_oauth(
            user_id,
            Some(email),
            OAuthProvider::Google,
            provider_user_id,
        );
        User::new(user_id, name, auth, plan)
    }

    #[tokio::test]
    async fn success() {
        let mut mock = MockUserRepository::new();
        let mut mock_rt = MockRefreshTokenRepository::new();
        mock.expect_find_by_id()
            .returning(|_| Ok(Some(make_user("password123"))));
        mock.expect_save_auth().returning(|_| Ok(()));
        mock_rt
            .expect_revoke_all_for_user()
            .times(1)
            .returning(|_| Ok(()));

        let result = make_usecase(mock, mock_rt)
            .execute(UpdatePasswordInput {
                user_id: 1,
                current_password: "password123".to_string(),
                new_password: "password456".to_string(),
            })
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn user_not_found() {
        let mut mock = MockUserRepository::new();
        let mock_rt = MockRefreshTokenRepository::new();
        mock.expect_find_by_id().returning(|_| Ok(None));
        // save_auth と revoke_all_for_user は未設定 = 呼ばれたら失敗

        let result = make_usecase(mock, mock_rt)
            .execute(UpdatePasswordInput {
                user_id: 1,
                current_password: "password123".to_string(),
                new_password: "newpassword456".to_string(),
            })
            .await;

        assert!(matches!(
            result,
            Err(UsecaseError::Domain(DomainError::UserNotFound))
        ));
    }

    #[tokio::test]
    async fn incorrect_password() {
        let mut mock = MockUserRepository::new();
        let mock_rt = MockRefreshTokenRepository::new();
        mock.expect_find_by_id()
            .returning(|_| Ok(Some(make_user("password123"))));

        let result = make_usecase(mock, mock_rt)
            .execute(UpdatePasswordInput {
                user_id: 1,
                current_password: "wrong_pssword".to_string(),
                new_password: "new_password".to_string(),
            })
            .await;

        assert!(matches!(
            result,
            Err(UsecaseError::Domain(DomainError::IncorrectPassword))
        ));
    }

    #[tokio::test]
    async fn oauth_user_cannot_update_password() {
        let mut mock = MockUserRepository::new();
        let mock_rt = MockRefreshTokenRepository::new();
        mock.expect_find_by_id()
            .returning(|_| Ok(Some(make_oauth_user())));

        let result = make_usecase(mock, mock_rt)
            .execute(UpdatePasswordInput {
                user_id: 1,
                current_password: "pass".to_string(),
                new_password: "new_pass".to_string(),
            })
            .await;

        assert!(matches!(
            result,
            Err(UsecaseError::Domain(DomainError::NotPasswordAuthUser))
        ));
    }

    #[tokio::test]
    async fn revoke_failure_is_propagated() {
        let mut mock = MockUserRepository::new();
        let mut mock_rt = MockRefreshTokenRepository::new();
        mock.expect_find_by_id()
            .returning(|_| Ok(Some(make_user("password123"))));
        mock.expect_save_auth().returning(|_| Ok(()));
        mock_rt
            .expect_revoke_all_for_user()
            .times(1)
            .returning(|_| Err(RepositoryError::DatabaseError(String::new())));

        let result = make_usecase(mock, mock_rt)
            .execute(UpdatePasswordInput {
                user_id: 1,
                current_password: "password123".to_string(),
                new_password: "newpassword456".to_string(),
            })
            .await;

        assert!(matches!(
            result,
            Err(UsecaseError::Repository(RepositoryError::DatabaseError(_)))
        ));
    }
}
