//! Commroom core: gateway wire client (no UI). See API.md.
pub mod api;
pub mod auth;
pub mod error;
pub mod files;
pub mod http;
pub mod live;
pub mod ops;
pub mod pocket;
pub mod requests;
pub mod rpc;
pub mod session;
pub mod signin;
pub mod store;
pub mod tls;
#[cfg(feature = "test-util")]
pub mod testutil;

pub use api::{role_label, Client, Message, SessionSummary, Submitted};
pub use error::{Error, Result};
pub use live::Event;
pub use files::Attachment;
pub use ops::{Control, GoalAction, GoalView, MessagePage, SearchHit, WaitBarrier};
pub use requests::{ApprovalRequest, Choice, ClarifyQuestion, ClarifyRequest, Decision, InboxAnswer, InboxChoice, InboxItem, Typed};
pub use session::{Archived, Bot, BotState, Job, Jobs, Manager, ResultFile, RoomPage, SendError};
pub use signin::Grant;
pub use tls::TlsConfig;
pub use store::{CredentialStore, FileStore, MemoryStore};
