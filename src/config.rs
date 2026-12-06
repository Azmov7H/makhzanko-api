/// Application configuration loaded from environment variables
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub database_url: String,
    /// PostgreSQL connection string for the rebuilt schema. Optional so the
    /// MongoDB-backed server keeps running while the rebuild lands.
    pub postgres_url: Option<String>,
    pub database_max_conns: u32,
    pub jwt_secret: String,
    pub port: u16,
    pub frontend_url: String,
    pub environment: String,
}

/// The placeholder older builds fell back to. It is public knowledge, so a
/// token signed with it can be forged by anyone.
pub const INSECURE_JWT_SECRET: &str = "super-secret-key-change-me-in-prod";

/// Anything shorter than this is too weak to sign session tokens with.
pub const MIN_JWT_SECRET_LEN: usize = 32;

/// Whether `secret` is fit to sign tokens with.
pub fn is_strong_jwt_secret(secret: &str) -> bool {
    let secret = secret.trim();
    !secret.is_empty() && secret != INSECURE_JWT_SECRET && secret.len() >= MIN_JWT_SECRET_LEN
}

impl AppConfig {
    pub fn from_env() -> Result<Self, std::env::VarError> {
        Self::build(std::env::var("DATABASE_URL")?)
    }

    /// Config for a PostgreSQL-only deployment (the v1 API on Vercel), where the
    /// legacy MongoDB handle is never opened, so DATABASE_URL is not required.
    pub fn from_env_pg_only() -> Result<Self, std::env::VarError> {
        let postgres_url = std::env::var("POSTGRES_URL")?;
        let mut config = Self::build(String::new())?;
        config.postgres_url = Some(postgres_url);
        Ok(config)
    }

    fn build(database_url: String) -> Result<Self, std::env::VarError> {
        Ok(Self {
            database_url,
            postgres_url: std::env::var("POSTGRES_URL")
                .ok()
                .filter(|value| !value.trim().is_empty()),
            database_max_conns: std::env::var("DATABASE_MAX_CONNS")
                .unwrap_or_else(|_| "100".to_string())
                .parse()
                .unwrap_or(100),
            jwt_secret: std::env::var("JWT_SECRET")
                .unwrap_or_else(|_| "super-secret-key-change-me-in-prod".to_string()),
            port: std::env::var("API_PORT")
                .unwrap_or_else(|_| "8080".to_string())
                .parse()
                .unwrap_or(8080),
            frontend_url: std::env::var("FRONTEND_URL")
                .unwrap_or_else(|_| "http://localhost:3000".to_string()),
            environment: std::env::var("RUST_ENV")
                .unwrap_or_else(|_| "development".to_string()),
        })
    }

    pub fn is_production(&self) -> bool {
        self.environment == "production"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_the_legacy_placeholder() {
        assert!(!is_strong_jwt_secret(INSECURE_JWT_SECRET));
    }

    #[test]
    fn rejects_blank_and_short_secrets() {
        assert!(!is_strong_jwt_secret(""));
        assert!(!is_strong_jwt_secret("   "));
        assert!(!is_strong_jwt_secret("short"));
    }

    #[test]
    fn accepts_a_long_secret() {
        assert!(is_strong_jwt_secret("0123456789abcdef0123456789abcdef"));
    }
}
