//! One HTTP agent for the whole app (TLS through the system's certificate store, gzip, honors HTTPS_PROXY).

use std::sync::OnceLock;
use std::time::Duration;

pub const USER_AGENT: &str = concat!("FINALS-DATA-App/", env!("CARGO_PKG_VERSION"), " (+https://thefinals-data.pages.dev/app/)");

pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .proxy(ureq::Proxy::try_from_env())
            .timeout_global(Some(Duration::from_secs(40)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .build()
            .into()
    })
}

pub fn get_text(url: &str) -> Result<String, String> {
    let mut resp = agent().get(url).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    resp.body_mut().with_config().limit(24 * 1024 * 1024).read_to_string().map_err(|e| e.to_string())
}

pub fn get_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent().get(url).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    resp.body_mut().with_config().limit(48 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())
}

/// Like get_text, with its own time limit (the update check at start must never hold the app up for long).
pub fn get_text_within(url: &str, limit: Duration) -> Result<String, String> {
    let mut resp = agent().get(url).config().timeout_global(Some(limit)).build().call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    resp.body_mut().with_config().limit(1024 * 1024).read_to_string().map_err(|e| e.to_string())
}
