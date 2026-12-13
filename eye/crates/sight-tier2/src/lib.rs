pub mod parser;
pub mod som;

use std::env;
use std::fmt;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sight_core::{BoundingBox, QueryRequest, RawFrame, UiElement};

pub use som::{MarkedCandidate, SomImage, MAX_SOM_MARKS};

const DEFAULT_MODEL: &str = "qwen2.5vl:3b";
const DEFAULT_TIMEOUT_MS: u64 = 20_000;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

/// Errors produced by Tier 2 Set-of-Marks VLM grounding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tier2Error {
    InvalidConfig(String),
    InvalidInput(String),
    ImageEncode(String),
    Http(String),
    ProviderStatus { status: u16, body: String },
    InvalidResponse(String),
}

impl fmt::Display for Tier2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid tier2 configuration: {msg}"),
            Self::InvalidInput(msg) => write!(f, "invalid tier2 input: {msg}"),
            Self::ImageEncode(msg) => write!(f, "failed to encode Set-of-Marks PNG: {msg}"),
            Self::Http(msg) => write!(f, "VLM HTTP request failed: {msg}"),
            Self::ProviderStatus { status, body } => {
                write!(f, "VLM provider returned HTTP {status}: {body}")
            }
            Self::InvalidResponse(msg) => write!(f, "invalid VLM response: {msg}"),
        }
    }
}

impl std::error::Error for Tier2Error {}

/// Configuration for an OpenAI-compatible or Ollama vision-language endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier2Config {
    /// Chat-completions endpoint URL (e.g. `"http://127.0.0.1:11434/v1/chat/completions"`).
    pub endpoint: String,
    /// Model identifier (e.g. `"qwen2.5vl:3b"`).
    pub model: String,
    /// Optional bearer token for authenticated endpoints.
    pub api_key: Option<String>,
    /// Per-request timeout in milliseconds.
    pub timeout_ms: u64,
}

impl Tier2Config {
    /// Reads `SIGHT_VLM_ENDPOINT`, `SIGHT_VLM_MODEL` (default `"qwen2.5vl:3b"`),
    /// `SIGHT_VLM_API_KEY`, and `SIGHT_VLM_TIMEOUT_MS` (default `20000`).
    /// Returns `Some` if `SIGHT_VLM_ENDPOINT` is set and non-empty.
    pub fn from_env() -> Option<Self> {
        let endpoint = env::var("SIGHT_VLM_ENDPOINT").ok()?;
        let endpoint = endpoint.trim().to_string();
        if endpoint.is_empty() {
            return None;
        }

        let model = env::var("SIGHT_VLM_MODEL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.to_string());

        let api_key = env::var("SIGHT_VLM_API_KEY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let timeout_ms = env::var("SIGHT_VLM_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&ms| ms > 0)
            .unwrap_or(DEFAULT_TIMEOUT_MS);

        Some(Self {
            endpoint,
            model,
            api_key,
            timeout_ms,
        })
    }
}

/// Async client performing on-demand Set-of-Marks VLM grounding.
#[derive(Debug, Clone)]
pub struct Tier2Client {
    config: Tier2Config,
    request_url: String,
    http: reqwest::Client,
}

impl Tier2Client {
    /// Validates `config` and constructs a reusable `Send + Sync` HTTP client.
    pub fn new(mut config: Tier2Config) -> Result<Self, Tier2Error> {
        config.endpoint = config.endpoint.trim().to_string();
        config.model = config.model.trim().to_string();
        config.api_key = config
            .api_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());

        if !(config.endpoint.starts_with("http://") || config.endpoint.starts_with("https://")) {
            return Err(Tier2Error::InvalidConfig(
                "endpoint must start with http:// or https://".to_string(),
            ));
        }
        if config.model.is_empty() {
            return Err(Tier2Error::InvalidConfig(
                "model name cannot be empty".to_string(),
            ));
        }
        if config.timeout_ms == 0 {
            return Err(Tier2Error::InvalidConfig(
                "timeout_ms must be greater than zero".to_string(),
            ));
        }

        let request_url = resolve_chat_completions_url(&config.endpoint);

        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_millis(config.timeout_ms))
            .redirect(reqwest::redirect::Policy::none());
        if is_loopback_url(&request_url) {
            builder = builder.no_proxy();
        }
        let http = builder
            .build()
            .map_err(|e| Tier2Error::InvalidConfig(e.to_string()))?;

        Ok(Self {
            config,
            request_url,
            http,
        })
    }

    /// Returns the active configuration.
    pub fn config(&self) -> &Tier2Config {
        &self.config
    }

    /// Renders a Set-of-Marks padded context crop (or full frame if `candidates` is empty),
    /// queries the configured VLM endpoint, and projects returned matches back into full-frame
    /// `UiElement` coordinates tagged with `TierLevel::T2Vlm`.
    pub async fn ground_candidates(
        &self,
        frame: &RawFrame,
        candidates: &[BoundingBox],
        query: &QueryRequest,
    ) -> Result<Vec<UiElement>, Tier2Error> {
        query
            .validate()
            .map_err(|e| Tier2Error::InvalidInput(e.to_string()))?;

        let som = som::render_som(frame, candidates)?;
        let system_prompt = parser::build_system_prompt(!som.marks.is_empty());
        let user_prompt = parser::build_user_prompt(query, &som.marks);

        let mut payload = json!({
            "model": self.config.model,
            "stream": false,
            "temperature": 0.0,
            "max_tokens": 1024,
            "response_format": { "type": "json_object" },
            "messages": [
                {
                    "role": "system",
                    "content": system_prompt
                },
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "text",
                            "text": user_prompt
                        },
                        {
                            "type": "image_url",
                            "image_url": {
                                "url": som.data_url
                            }
                        }
                    ]
                }
            ]
        });

        let send_payload = |body: &Value| {
            let mut req = self
                .http
                .post(&self.request_url)
                .header(CONTENT_TYPE, "application/json")
                .json(body);
            if let Some(api_key) = &self.config.api_key {
                req = req.header(AUTHORIZATION, format!("Bearer {api_key}"));
            }
            req.send()
        };

        let mut response = send_payload(&payload)
            .await
            .map_err(|e| Tier2Error::Http(e.to_string()))?;

        // LM Studio and some local OpenAI-compatible servers reject `response_format.type = json_object`
        // with HTTP 400; retry once without `response_format` so local VLMs work out of the box.
        if response.status().as_u16() == 400 {
            if let Some(obj) = payload.as_object_mut() {
                obj.remove("response_format");
            }
            response = send_payload(&payload)
                .await
                .map_err(|e| Tier2Error::Http(e.to_string()))?;
        }

        let status = response.status();
        let body_bytes = read_bounded_body(response).await?;

        if !status.is_success() {
            let snippet = String::from_utf8_lossy(&body_bytes)
                .chars()
                .take(256)
                .collect();
            return Err(Tier2Error::ProviderStatus {
                status: status.as_u16(),
                body: snippet,
            });
        }

        let content = extract_completion_content(&body_bytes)?;
        parser::parse_vlm_matches(&content, &som, frame.width, frame.height)
    }
}

fn resolve_chat_completions_url(endpoint: &str) -> String {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        trimmed.to_string()
    }
}

fn is_loopback_url(url: &str) -> bool {
    let without_scheme = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or(url);
    let authority = without_scheme.split('/').next().unwrap_or("");
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

async fn read_bounded_body(mut response: reqwest::Response) -> Result<Vec<u8>, Tier2Error> {
    if let Some(len) = response.content_length() {
        if len > MAX_RESPONSE_BYTES as u64 {
            return Err(Tier2Error::InvalidResponse(format!(
                "response body exceeds {MAX_RESPONSE_BYTES}-byte limit"
            )));
        }
    }

    let mut out = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| Tier2Error::Http(e.to_string()))?
    {
        if out.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(Tier2Error::InvalidResponse(format!(
                "response body exceeds {MAX_RESPONSE_BYTES}-byte limit"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn extract_completion_content(body: &[u8]) -> Result<String, Tier2Error> {
    let root: Value = serde_json::from_slice(body)
        .map_err(|e| Tier2Error::InvalidResponse(format!("invalid JSON body: {e}")))?;

    let message = root
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|choice| choice.get("message"))
        .ok_or_else(|| {
            Tier2Error::InvalidResponse("response missing choices[0].message".to_string())
        })?;

    let content = message.get("content").ok_or_else(|| {
        Tier2Error::InvalidResponse("response missing choices[0].message.content".to_string())
    })?;

    if let Some(text) = content.as_str() {
        return Ok(text.to_string());
    }

    if let Some(parts) = content.as_array() {
        let mut combined = String::new();
        for part in parts {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                combined.push_str(text);
            }
        }
        if !combined.is_empty() {
            return Ok(combined);
        }
    }

    Err(Tier2Error::InvalidResponse(
        "choices[0].message.content is empty or unsupported".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sight_core::{ElementRole, TierLevel};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn client_is_send_and_sync_and_validates_config() {
        assert_send_sync::<Tier2Client>();

        assert!(Tier2Client::new(Tier2Config {
            endpoint: "ftp://127.0.0.1:11434".to_string(),
            model: "qwen2.5vl:3b".to_string(),
            api_key: None,
            timeout_ms: 5_000,
        })
        .is_err());

        assert!(Tier2Client::new(Tier2Config {
            endpoint: "http://127.0.0.1:11434/v1/chat/completions".to_string(),
            model: "   ".to_string(),
            api_key: None,
            timeout_ms: 5_000,
        })
        .is_err());

        assert!(Tier2Client::new(Tier2Config {
            endpoint: "http://127.0.0.1:11434/v1/chat/completions".to_string(),
            model: "qwen2.5vl:3b".to_string(),
            api_key: None,
            timeout_ms: 0,
        })
        .is_err());

        let client = Tier2Client::new(Tier2Config {
            endpoint: "http://127.0.0.1:11434/v1/chat/completions".to_string(),
            model: "qwen2.5vl:3b".to_string(),
            api_key: Some("secret".to_string()),
            timeout_ms: 15_000,
        })
        .unwrap();
        assert_eq!(client.config().model, "qwen2.5vl:3b");
    }

    #[test]
    fn som_renders_padded_crop_with_badges_and_valid_png() {
        let frame = RawFrame::solid(400, 300, [30, 35, 45, 255], 100);
        let c1 = BoundingBox::new(100.0, 80.0, 48.0, 48.0).unwrap();
        let c2 = BoundingBox::new(200.0, 140.0, 60.0, 32.0).unwrap();

        let som = som::render_som(&frame, &[c1, c2]).unwrap();

        // Padded by 32px around union (100..260, 80..172) -> (68..292, 48..204)
        assert_eq!(som.crop_rect.x, 68.0);
        assert_eq!(som.crop_rect.y, 48.0);
        assert_eq!(som.crop_rect.width, 224.0);
        assert_eq!(som.crop_rect.height, 156.0);
        assert_eq!(som.image_width, 224);
        assert_eq!(som.image_height, 156);
        assert_eq!(som.marks.len(), 2);
        assert_eq!(som.marks[0].mark_id, 1);
        assert_eq!(som.marks[1].mark_id, 2);

        // PNG signature & Base64 data URL prefix.
        assert!(som
            .png_bytes
            .starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        assert!(som.data_url.starts_with("data:image/png;base64,"));

        // Verify outline and badge pixels actually altered the solid background.
        let changed_pixels = som
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != [30, 35, 45, 255])
            .count();
        assert!(changed_pixels > 200, "expected drawn outlines and badges");
    }

    #[test]
    fn som_caps_marks_at_sixteen() {
        let frame = RawFrame::solid(640, 480, [20, 20, 20, 255], 1);
        let candidates: Vec<BoundingBox> = (0..25)
            .map(|i| BoundingBox::new((i * 20) as f32, 40.0, 16.0, 16.0).unwrap())
            .collect();

        let som = som::render_som(&frame, &candidates).unwrap();
        assert_eq!(som.marks.len(), MAX_SOM_MARKS);
        assert_eq!(som.marks.last().unwrap().mark_id, MAX_SOM_MARKS);
    }

    #[test]
    fn parser_handles_markdown_fences_and_maps_marks_to_full_frame() {
        let frame = RawFrame::solid(400, 300, [40, 40, 40, 255], 2);
        let c1 = BoundingBox::new(100.0, 80.0, 48.0, 48.0).unwrap();
        let c2 = BoundingBox::new(220.0, 150.0, 64.0, 36.0).unwrap();
        let som = som::render_som(&frame, &[c1, c2]).unwrap();

        let fenced = "```json\n{\"matches\": [{\"mark\": 2, \"role\": \"button\", \"label\": \"Save Changes\", \"confidence\": 0.94}]}\n```";
        let elems = parser::parse_vlm_matches(fenced, &som, frame.width, frame.height).unwrap();

        assert_eq!(elems.len(), 1);
        let el = &elems[0];
        assert_eq!(el.id, "t2-mark-2");
        assert_eq!(el.role, ElementRole::Button);
        assert_eq!(el.label.as_deref(), Some("Save Changes"));
        assert_eq!(el.bounds, c2);
        assert_eq!(el.provenance, TierLevel::T2Vlm);
        assert!((el.confidence - 0.94).abs() < 1e-5);
        let sp = el.safe_point.expect("expected safe interior point");
        assert_eq!(sp.x, 252.0);
        assert_eq!(sp.y, 168.0);
        assert_eq!(sp.edge_margin_px, 18.0);
    }

    #[test]
    fn parser_uncrops_normalized_coordinates_back_to_full_frame() {
        let frame = RawFrame::solid(500, 400, [10, 10, 10, 255], 3);
        // Simulate a crop covering x: 100..300 (w=200), y: 50..250 (h=200)
        let crop_rect = BoundingBox::new(100.0, 50.0, 200.0, 200.0).unwrap();
        let som = SomImage {
            crop_rect,
            image_width: 200,
            image_height: 200,
            rgba: vec![0u8; 200 * 200 * 4],
            png_bytes: Vec::new(),
            data_url: String::new(),
            marks: Vec::new(),
        };

        let raw = r#"{"matches":[{"x":0.25,"y":0.5,"width":0.5,"height":0.25,"role":"icon","label":"Chrome","confidence":0.91}]}"#;
        let elems = parser::parse_vlm_matches(raw, &som, frame.width, frame.height).unwrap();

        assert_eq!(elems.len(), 1);
        let el = &elems[0];
        assert_eq!(el.role, ElementRole::Icon);
        assert_eq!(el.label.as_deref(), Some("Chrome"));
        assert_eq!(el.provenance, TierLevel::T2Vlm);
        // x = 100 + 0.25 * 200 = 150; y = 50 + 0.5 * 200 = 150; w = 100; h = 50
        assert_eq!(
            el.bounds,
            BoundingBox::new(150.0, 150.0, 100.0, 50.0).unwrap()
        );
        let sp = el.safe_point.unwrap();
        assert_eq!(sp.x, 200.0);
        assert_eq!(sp.y, 175.0);
    }

    #[tokio::test]
    async fn mock_http_vlm_round_trip_grounds_som_candidate() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 4096];

            // Read HTTP headers and complete body using Content-Length.
            let mut expected_total: Option<usize> = None;
            loop {
                let n = socket.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&tmp[..n]);
                if expected_total.is_none() {
                    if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header_str = String::from_utf8_lossy(&req_buf[..pos]);
                        let content_len = header_str
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                if k.eq_ignore_ascii_case("content-length") {
                                    v.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        expected_total = Some(pos + 4 + content_len);
                    }
                }
                if let Some(total) = expected_total {
                    if req_buf.len() >= total {
                        break;
                    }
                }
            }

            let req_text = String::from_utf8_lossy(&req_buf);
            assert!(req_text.contains("POST /v1/chat/completions HTTP/1.1"));
            assert!(
                req_text.contains("authorization: Bearer test-token")
                    || req_text.contains("Authorization: Bearer test-token")
            );
            assert!(req_text.contains("data:image/png;base64,"));
            assert!(req_text.contains("Google Chrome"));

            let response_json = json!({
                "id": "chatcmpl-mock",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": "```json\n{\"matches\":[{\"mark\":1,\"role\":\"icon\",\"label\":\"Google Chrome\",\"confidence\":0.96}]}\n```"
                    }
                }]
            })
            .to_string();

            let http_response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_json.len(),
                response_json
            );
            socket.write_all(http_response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        });

        let client = Tier2Client::new(Tier2Config {
            endpoint: format!("http://{addr}/v1/chat/completions"),
            model: "qwen2.5vl:3b".to_string(),
            api_key: Some("test-token".to_string()),
            timeout_ms: 5_000,
        })
        .unwrap();

        let frame = RawFrame::solid(320, 240, [24, 28, 36, 255], 42);
        let candidate = BoundingBox::new(120.0, 90.0, 48.0, 48.0).unwrap();
        let query = QueryRequest::new("Google Chrome", Some(ElementRole::Icon), 0.7, 2).unwrap();

        let results = client
            .ground_candidates(&frame, &[candidate], &query)
            .await
            .unwrap();

        server.await.unwrap();

        assert_eq!(results.len(), 1);
        let hit = &results[0];
        assert_eq!(hit.id, "t2-mark-1");
        assert_eq!(hit.role, ElementRole::Icon);
        assert_eq!(hit.label.as_deref(), Some("Google Chrome"));
        assert_eq!(hit.bounds, candidate);
        assert_eq!(hit.provenance, TierLevel::T2Vlm);
        assert!((hit.confidence - 0.96).abs() < 1e-5);
        assert_eq!(hit.safe_point.unwrap().x, 144.0);
        assert_eq!(hit.safe_point.unwrap().y, 114.0);
    }
}
