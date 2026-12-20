use crate::domain::refresh_token::repository::RefreshTokenRepository;
use crate::domain::repo_error::RepositoryError;
use crate::domain::user::new_user::NewUser;
use crate::domain::user::repository::UserRepository;
use crate::domain::user::vo::{DeviceId, UserName};
use crate::shared::auth::JwtSecret;
use crate::usecase::auth::token::{generate_refresh_token, hash_refresh_token, issue_tokens};
use crate::usecase::error::UsecaseError;

use chrono::Utc;
use std::sync::Arc;

pub struct SignUpWithMobileDeviceInput {
    pub device_id: String,
    pub name: Option<String>,
}

pub struct SignUpWithMobileDeviceOutput {
    pub user_id: i64,
    pub access_token: String,
    pub refresh_token: String,
    pub is_new_user: bool,
}

#[async_trait::async_trait]
pub trait SignUpWithMobileDeviceUsecase: Send + Sync {
    async fn execute(
        &self,
        input: SignUpWithMobileDeviceInput,
    ) -> Result<SignUpWithMobileDeviceOutput, UsecaseError>;
}

pub struct SignUpWithMobileDeviceUsecaseImpl<R: UserRepository, RT: RefreshTokenRepository> {
    user_repository: Arc<R>,
    refresh_token_repository: Arc<RT>,
    jwt_secret: JwtSecret,
}

impl<R: UserRepository, RT: RefreshTokenRepository> SignUpWithMobileDeviceUsecaseImpl<R, RT> {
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
impl<R, RT> SignUpWithMobileDeviceUsecase for SignUpWithMobileDeviceUsecaseImpl<R, RT>
where
    R: UserRepository + Send + Sync,
    RT: RefreshTokenRepository + Send + Sync,
{
    async fn execute(
        &self,
        input: SignUpWithMobileDeviceInput,
    ) -> Result<SignUpWithMobileDeviceOutput, UsecaseError> {
        let device_id = DeviceId::new(input.device_id).map_err(UsecaseError::Domain)?;
        {
            if let Some(existing) = self
                .user_repository
                .find_by_device_id(&device_id)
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

                return Ok(SignUpWithMobileDeviceOutput {
                    user_id: existing.id.value(),
                    access_token,
                    refresh_token,
                    is_new_user: false,
                });
            }
        }

        let name = input
            .name
            .unwrap_or_else(|| format!("user_{}", &device_id.short()));
        let user_name = UserName::new(name).map_err(UsecaseError::Domain)?;
        let lookup_id = device_id.clone();
        let new_user = NewUser::new_mobile_device(user_name, device_id);

        let created = match self.user_repository.create(new_user).await {
            Ok(u) => u,
            Err(RepositoryError::Conflict) => {
                let existing = self
                    .user_repository
                    .find_by_device_id(&lookup_id)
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

                return Ok(SignUpWithMobileDeviceOutput {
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

        Ok(SignUpWithMobileDeviceOutput {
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
    use crate::domain::refresh_token::RefreshToken;
    use crate::domain::refresh_token::repository::MockRefreshTokenRepository;
    use crate::domain::refresh_token::vo::{RefreshTokenId, TokenHash};
    use crate::domain::user::User;
    use crate::domain::user::repository::MockUserRepository;
    use crate::domain::user::user_auth::UserAuth;
    use crate::domain::user::vo::{DeviceId, UserId, UserPlan};
    use chrono::Utc;
    use std::sync::Arc;

    fn make_usecase(
        mock: MockUserRepository,
        mock_rt: MockRefreshTokenRepository,
    ) -> SignUpWithMobileDeviceUsecaseImpl<MockUserRepository, MockRefreshTokenRepository> {
        SignUpWithMobileDeviceUsecaseImpl::new(
            Arc::new(mock),
            Arc::new(mock_rt),
            JwtSecret::new("test_secret"),
        )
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

    fn to_user(new_user: NewUser, id: i64) -> User {
        let user_id = UserId::new(id);
        User {
            id: user_id,
            name: new_user.name,
            auth: UserAuth {
                user_id,
                auth_method: new_user.auth.method,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            },
            plan: UserPlan::Free,
            plan_expires_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn make_existing_user() -> User {
        let name = UserName::new("user_test1234").unwrap();
        let device_id = DeviceId::new("test-device-id-12345678").unwrap();
        let new_user = NewUser::new_mobile_device(name, device_id);
        to_user(new_user, 1)
    }

    #[tokio::test]
    async fn new_user_is_created() {
        let mut mock = MockUserRepository::new();
        let mut mock_rt = MockRefreshTokenRepository::new();

        mock.expect_find_by_device_id().returning(|_| Ok(None));
        mock.expect_create()
            .returning(|new_user| Ok(to_user(new_user, 2)));
        mock_rt
            .expect_create()
            .returning(|_, _, _| Ok(make_refresh_token()));

        let result = make_usecase(mock, mock_rt)
            .execute(SignUpWithMobileDeviceInput {
                device_id: "test-device-id-123".to_string(),
                name: None,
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

        mock.expect_find_by_device_id()
            .returning(|_| Ok(Some(make_existing_user())));
        mock_rt
            .expect_create()
            .returning(|_, _, _| Ok(make_refresh_token()));

        let result = make_usecase(mock, mock_rt)
            .execute(SignUpWithMobileDeviceInput {
                device_id: "test-device-id-123".to_string(),
                name: None,
            })
            .await
            .unwrap();

        assert_eq!(result.user_id, 1);
        assert!(!result.is_new_user);
    }

    #[tokio::test]
    async fn conflict_then_existing_user_logs_in() {
        let mut mock = MockUserRepository::new();
        let mut mock_rt = MockRefreshTokenRepository::new();

        mock.expect_find_by_device_id().times(2).returning({
            let mut call = 0;
            move |_| {
                call += 1;
                if call == 1 {
                    Ok(None)
                } else {
                    Ok(Some(make_existing_user()))
                }
            }
        });
        mock.expect_create()
            .returning(|_| Err(RepositoryError::Conflict));
        mock_rt
            .expect_create()
            .returning(|_, _, _| Ok(make_refresh_token()));

        let result = make_usecase(mock, mock_rt)
            .execute(SignUpWithMobileDeviceInput {
                device_id: "test-device-id-123".to_string(),
                name: None,
            })
            .await
            .unwrap();

        assert_eq!(result.user_id, 1);
        assert!(!result.is_new_user);
    }

    #[tokio::test]
    async fn conflict_but_user_not_found() {
        let mut mock = MockUserRepository::new();
        let mock_rt = MockRefreshTokenRepository::new();

        mock.expect_find_by_device_id()
            .times(2)
            .returning(|_| Ok(None));
        mock.expect_create()
            .returning(|_| Err(RepositoryError::Conflict));

        let result = make_usecase(mock, mock_rt)
            .execute(SignUpWithMobileDeviceInput {
                device_id: "test-device-id-123".to_string(),
                name: None,
            })
            .await;

        assert!(matches!(
            result,
            Err(UsecaseError::Repository(
                RepositoryError::NotFoundAfterConflict
            ))
        ));
    }
}
