//! The hand for AgentDigitalSight. The agent decides, the eye (`sight-server`) perceives, and
//! the hand turns one step into mouse and keyboard input, checking with the eye before and
//! after. It only talks to the eye over HTTP, so the two can run on different machines.

pub mod backend;
pub mod eye;
pub mod gates;
pub mod protocol;
pub mod reflex;
pub mod server;
#[cfg(windows)]
pub mod win32;

pub use backend::{DryRun, InputAction, InputBackend};
pub use eye::{EyeApi, HttpEye};
pub use gates::Approvals;
pub use protocol::{ActRequest, ActResult, ActStatus, ActionKind, Expect, TargetRef};
pub use reflex::{Hand, HandConfig};
