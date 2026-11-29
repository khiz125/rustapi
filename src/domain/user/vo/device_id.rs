use crate::domain::error::DomainError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceId(String);

impl DeviceId {
    const MIN_LEN: usize = 16;
    const MAX_LEN: usize = 128;

    pub fn new(id: impl Into<String>) -> Result<Self, DomainError> {
        let id = id.into();
        let len = id.chars().count();
        if !(Self::MIN_LEN..=Self::MAX_LEN).contains(&len) {
            return Err(DomainError::InvalidDeviceId);
        }
        if !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(DomainError::InvalidDeviceId);
        }
        Ok(Self(id))
    }

    pub fn value(&self) -> &str {
        &self.0
    }

    pub fn short(&self) -> &str {
        &self.0[..8]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid() {
        assert!(DeviceId::new("test-device-id-12345").is_ok());
    }

    #[test]
    fn too_short_is_invalid() {
        assert!(matches!(
            DeviceId::new("short"),
            Err(DomainError::InvalidDeviceId)
        ));
    }

    #[test]
    fn too_long_is_invalid() {
        assert!(DeviceId::new("a".repeat(129)).is_err());
    }

    #[test]
    fn multibyte_is_invalid() {
        assert!(DeviceId::new("あ".repeat(20)).is_err());
    }
}
