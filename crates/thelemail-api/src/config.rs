use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} is not a valid absolute URL")]
    InvalidUrl(&'static str),
}

#[derive(Debug, Clone)]
pub struct ApiConfig {
    pub api_base: Url,
    pub submission_base: Url,
    pub web_origin: String,
    pub log_base: Url,
}

impl ApiConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let api_base = parse("THELEMAIL_DESKTOP_API_BASE_URL", default_api_base())?;
        let submission_base = parse(
            "THELEMAIL_DESKTOP_SUBMISSION_BASE_URL",
            default_submission_base(),
        )?;
        let web_origin = overridden("THELEMAIL_DESKTOP_WEB_ORIGIN")
            .unwrap_or_else(|| default_web_origin().to_owned());

        Ok(Self {
            api_base,
            submission_base,
            web_origin,
            log_base: parse("THELEMAIL_DESKTOP_LOG_BASE_URL", default_log_base())?,
        })
    }

    pub fn allows_api_host(&self, url: &Url) -> bool {
        same_origin(url, &self.api_base)
    }

    pub fn allows_submission_host(&self, url: &Url) -> bool {
        same_origin(url, &self.submission_base)
    }
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

#[cfg(debug_assertions)]
fn overridden(var: &str) -> Option<String> {
    std::env::var(var).ok()
}

#[cfg(not(debug_assertions))]
fn overridden(_var: &str) -> Option<String> {
    None
}

fn parse(var: &'static str, fallback: &str) -> Result<Url, ConfigError> {
    let raw = overridden(var).unwrap_or_else(|| fallback.to_owned());
    Url::parse(&raw).map_err(|_| ConfigError::InvalidUrl(var))
}

const fn default_api_base() -> &'static str {
    match option_env!("THELEMAIL_API_BASE_URL") {
        Some(v) => v,
        None => "https://api.thelemail.com",
    }
}

const fn default_submission_base() -> &'static str {
    match option_env!("THELEMAIL_SUBMISSION_BASE_URL") {
        Some(v) => v,
        None => "https://submission.thelemail.com",
    }
}

const fn default_log_base() -> &'static str {
    match option_env!("THELEMAIL_LOG_BASE_URL") {
        Some(v) => v,
        None => "https://tlog.thelemail.com",
    }
}

const fn default_web_origin() -> &'static str {
    match option_env!("THELEMAIL_WEB_ORIGIN") {
        Some(v) => v,
        None => "https://app.thelemail.com",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_debug_build_reads_origins_from_the_environment() {
        assert!(std::env::var("PATH").is_ok());
        assert_eq!(overridden("PATH").is_some(), cfg!(debug_assertions));
    }
}
