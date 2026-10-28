use std::time::Duration;

use ureq::Agent;

use crate::error::Hint;

pub const REQUEST_TIMEOUT_SECS: u64 = 120;
pub const NOT_FOUND_STATUS: u16 = 404;
const HEADER_USER_AGENT: &str = "User-Agent";
const HEADER_ACCEPT: &str = "Accept";
const MEDIA_JSON: &str = "application/vnd.github+json";
const MEDIA_BINARY: &str = "application/octet-stream";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accept {
    Json,
    Binary,
}

impl Accept {
    const fn media_type(self) -> &'static str {
        match self {
            Self::Json => MEDIA_JSON,
            Self::Binary => MEDIA_BINARY,
        }
    }
}

#[oopsie::oopsie]
pub enum NetError {
    #[oopsie("{url} was not found")]
    NotFound { url: String },
    #[oopsie("request to {url} failed")]
    Request { url: String, source: ureq::Error },
    #[oopsie("cannot read the response from {url}")]
    Body { url: String, source: ureq::Error },
}

impl Hint for NetError {
    fn hints(&self) -> Vec<String> {
        match self {
            Self::NotFound { .. } => Vec::new(),
            Self::Request { .. } | Self::Body { .. } => {
                vec!["check the network connection and try again".to_owned()]
            }
        }
    }
}

pub trait Http: Send + Sync {
    fn get(&self, url: &str, accept: Accept, limit_bytes: u64) -> Result<Vec<u8>, NetError>;
}

pub struct UreqClient {
    agent: Agent,
    user_agent: String,
}

impl UreqClient {
    pub fn new(user_agent: String) -> Self {
        let config = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(REQUEST_TIMEOUT_SECS)))
            .build();
        Self {
            agent: config.into(),
            user_agent,
        }
    }
}

impl Http for UreqClient {
    fn get(&self, url: &str, accept: Accept, limit_bytes: u64) -> Result<Vec<u8>, NetError> {
        let request = |source| NetError::Request {
            url: url.to_owned(),
            source,
        };
        let mut response = match self
            .agent
            .get(url)
            .header(HEADER_USER_AGENT, &self.user_agent)
            .header(HEADER_ACCEPT, accept.media_type())
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(NOT_FOUND_STATUS)) => {
                return Err(NetError::NotFound {
                    url: url.to_owned(),
                });
            }
            Err(source) => return Err(request(source)),
        };
        response
            .body_mut()
            .with_config()
            .limit(limit_bytes)
            .read_to_vec()
            .map_err(|source| NetError::Body {
                url: url.to_owned(),
                source,
            })
    }
}
