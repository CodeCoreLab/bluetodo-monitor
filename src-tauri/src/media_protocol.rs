//! The `btimg://` protocol: serve attachment bytes to the webview.
//!
//! The webview has no file-system access at all, which is the point. Images are
//! addressed by bare file name and resolved against the data directory after a
//! whitelist check, so a request for `../todos.json` cannot escape the images
//! folder — the same class of bug that v1's `file://` URLs allowed by
//! construction.

use tauri::http::{header, Response, StatusCode, Uri};
use tauri::{AppHandle, Manager};

use crate::state::SharedState;

/// A response body plus the metadata needed to build an HTTP reply.
pub struct Served {
    /// HTTP status.
    pub status: u16,
    /// MIME type for the `Content-Type` header.
    pub mime: &'static str,
    /// Raw bytes.
    pub body: Vec<u8>,
}

impl Served {
    fn text(status: u16, message: &str) -> Self {
        Self {
            status,
            mime: "text/plain; charset=utf-8",
            body: message.as_bytes().to_vec(),
        }
    }

    /// Build the HTTP response.
    pub fn into_response(self) -> Response<Vec<u8>> {
        Response::builder()
            .status(StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
            .header(header::CONTENT_TYPE, self.mime)
            // Attachments are immutable once written (the name encodes a hash),
            // but a *deleted* image must not keep rendering from cache.
            .header(header::CACHE_CONTROL, "no-cache")
            .body(self.body)
            .unwrap_or_else(|_| Response::new(Vec::new()))
    }
}

/// Reduce a request URI to a bare file name.
///
/// Windows rewrites a custom scheme to `http://btimg.localhost/<name>`, while
/// other platforms use `btimg://localhost/<name>`. Taking the last path segment
/// handles both without branching on the platform.
pub fn image_name(uri: &Uri) -> Option<String> {
    let path = uri.path().trim_start_matches('/');
    let name = path.split(['?', '#']).next().unwrap_or(path);
    if name.is_empty() || name.contains('/') {
        None
    } else {
        Some(name.to_string())
    }
}

/// Resolve a name to bytes, refusing anything that is not a safe bare name.
pub fn serve(state: &SharedState, name: &str) -> Served {
    if !bluetodo_core::validate::is_safe_image_name(name) {
        return Served::text(400, "unsafe image name");
    }
    let dir = match state.lock() {
        Ok(guard) => guard.images_dir(),
        Err(_) => return Served::text(500, "state lock poisoned"),
    };
    match bluetodo_core::media::resolve_image(&dir, name) {
        Ok(path) => match std::fs::read(&path) {
            Ok(bytes) => Served {
                status: 200,
                mime: bluetodo_core::media::mime_for(name),
                body: bytes,
            },
            Err(_) => Served::text(404, "image not found"),
        },
        Err(e) => Served::text(404, &e.message),
    }
}

/// Protocol entry point wired into the Tauri builder.
pub fn handle(app: &AppHandle, uri: &Uri) -> Response<Vec<u8>> {
    let Some(state) = app.try_state::<SharedState>() else {
        return Served::text(500, "application state is not managed").into_response();
    };
    match image_name(uri) {
        Some(name) => serve(&state, &name).into_response(),
        None => Served::text(400, "missing image name").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_at(dir: &std::path::Path) -> SharedState {
        crate::build_state(dir).expect("state")
    }

    #[test]
    fn windows_style_uri_yields_the_bare_name() {
        let uri: Uri = "http://btimg.localhost/a.png".parse().expect("uri");
        assert_eq!(image_name(&uri).as_deref(), Some("a.png"));
    }

    #[test]
    fn posix_style_uri_yields_the_bare_name() {
        let uri: Uri = "btimg://localhost/b.jpg".parse().expect("uri");
        assert_eq!(image_name(&uri).as_deref(), Some("b.jpg"));
    }

    #[test]
    fn query_and_fragment_are_stripped() {
        let uri: Uri = "btimg://localhost/c.png?v=2#frag".parse().expect("uri");
        assert_eq!(image_name(&uri).as_deref(), Some("c.png"));
    }

    #[test]
    fn empty_path_has_no_name() {
        let uri: Uri = "http://btimg.localhost/".parse().expect("uri");
        assert_eq!(image_name(&uri), None);
    }

    #[test]
    fn nested_path_is_rejected_rather_than_truncated() {
        // Truncating to the last segment would silently accept `a/b.png`, which
        // hides a traversal attempt instead of refusing it.
        let uri: Uri = "http://btimg.localhost/../todos.json".parse().expect("uri");
        assert_eq!(image_name(&uri), None);
    }

    #[test]
    fn traversal_name_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let served = serve(&state, "../todos.json");
        assert_eq!(served.status, 400);
    }

    #[test]
    fn missing_image_is_a_404() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        assert_eq!(serve(&state, "ghost.png").status, 404);
    }

    #[test]
    fn real_image_returns_its_bytes_and_mime() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let images = dir.path().join(bluetodo_core::store::IMAGES_DIR);
        std::fs::write(
            images.join("probe.png"),
            bluetodo_core::model::PLACEHOLDER_PNG,
        )
        .expect("write");
        let served = serve(&state, "probe.png");
        assert_eq!(served.status, 200);
        assert_eq!(served.mime, "image/png");
        assert_eq!(
            served.body.len(),
            bluetodo_core::model::PLACEHOLDER_PNG.len()
        );
    }

    #[test]
    fn response_carries_the_declared_status_and_mime() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = state_at(dir.path());
        let response = serve(&state, "ghost.png").into_response();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap_or("")),
            Some("text/plain; charset=utf-8")
        );
    }
}
