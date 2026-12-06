/// Application configuration loaded from environment variables
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub database_url: String,
    pub database_max_conns: u32,
    pub jwt_secret: String,
    pub port: u16,
    pub frontend_url: String,
    pub environment: String,
}

/// The hard-coded secret older builds fell back to. It is public knowledge,
/// so anyone could forge tokens with it. Startup refuses to run with it.
pub const INSECURE_JWT_SECRET: &str = "super-secret-key-change-me-in-prod";

/// A JWT secret shorter than this is too weak to sign session tokens with.
pub const MIN_JWT_SECRET_LEN: usize = 32;

impl AppConfig {
    pub fn from_env() -> Result<Self, String> {
        let database_url = std::env::var("DATABASE_URL")
            .map_err(|_| "DATABASE_URL is required".to_string())?;

        let jwt_secret = validate_jwt_secret(std::env::var("JWT_SECRET").ok())?;

        Ok(Self {
            database_url,
            database_max_conns: std::env::var("DATABASE_MAX_CONNS")
                .unwrap_or_else(|_| "100".to_string())
                .parse()
                .unwrap_or(100),
            jwt_secret,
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

/// JWT_SECRET has no default: the API must not start with a secret that is
/// missing, blank, the old placeholder, or too short to be a real secret.
fn validate_jwt_secret(raw: Option<String>) -> Result<String, String> {
    let secret = raw.unwrap_or_default();
    let secret = secret.trim().to_string();

    if secret.is_empty() {
        return Err("JWT_SECRET is required and must not be empty".to_string());
    }
    if secret == INSECURE_JWT_SECRET {
        return Err(format!(
            "JWT_SECRET is set to the old placeholder value; set a real secret of at least {} characters",
            MIN_JWT_SECRET_LEN
        ));
    }
    if secret.len() < MIN_JWT_SECRET_LEN {
        return Err(format!(
            "JWT_SECRET is too short ({} characters); use at least {}",
            secret.len(),
            MIN_JWT_SECRET_LEN
        ));
    }

    Ok(secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_secret() {
        assert!(validate_jwt_secret(None).is_err());
    }

    #[test]
    fn rejects_blank_secret() {
        assert!(validate_jwt_secret(Some("   ".to_string())).is_err());
    }

    #[test]
    fn rejects_old_placeholder() {
        let err = validate_jwt_secret(Some(INSECURE_JWT_SECRET.to_string())).unwrap_err();
        assert!(err.contains("placeholder"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_short_secret() {
        assert!(validate_jwt_secret(Some("short-secret".to_string())).is_err());
    }

    #[test]
    fn accepts_long_secret_and_trims_it() {
        let secret = "0123456789abcdef0123456789abcdef";
        let got = validate_jwt_secret(Some(format!("  {secret}  "))).unwrap();
        assert_eq!(got, secret);
    }
}
