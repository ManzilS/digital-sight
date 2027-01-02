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

/// High-severity financial or destructive words that remain gated even in `guarded` mode.
const CRITICAL_WORDS: &[&str] = &[
    "delete",
    "remove",
    "trash",
    "discard",
    "buy",
    "pay",
    "purchase",
    "checkout",
    "transfer",
    "uninstall",
    "reset",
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

/// Operator-configured safety gate mode. Set strictly at `sight-hand` startup (env/CLI),
/// never via HTTP `/act` payloads or on-screen text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GateMode {
    /// Current default: every gated word/phrase/combo requires human `y <id>` approval.
    #[default]
    Strict,
    /// Unattended workflow mode: auto-approves routine completions (`submit`, `send`, `confirm`,
    /// `accept`, `agree`, `allow`, `post`, `publish`, `ctrl+enter`, `\n`), while keeping
    /// financial/destructive actions (`buy`, `pay`, `delete`, `reset`, `place order`, etc.) gated.
    Guarded,
    /// Fully autonomous mode: auto-approves all `NeedsUser` gates without human input.
    /// Password fields still require explicit `allow_passwords` opt-in.
    Risky,
}

impl GateMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Guarded => "guarded",
            Self::Risky => "risky",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "strict" | "standard" => Ok(Self::Strict),
            "guarded" | "workflow" => Ok(Self::Guarded),
            "risky" | "autonomous" | "auto" => Ok(Self::Risky),
            other => Err(format!(
                "unknown HAND_GATE_MODE '{other}' (use strict, guarded, or risky)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GatePolicy {
    pub mode: GateMode,
    /// Separate explicit opt-in (`HAND_ALLOW_PASSWORDS=1`) to permit typing into password fields.
    pub allow_passwords: bool,
    /// The operator lets `guarded` mode press "Proceed to checkout" (`HAND_ALLOW_CHECKOUT_PAGE=1`)
    /// in a step whose caller says that the task asks for it. It leads to a page and orders
    /// nothing; "Buy", "Pay", "Place order" and a bare "Checkout" stay gated.
    pub allow_checkout_page: bool,
}

/// The one label the setting is for, as [`normalize`] writes it.
const CHECKOUT_PAGE: &str = "proceed to checkout";

pub fn normalize(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The critical word in a typed web address, if it is one and has one.
fn gated_address(text: &str) -> Option<&'static str> {
    let t = text.trim();
    let address = !t.contains(char::is_whitespace)
        && (t.contains("://") || t.starts_with("www.") || t.contains('.') && t.contains('/'));
    if !address {
        return None;
    }
    // "checkout/cart" is the address of the cart itself in two common shop systems (OpenCart, Magento)
    let words = format!(" {} ", normalize(t)).replace(" checkout cart ", " cart ");
    CRITICAL_WORDS
        .iter()
        .find(|w| words.split(' ').any(|x| x == **w))
        .copied()
}

pub fn is_password_field(el: &UiElement) -> bool {
    let label = el.label.as_deref().map(normalize).unwrap_or_default();
    // Any role: clicking a "Password" label usually focuses its field.
    label.split(' ').any(|w| w == "password" || w == "passcode")
        || el.role == sight_core::ElementRole::TextBox
            && el
                .label
                .iter()
                .chain(el.parts.iter().filter_map(|p| p.label.as_ref()))
                .any(|text| {
                    // three or more: a single star only marks a field that has to be filled in
                    let dots: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
                    dots.len() >= 3
                        && dots
                            .iter()
                            .all(|c| matches!(c, '*' | '•' | '●' | '·' | '.' | '∗' | '＊'))
                })
}

/// Bare activation keys depend on the actual remembered focus, never a claimed key target.
pub fn is_activation_key(req: &ActRequest) -> bool {
    req.action == ActionKind::Key
        && req
            .keys
            .as_deref()
            .and_then(|k| parse_combo(k).ok())
            .is_some_and(|parts| parts.len() == 1 && matches!(parts[0].as_str(), "enter" | "space"))
}

/// What a gate decided about a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateCheck {
    Pass,
    /// Would have needed user approval under `Strict`, but was auto-approved by `Guarded`/`Risky`.
    AutoApproved {
        key: String,
        reason: String,
    },
    /// Needs a person's yes. `key` identifies the step so an approval only covers it.
    NeedsUser {
        key: String,
        reason: String,
    },
    Refuse(String),
}

pub fn check(req: &ActRequest, element: Option<&UiElement>) -> GateCheck {
    check_with_policy(req, element, GatePolicy::default())
}

pub fn check_with_policy(
    req: &ActRequest,
    element: Option<&UiElement>,
    policy: GatePolicy,
) -> GateCheck {
    let decide = |key: String, reason: String, critical: bool| match policy.mode {
        GateMode::Strict => GateCheck::NeedsUser { key, reason },
        GateMode::Guarded if critical => GateCheck::NeedsUser { key, reason },
        GateMode::Guarded | GateMode::Risky => GateCheck::AutoApproved { key, reason },
    };

    if req.action == ActionKind::Type {
        if let Some(el) = element {
            if is_password_field(el) {
                if policy.allow_passwords && policy.mode == GateMode::Risky {
                    return GateCheck::AutoApproved {
                        key: format!(
                            "type-password|{}",
                            el.label.as_deref().map(normalize).unwrap_or_default()
                        ),
                        reason: "typing into a password field (allowed by HAND_ALLOW_PASSWORDS=1)"
                            .into(),
                    };
                }
                return GateCheck::Refuse(
                    "the hand never types into password fields; a person has to".into(),
                );
            }
        }
        // The way around a gated button: "Proceed to checkout" was refused, so a model typed the
        // address of the checkout page (E125).
        if let Some(word) = req.text.as_deref().and_then(gated_address) {
            return decide(
                format!("type-address|{word}"),
                format!("the address leads to a step that needs a person's yes ({word})"),
                true,
            );
        }
        // Enter anywhere in the text can submit a form (or send a chat message mid-way).
        if req.text.as_deref().is_some_and(|t| t.contains('\n')) {
            return decide(
                format!("type-enter|{}", req.text.as_deref().unwrap_or_default()),
                "the text contains Enter, which can submit or send".into(),
                false,
            );
        }
    }
    if matches!(req.action, ActionKind::Click | ActionKind::DoubleClick) || is_activation_key(req) {
        if let Some(el) = element {
            let label = el.label.as_deref().map(normalize).unwrap_or_default();
            let words: Vec<&str> = label.split(' ').collect();
            let word_hit = GATED_WORDS.iter().find(|g| words.contains(g)).copied();
            let phrase_hit = GATED_PHRASES.iter().find(|p| label.contains(*p)).copied();
            if let Some(word) = word_hit.or(phrase_hit) {
                let checkout_page = policy.allow_checkout_page
                    && req.task_asks_checkout
                    && req.action == ActionKind::Click
                    && label == CHECKOUT_PAGE;
                let critical =
                    (phrase_hit.is_some() || CRITICAL_WORDS.contains(&word)) && !checkout_page;
                return decide(
                    format!("click|{label}"),
                    format!(
                        "clicking '{}' ({word}) can't be undone",
                        el.label.as_deref().unwrap_or("")
                    ),
                    critical,
                );
            }
        }
    }
    if req.action == ActionKind::Key {
        if let Some(Ok(parts)) = req.keys.as_deref().map(parse_combo) {
            let gated = GATED_COMBOS.iter().any(|combo| {
                combo.len() == parts.len() && combo.iter().all(|k| parts.iter().any(|p| p == k))
            });
            if gated {
                return decide(
                    format!("key|{}", parts.join("+")),
                    format!("'{}' sends or submits in many apps", parts.join("+")),
                    false,
                );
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

/// Approvals waiting for a person. Approving happens only through [`Approvals::approve`], which
/// the hand calls from its own console, or for whoever holds the token for approvals (Cue, for
/// the person in front of it). The token an agent acts with is not enough.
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
