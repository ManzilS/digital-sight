//! Talking to the eye. The hand only uses the eye's HTTP API, so the two can run on
//! different machines later without code changes.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sight_core::{ElementRole, ObservationEnvelope, PartKind, QueryResult};

use crate::protocol::RevRef;

#[derive(Debug)]
pub enum EyeError {
    /// The eye answered with an HTTP error.
    Status(u16, String),
    /// The eye couldn't be reached or answered with something unreadable.
    Transport(String),
}

impl fmt::Display for EyeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status(code, url) => write!(f, "eye answered HTTP {code} for {url}"),
            Self::Transport(msg) => write!(f, "eye unreachable: {msg}"),
        }
    }
}

impl std::error::Error for EyeError {}

pub enum ObserveOutcome {
    Changed(Box<ObservationEnvelope>),
    /// The frame is the one the `since` revision described.
    Unchanged,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryBody {
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_hint: Option<ElementRole>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<PartKind>,
}

pub trait EyeApi: Send {
    /// Capture and perceive the current frame. With `since`, returns `Unchanged` when the
    /// frame is the one that observation described.
    fn observe(&self, since: Option<RevRef>) -> Result<ObserveOutcome, EyeError>;
    /// Fast Tier-0 observation for change polling. Defaults to `observe`.
    fn observe_fast(&self, since: Option<RevRef>) -> Result<ObserveOutcome, EyeError> {
        self.observe(since)
    }
    /// Whether `observe_fast` skips Tier-1 element perception.
    fn supports_fast_tier0(&self) -> bool {
        false
    }
    fn query(&self, body: &QueryBody) -> Result<QueryResult, EyeError>;
    /// Where the eye is, for logs and `/health`.
    fn describe(&self) -> String;
}

/// The eye's HTTP API (`sight-server`).
pub struct HttpEye {
    base: String,
    token: Option<String>,
    session: String,
    agent: ureq::Agent,
}

#[derive(Debug, Deserialize)]
struct SessionCreated {
    id: String,
}

impl HttpEye {
    pub fn new(base: &str, token: Option<String>, session: String) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            session,
            agent: agent(),
        }
    }

    /// Ask the eye for a new session that captures the screen, and return its id.
    pub fn create_screen_session(base: &str, token: Option<&str>) -> Result<String, EyeError> {
        let url = format!("{}/sessions", base.trim_end_matches('/'));
        let mut req = agent().post(&url);
        if let Some(t) = token {
            req = req.header("Authorization", &format!("Bearer {t}"));
        }
        let mut resp = req
            .send_json(serde_json::json!({ "mode": "screen" }))
            .map_err(|e| map_err(e, &url))?;
        let created: SessionCreated = resp
            .body_mut()
            .read_json()
            .map_err(|e| EyeError::Transport(e.to_string()))?;
        Ok(created.id)
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    fn url(&self, tail: &str) -> String {
        format!("{}/sessions/{}/{tail}", self.base, self.session)
    }

    fn auth(&self) -> Option<String> {
        self.token.as_ref().map(|t| format!("Bearer {t}"))
    }

    fn observe_with_query(
        &self,
        tail: &str,
        since: Option<RevRef>,
    ) -> Result<ObserveOutcome, EyeError> {
        let mut url = self.url(tail);
        if let Some(rev) = since {
            url.push_str(&format!(
                "&if_sequence={}&if_epoch={}",
                rev.sequence, rev.epoch
            ));
        }
        let mut req = self.agent.get(&url);
        if let Some(a) = self.auth() {
            req = req.header("Authorization", &a);
        }
        let mut resp = req.call().map_err(|e| map_err(e, &url))?;
        if resp.status().as_u16() == 304 {
            return Ok(ObserveOutcome::Unchanged);
        }
        let env: ObservationEnvelope = resp
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_json()
            .map_err(|e| EyeError::Transport(format!("bad observation: {e}")))?;
        Ok(ObserveOutcome::Changed(Box::new(env)))
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into()
}

fn map_err(err: ureq::Error, url: &str) -> EyeError {
    match err {
        ureq::Error::StatusCode(code) => EyeError::Status(code, url.to_string()),
        other => EyeError::Transport(other.to_string()),
    }
}

impl EyeApi for HttpEye {
    fn observe(&self, since: Option<RevRef>) -> Result<ObserveOutcome, EyeError> {
        self.observe_with_query("observe?max_age_ms=2000", since)
    }

    fn observe_fast(&self, since: Option<RevRef>) -> Result<ObserveOutcome, EyeError> {
        self.observe_with_query("observe?max_age_ms=2000&tier=0", since)
    }

    fn supports_fast_tier0(&self) -> bool {
        true
    }

    fn query(&self, body: &QueryBody) -> Result<QueryResult, EyeError> {
        let url = self.url("query");
        let mut req = self.agent.post(&url);
        if let Some(a) = self.auth() {
            req = req.header("Authorization", &a);
        }
        let mut resp = req.send_json(body).map_err(|e| map_err(e, &url))?;
        resp.body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_json()
            .map_err(|e| EyeError::Transport(format!("bad query answer: {e}")))
    }

    fn describe(&self) -> String {
        format!("{} (session {})", self.base, self.session)
    }
}
