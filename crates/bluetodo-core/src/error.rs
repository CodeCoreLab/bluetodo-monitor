//! Error model for the core layer.
//!
//! Every fallible operation returns [`Error`] carrying a stable [`ErrorCode`].
//! The IPC layer maps these codes straight onto the wire protocol, so the
//! front end can branch on a machine-readable code instead of parsing prose.

use std::fmt;

/// Stable, wire-visible error codes.
///
/// These strings are part of the front-end contract: changing one is a
/// breaking protocol change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    /// State payload could not be parsed as JSON at all.
    JsonParse,
    /// State parsed but a field failed validation and could not be repaired.
    SchemaInvalid,
    /// `todos.json` write failed (disk full, permission, AV lock, ...).
    StoreWrite,
    /// `todos.json` read failed in a way that is not "file absent".
    StoreRead,
    /// On-disk data belongs to a schema newer than this build understands.
    SchemaTooNew,
    /// A caller-supplied file name failed the media whitelist.
    MediaNameRejected,
    /// Referenced media file does not exist.
    MediaNotFound,
    /// Media copy/save failed.
    MediaWrite,
    /// Window geometry value was out of range.
    WindowInvalid,
    /// Unknown command name.
    UnknownCommand,
    /// I/O failure that does not map to a more specific code.
    Io,
}

impl ErrorCode {
    /// Wire string for this code. Stable across releases.
    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorCode::JsonParse => "E_JSON_PARSE",
            ErrorCode::SchemaInvalid => "E_SCHEMA_INVALID",
            ErrorCode::StoreWrite => "E_STORE_WRITE",
            ErrorCode::StoreRead => "E_STORE_READ",
            ErrorCode::SchemaTooNew => "E_SCHEMA_TOO_NEW",
            ErrorCode::MediaNameRejected => "E_MEDIA_NAME",
            ErrorCode::MediaNotFound => "E_MEDIA_NOT_FOUND",
            ErrorCode::MediaWrite => "E_MEDIA_WRITE",
            ErrorCode::WindowInvalid => "E_WINDOW_INVALID",
            ErrorCode::UnknownCommand => "E_UNKNOWN_CMD",
            ErrorCode::Io => "E_IO",
        }
    }

    /// Whether the front end should retry the same operation.
    ///
    /// Transient failures (disk pressure, AV scanning lock) are retryable;
    /// validation failures are not.
    pub const fn is_retryable(self) -> bool {
        matches!(
            self,
            ErrorCode::StoreWrite | ErrorCode::Io | ErrorCode::MediaWrite
        )
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Core error: a stable code, a human message, and the underlying cause.
#[derive(Debug)]
pub struct Error {
    /// Machine-readable classification.
    pub code: ErrorCode,
    /// Short human-readable context, no secrets.
    pub message: String,
    /// Original cause, kept for logs rather than the wire.
    pub source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl Error {
    /// Build an error from a code and message.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            source: None,
        }
    }

    /// Attach an underlying cause.
    #[must_use]
    pub fn with_source(mut self, source: impl std::error::Error + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|b| b.as_ref() as &(dyn std::error::Error + 'static))
    }
}

/// Convenience alias.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable_wire_strings() {
        assert_eq!(ErrorCode::StoreWrite.as_str(), "E_STORE_WRITE");
        assert_eq!(ErrorCode::MediaNameRejected.as_str(), "E_MEDIA_NAME");
        assert_eq!(ErrorCode::SchemaTooNew.as_str(), "E_SCHEMA_TOO_NEW");
    }

    #[test]
    fn only_transient_failures_are_retryable() {
        assert!(ErrorCode::StoreWrite.is_retryable());
        assert!(ErrorCode::Io.is_retryable());
        assert!(ErrorCode::MediaWrite.is_retryable());
        // Validation failures must never be retried: retrying cannot succeed.
        assert!(!ErrorCode::SchemaInvalid.is_retryable());
        assert!(!ErrorCode::MediaNameRejected.is_retryable());
        assert!(!ErrorCode::JsonParse.is_retryable());
        assert!(!ErrorCode::SchemaTooNew.is_retryable());
    }

    #[test]
    fn source_chain_is_preserved() {
        let io = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        let err = Error::new(ErrorCode::StoreWrite, "save failed").with_source(io);
        assert!(std::error::Error::source(&err).is_some());
        assert!(err.to_string().contains("E_STORE_WRITE"));
    }
}
