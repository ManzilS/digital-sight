//! Safety gates. Steps that can't be taken back (sending, deleting, paying) need a person to
//! say yes at the hand itself. The agent can't approve over the API, and nothing on screen can
//! turn a gate off.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use sight_core::UiElement;

use crate::backend::parse_combo;
use crate::protocol::{ActRequest, ActionKind};

/// Words that mark a control whose click can't be undone.
const GATED_WORDS: &[&str] = &[
    "send",
    "resend",
    "submit",
    "delete",
    "remove",
    "trash",
    "discard",
    "buy",
    "pay",
    "purchase",
    "checkout",
    "confirm",
    "publish",
    "post",
    "transfer",
    "unsubscribe",
    "accept",
    "agree",
    "allow",
    "uninstall",
    "reset",
    "print",
];

/// Phrases (as normalized labels read them) that throw work away or commit to something.
/// "don t save" is how "Don't save" normalizes; a model clicked it live, discarding a tab.
const GATED_PHRASES: &[&str] = &[
    "place order",
    "don t save",
    "dont save",
    "do not save",
    "close without saving",
];

/// Key combos that send or submit in common apps.
const GATED_COMBOS: &[&[&str]] = &[&["ctrl", "enter"], &["alt", "s"]];

pub fn normalize(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn is_password_field(el: &UiElement) -> bool {
    let label = el.label.as_deref().map(normalize).unwrap_or_default();
    // Any role: clicking a "Password" label usually focuses its field.
    label.split(' ').any(|w| w == "password" || w == "passcode")
}

/// What a gate decided about a step.
pub enum GateCheck {
    Pass,
    /// Needs a person's yes. `key` identifies the step so an approval only covers it.
    NeedsUser {
        key: String,
        reason: String,
    },
    Refuse(String),
}

pub fn check(req: &ActRequest, element: Option<&UiElement>) -> GateCheck {
    if req.action == ActionKind::Type {
        if let Some(el) = element {
            if is_password_field(el) {
                return GateCheck::Refuse(
                    "the hand never types into password fields; a person has to".into(),
                );
            }
        }
        // Enter anywhere in the text can submit a form (or send a chat message mid-way).
        if req.text.as_deref().is_some_and(|t| t.contains('\n')) {
            return GateCheck::NeedsUser {
                key: format!("type-enter|{}", req.text.as_deref().unwrap_or_default()),
                reason: "the text contains Enter, which can submit or send".into(),
            };
        }
    }
    if matches!(req.action, ActionKind::Click | ActionKind::DoubleClick) {
        if let Some(el) = element {
            let label = el.label.as_deref().map(normalize).unwrap_or_default();
            let words: Vec<&str> = label.split(' ').collect();
            let hit = GATED_WORDS
                .iter()
                .find(|g| words.contains(g))
                .copied()
                .or_else(|| GATED_PHRASES.iter().find(|p| label.contains(*p)).copied());
            if let Some(word) = hit {
                return GateCheck::NeedsUser {
                    key: format!("click|{label}"),
                    reason: format!(
                        "clicking '{}' ({word}) can't be undone",
                        el.label.as_deref().unwrap_or("")
                    ),
                };
            }
        }
    }
    if req.action == ActionKind::Key {
        if let Some(Ok(parts)) = req.keys.as_deref().map(parse_combo) {
            let gated = GATED_COMBOS.iter().any(|combo| {
                combo.len() == parts.len() && combo.iter().all(|k| parts.iter().any(|p| p == k))
            });
            if gated {
                return GateCheck::NeedsUser {
                    key: format!("key|{}", parts.join("+")),
                    reason: format!("'{}' sends or submits in many apps", parts.join("+")),
                };
            }
        }
    }
    GateCheck::Pass
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingView {
    pub id: String,
    pub summary: String,
    pub approved: bool,
    pub age_ms: u64,
}

struct Pending {
    key: String,
    summary: String,
    created: Instant,
    approved: bool,
}

/// Approvals waiting for a person. Approving happens only through [`Approvals::approve`],
/// which the hand calls from its own console, never from the HTTP API.
pub struct Approvals {
    inner: Mutex<HashMap<String, Pending>>,
    ttl: Duration,
    announce: bool,
}

impl Approvals {
    pub fn new(ttl: Duration, announce: bool) -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            ttl,
            announce,
        }
    }

    /// Opens (or reuses) a pending approval for this step and returns its id.
    pub fn request(&self, key: &str, summary: &str) -> String {
        let mut map = self.inner.lock().expect("approvals lock");
        let ttl = self.ttl;
        map.retain(|_, p| p.created.elapsed() < ttl);
        if let Some((id, _)) = map.iter().find(|(_, p)| p.key == key && !p.approved) {
            return id.clone();
        }
        let id = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
        map.insert(
            id.clone(),
            Pending {
                key: key.to_string(),
                summary: summary.to_string(),
                created: Instant::now(),
                approved: false,
            },
        );
        if self.announce {
            eprintln!(
                "\n[hand] APPROVAL NEEDED {id}: {summary}\n[hand]   type `y {id}` to allow it once, `n {id}` to refuse"
            );
        }
        id
    }

    /// A person said yes. Returns false if there's no such pending approval.
    pub fn approve(&self, id: &str) -> bool {
        let mut map = self.inner.lock().expect("approvals lock");
        match map.get_mut(id) {
            Some(p) if p.created.elapsed() < self.ttl => {
                p.approved = true;
                true
            }
            _ => false,
        }
    }

    pub fn refuse(&self, id: &str) -> bool {
        self.inner
            .lock()
            .expect("approvals lock")
            .remove(id)
            .is_some()
    }

    /// Uses up an approval for this exact step. False if it isn't approved, has expired, or
    /// was for a different step.
    pub fn consume(&self, id: &str, key: &str) -> bool {
        let mut map = self.inner.lock().expect("approvals lock");
        let ok = map
            .get(id)
            .is_some_and(|p| p.approved && p.key == key && p.created.elapsed() < self.ttl);
        if ok {
            map.remove(id);
        }
        ok
    }

    pub fn list(&self) -> Vec<PendingView> {
        let map = self.inner.lock().expect("approvals lock");
        map.iter()
            .filter(|(_, p)| p.created.elapsed() < self.ttl)
            .map(|(id, p)| PendingView {
                id: id.clone(),
                summary: p.summary.clone(),
                approved: p.approved,
                age_ms: p.created.elapsed().as_millis() as u64,
            })
            .collect()
    }

    /// Handles one line typed at the hand's console: `y <id>`, `n <id>`, or `y` alone when
    /// exactly one approval is waiting.
    pub fn handle_console_line(&self, line: &str) -> Option<String> {
        let mut parts = line.split_whitespace();
        let verb = parts.next()?.to_ascii_lowercase();
        if !matches!(verb.as_str(), "y" | "yes" | "n" | "no") {
            return None;
        }
        let id = match parts.next() {
            Some(id) => id.to_string(),
            None => {
                let waiting: Vec<_> = self.list().into_iter().filter(|p| !p.approved).collect();
                if waiting.len() != 1 {
                    return Some(format!(
                        "{} approvals waiting; say which: `y <id>`",
                        waiting.len()
                    ));
                }
                waiting[0].id.clone()
            }
        };
        match verb.as_str() {
            "y" | "yes" => Some(if self.approve(&id) {
                format!("approved {id}; the agent can retry the step with approval_id {id}")
            } else {
                format!("no pending approval {id}")
            }),
            "n" | "no" => Some(if self.refuse(&id) {
                format!("refused {id}")
            } else {
                format!("no pending approval {id}")
            }),
            _ => None,
        }
    }
}
