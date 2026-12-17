//! One error type for the whole core. Messages never carry URLs, hosts or tokens.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("origin must be https (http only on loopback)")]
    Insecure,
    #[error("bad url: {0}")]
    Url(String),
    #[error("network error: {0}")]
    Net(String),
    #[error("payload too large")]
    TooLarge,
    #[error("http status {status}")]
    Status { status: u16, code: Option<String> },
    #[error("bad json: {0}")]
    Json(String),
    #[error("session expired, sign in again")]
    SessionExpired,
    #[error("identity mismatch")]
    IdentityMismatch,
    #[error("sign-in failed: {0}")]
    SignIn(String),
    #[error("not connected")]
    Closed,
    /// Effectful request was handed to the socket but no answer arrived. Never retry blindly: re-read state.
    #[error("outcome unknown, reconcile before retrying")]
    UnknownOutcome,
    #[error("rpc error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("timed out")]
    Timeout,
    #[error("websocket: {0}")]
    Ws(String),
    /// The gateway did not advertise the capability (`gateway.ready` features).
    #[error("not supported by this gateway")]
    Unsupported,
    /// Extra CA file problem, or the gateway certificate is not trusted. Text is plain English, no path.
    #[error("{0}")]
    Tls(String),
    #[error("storage: {0}")]
    Storage(String),
}
pub type Result<T> = std::result::Result<T, Error>;

// Local file problems reuse `Storage` (adding variants would break exhaustive matches downstream).
// The text starts with `file ` and never holds a path; `plain()` maps it.
impl Error {
    pub(crate) fn file(kind: &str) -> Error {
        Error::Storage(format!("file {kind}"))
    }

    /// One plain-English sentence for the UI (no URLs, no tokens, no raw ids, never a path).
    pub fn plain(&self) -> String {
        match self {
            Error::Insecure => "The gateway address must use https (plain http only works on this computer).".into(),
            Error::Url(_) => "The gateway address is not valid.".into(),
            Error::Net(_) | Error::Ws(_) | Error::Closed => "Could not reach the gateway. Check the connection and try again.".into(),
            Error::TooLarge => "That is too large to send or receive.".into(),
            Error::Status { status: 404, .. } => "The gateway could not find that item. It may have been deleted.".into(),
            Error::Status { status: 409, code } => match code.as_deref() {
                Some("session_busy") => "This chat is busy right now. Try again in a moment.".into(),
                _ => "The chat changed somewhere else. Reload and try again.".into(),
            },
            Error::Status { status: 401 | 403, .. } => "The gateway did not allow that for this account.".into(),
            Error::Status { status, .. } if *status >= 500 => "The gateway had a problem. Try again later.".into(),
            Error::Status { .. } => "The gateway did not accept that request.".into(),
            Error::Json(_) => "The gateway sent an answer this app does not understand.".into(),
            Error::SessionExpired | Error::IdentityMismatch => "Your sign-in is no longer valid. Sign in again.".into(),
            Error::SignIn(_) => "Sign-in did not finish.".into(),
            Error::UnknownOutcome => "The connection dropped before the gateway answered. Check the chat before sending again.".into(),
            Error::Rpc { code: 4090 | 4124, .. } => "The gateway is busy and refused this. Nothing was changed.".into(),
            Error::Rpc { message, .. } => match message.as_str() {
                "QUOTA" | "SPACE" => "The gateway has no room for that file.".into(),
                "SIZE" => "The file is larger than the gateway allows.".into(),
                "UNSUPPORTED" => "This gateway does not accept that kind of file.".into(),
                "AUTH" | "CONTEXT" => "The gateway did not allow that in this chat.".into(),
                _ => "The gateway refused that request.".into(),
            },
            Error::Timeout => "The gateway took too long to answer.".into(),
            Error::Unsupported => "This gateway does not offer that feature.".into(),
            Error::Tls(t) => t.clone(),
            Error::Storage(t) => match t.as_str() {
                "file name unsafe" => "That file name is not safe to use.".into(),
                "file integrity" => "The file did not arrive intact. Try again.".into(),
                "file exists" => "A file with that name already exists there.".into(),
                "file unreadable" => "The file could not be read.".into(),
                "file unwritable" => "The file could not be saved there.".into(),
                "file empty" => "The file is empty.".into(),
                _ => "Could not read or write local data.".into(),
            },
        }
    }
}
