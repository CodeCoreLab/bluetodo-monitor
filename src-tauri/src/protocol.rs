//! Wire protocol: JSON envelopes with request ids and stable error codes.
//!
//! v1 sent flat strings such as `save:<json>` and `image-picked:<id>|<json>`.
//! That had three failure modes this module eliminates:
//!
//! * a `|` inside a task id silently shifted the payload boundary;
//! * there was no way to correlate a reply with its request;
//! * a failed save was indistinguishable from a successful one, because the
//!   host swallowed the error.
//!
//! Every command now returns an [`Envelope`], and every failure carries an
//! [`ErrorCode`] string the front end can branch on.

use bluetodo_core::{Error, ErrorCode};
use serde::{Deserialize, Serialize};

/// A reply to a front-end request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Envelope {
    /// Echoed request id, so the caller can match the reply.
    pub id: String,
    /// Whether the command succeeded.
    pub ok: bool,
    /// Present on success.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// Stable machine-readable code, present on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Human-readable context, present on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Whether the front end should retry the same request.
    ///
    /// Omitted when false to keep success replies small, so the field must
    /// default back to false on the way in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retryable: bool,
}

impl Envelope {
    /// Successful reply carrying `data`.
    pub fn ok(id: &str, data: serde_json::Value) -> Self {
        Self {
            id: id.to_string(),
            ok: true,
            data: Some(data),
            code: None,
            message: None,
            retryable: false,
        }
    }

    /// Successful reply with no payload.
    pub fn ok_empty(id: &str) -> Self {
        Self {
            id: id.to_string(),
            ok: true,
            data: None,
            code: None,
            message: None,
            retryable: false,
        }
    }

    /// Failed reply mapped from a core error.
    pub fn from_error(id: &str, error: &Error) -> Self {
        Self {
            id: id.to_string(),
            ok: false,
            data: None,
            code: Some(error.code.as_str().to_string()),
            message: Some(error.message.clone()),
            retryable: error.code.is_retryable(),
        }
    }

    /// Failed reply built from a code and message.
    pub fn fail(id: &str, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            id: id.to_string(),
            ok: false,
            data: None,
            code: Some(code.as_str().to_string()),
            message: Some(message.into()),
            retryable: code.is_retryable(),
        }
    }
}

/// An event pushed from the host without a preceding request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostEvent {
    /// Event name, e.g. `state-changed`, `hotkey-lock`.
    pub event: String,
    /// Event payload.
    pub data: serde_json::Value,
}

impl HostEvent {
    /// Build an event.
    pub fn new(event: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            event: event.into(),
            data,
        }
    }
}

/// Capability flags negotiated at start-up, replacing v1's `host-caps:` string.
///
/// The front end uses these to decide whether to render resize grips and the
/// native-window buttons, instead of hard-coding assumptions about the host.
/// Capability flags are a wire format: the front end tests them one at a time and
/// grouping them would change the JSON shape it already understands.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostCaps {
    /// Whether the host can resize the window from webview drags.
    pub resize: bool,
    /// Whether the host registers a global lock hotkey.
    pub hotkey: bool,
    /// Whether the host owns a tray icon.
    pub tray: bool,
    /// Whether the host can open native file dialogs.
    pub dialogs: bool,
    /// Minimum logical width.
    pub min_w: u32,
    /// Minimum logical height.
    pub min_h: u32,
    /// Maximum logical width.
    pub max_w: u32,
    /// Maximum logical height.
    pub max_h: u32,
    /// Compact-bar height at the normal font tier.
    pub compact_h: u32,
    /// Compact-bar height at the XL accessibility tier.
    pub compact_h_xlarge: u32,
}

impl Default for HostCaps {
    fn default() -> Self {
        use bluetodo_core::wstate::{
            COMPACT_H, COMPACT_H_XLARGE, MAX_LOGICAL_H, MAX_LOGICAL_W, MIN_LOGICAL_H, MIN_LOGICAL_W,
        };
        Self {
            resize: true,
            hotkey: true,
            tray: true,
            dialogs: true,
            min_w: MIN_LOGICAL_W,
            min_h: MIN_LOGICAL_H,
            max_w: MAX_LOGICAL_W,
            max_h: MAX_LOGICAL_H,
            compact_h: COMPACT_H,
            compact_h_xlarge: COMPACT_H_XLARGE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_envelope_omits_failure_fields() {
        let env = Envelope::ok("r1", serde_json::json!({"bytes": 10}));
        let text = serde_json::to_string(&env).expect("serialize");
        assert!(text.contains("\"ok\":true"));
        assert!(!text.contains("\"code\""));
        assert!(!text.contains("\"retryable\""));
    }

    #[test]
    fn failure_envelope_carries_code_and_retry_hint() {
        let err = Error::new(ErrorCode::StoreWrite, "disk full");
        let env = Envelope::from_error("r2", &err);
        assert!(!env.ok);
        assert_eq!(env.code.as_deref(), Some("E_STORE_WRITE"));
        assert!(env.retryable, "store write failures are transient");
        let text = serde_json::to_string(&env).expect("serialize");
        assert!(text.contains("E_STORE_WRITE"));
    }

    #[test]
    fn validation_failures_are_not_retryable() {
        let err = Error::new(ErrorCode::SchemaInvalid, "bad shape");
        let env = Envelope::from_error("r3", &err);
        assert!(!env.retryable);
        let text = serde_json::to_string(&env).expect("serialize");
        assert!(
            !text.contains("retryable"),
            "false must be omitted to keep replies small"
        );
    }

    #[test]
    fn request_id_survives_the_roundtrip() {
        let env = Envelope::ok("req-17", serde_json::Value::Null);
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(back.id, "req-17");
    }

    #[test]
    fn caps_serialise_in_camel_case_for_the_front_end() {
        let text = serde_json::to_string(&HostCaps::default()).expect("serialize");
        assert!(text.contains("\"minW\""));
        assert!(text.contains("\"compactHXlarge\""));
    }
}
