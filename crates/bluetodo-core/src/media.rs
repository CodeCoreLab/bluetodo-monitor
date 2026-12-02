//! Image attachment storage.
//!
//! Images are copied into `<dataDir>/images/` under a generated name and served
//! to the webview through a custom protocol. The whitelist on [`is_safe_image_name`]
//! is the only thing standing between a crafted backup file and arbitrary file
//! reads, so it is applied on the way *in* (copy) and on the way *out* (serve).

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, ErrorCode, Result};
use crate::model::ImageRef;
use crate::validate::{is_safe_image_name, new_id};

/// Extensions accepted for attachments, lower-case with the dot.
pub const ALLOWED_EXTENSIONS: [&str; 6] = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"];

/// Largest single attachment accepted, in bytes.
pub const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// Pick a safe extension for `source`, defaulting to `.png`.
pub fn safe_extension(source: &Path) -> String {
    let ext = source
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    if ALLOWED_EXTENSIONS.contains(&ext.as_str()) {
        ext
    } else {
        ".png".to_string()
    }
}

/// Guess a MIME type from a file name, for the media protocol response.
pub fn mime_for(name: &str) -> &'static str {
    // Match on the parsed extension rather than `ends_with`, so the comparison
    // is case-insensitive by construction and a name like `a.PNG` still resolves.
    let ext = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// Copy `source` into the images directory and describe the result.
///
/// `width`/`height` are supplied by the caller because decoding is the
/// platform layer's job (the webview already has the bitmap); passing 0 is
/// allowed and simply means "unknown".
pub fn import_image(images_dir: &Path, source: &Path, width: u32, height: u32) -> Result<ImageRef> {
    let meta = fs::metadata(source).map_err(|e| {
        Error::new(
            ErrorCode::MediaNotFound,
            format!("cannot stat {}", source.display()),
        )
        .with_source(e)
    })?;
    if !meta.is_file() {
        return Err(Error::new(
            ErrorCode::MediaNotFound,
            "source is not a regular file",
        ));
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(Error::new(
            ErrorCode::MediaWrite,
            format!("image is {} bytes, limit is {MAX_IMAGE_BYTES}", meta.len()),
        ));
    }

    fs::create_dir_all(images_dir).map_err(|e| {
        Error::new(
            ErrorCode::MediaWrite,
            format!("cannot create {}", images_dir.display()),
        )
        .with_source(e)
    })?;

    let id = new_id();
    let file = format!("{id}{}", safe_extension(source));
    let dest = images_dir.join(&file);
    fs::copy(source, &dest).map_err(|e| {
        Error::new(
            ErrorCode::MediaWrite,
            format!("cannot copy into {}", dest.display()),
        )
        .with_source(e)
    })?;

    let name = source
        .file_name()
        .map_or_else(|| "image".to_string(), |n| n.to_string_lossy().to_string());

    Ok(ImageRef {
        id,
        file,
        name,
        w: width,
        h: height,
    })
}

/// Save raw PNG bytes (used for clipboard pastes, which have no source file).
pub fn import_bytes(images_dir: &Path, bytes: &[u8], width: u32, height: u32) -> Result<ImageRef> {
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(Error::new(
            ErrorCode::MediaWrite,
            "pasted image exceeds the size limit",
        ));
    }
    fs::create_dir_all(images_dir).map_err(|e| {
        Error::new(
            ErrorCode::MediaWrite,
            format!("cannot create {}", images_dir.display()),
        )
        .with_source(e)
    })?;
    let id = new_id();
    let file = format!("{id}.png");
    let dest = images_dir.join(&file);
    fs::write(&dest, bytes).map_err(|e| {
        Error::new(
            ErrorCode::MediaWrite,
            format!("cannot write {}", dest.display()),
        )
        .with_source(e)
    })?;
    Ok(ImageRef {
        id,
        file,
        name: "clipboard.png".to_string(),
        w: width,
        h: height,
    })
}

/// Resolve a bare image name to an absolute path, refusing anything outside the
/// images directory.
pub fn resolve_image(images_dir: &Path, name: &str) -> Result<PathBuf> {
    if !is_safe_image_name(name) {
        return Err(Error::new(
            ErrorCode::MediaNameRejected,
            format!("unsafe image name: {name:?}"),
        ));
    }
    let path = images_dir.join(name);
    // Defence in depth: even with a whitelisted name, confirm the canonical
    // path is still inside the directory (catches NTFS junction tricks).
    let canonical_dir = fs::canonicalize(images_dir).map_err(|e| {
        Error::new(ErrorCode::MediaNotFound, "images directory is missing").with_source(e)
    })?;
    let canonical = fs::canonicalize(&path).map_err(|e| {
        Error::new(ErrorCode::MediaNotFound, format!("image {name} is missing")).with_source(e)
    })?;
    if !canonical.starts_with(&canonical_dir) {
        return Err(Error::new(
            ErrorCode::MediaNameRejected,
            format!("image {name} resolves outside the images directory"),
        ));
    }
    Ok(canonical)
}

/// Delete one image by name. Missing files are not an error (idempotent).
pub fn delete_image(images_dir: &Path, name: &str) -> Result<()> {
    let path = images_dir.join(name);
    if !is_safe_image_name(name) {
        return Err(Error::new(
            ErrorCode::MediaNameRejected,
            format!("unsafe image name: {name:?}"),
        ));
    }
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::new(ErrorCode::MediaWrite, "cannot delete image").with_source(e)),
    }
}

/// Result of an orphan sweep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneReport {
    /// Files removed.
    pub removed: usize,
    /// Files kept because they are referenced.
    pub kept: usize,
    /// Files that could not be removed, with reasons.
    pub failed: Vec<String>,
}

/// Delete every file in `images_dir` whose name is not in `referenced`.
///
/// `referenced` is derived from the *sanitised* state by the caller, never from
/// a front-end supplied list: trusting the front end here would let a bug in
/// the renderer delete the wrong files.
pub fn prune_orphans(images_dir: &Path, referenced: &[String]) -> Result<PruneReport> {
    let entries = match fs::read_dir(images_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PruneReport {
                removed: 0,
                kept: 0,
                failed: vec![],
            });
        }
        Err(e) => {
            return Err(
                Error::new(ErrorCode::MediaNotFound, "cannot list the images directory")
                    .with_source(e),
            );
        }
    };

    let mut report = PruneReport {
        removed: 0,
        kept: 0,
        failed: Vec::new(),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !entry.path().is_file() {
            continue;
        }
        if referenced.iter().any(|r| r.eq_ignore_ascii_case(&name)) {
            report.kept += 1;
            continue;
        }
        match fs::remove_file(entry.path()) {
            Ok(()) => report.removed += 1,
            Err(e) => report.failed.push(format!("{name}: {e}")),
        }
    }
    Ok(report)
}

/// Collect every image file name referenced by `state`.
pub fn referenced_names(state: &crate::model::State) -> Vec<String> {
    let mut names = Vec::new();
    for task in &state.tasks {
        for image in &task.images {
            if !names.contains(&image.file) {
                names.push(image.file.clone());
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_normalised_to_a_safe_png_default() {
        assert_eq!(safe_extension(Path::new("a.PNG")), ".png");
        assert_eq!(safe_extension(Path::new("a.JPEG")), ".jpeg");
        assert_eq!(safe_extension(Path::new("a.exe")), ".png");
        assert_eq!(safe_extension(Path::new("noext")), ".png");
    }

    #[test]
    fn mime_types_cover_every_allowed_extension() {
        assert_eq!(mime_for("a.png"), "image/png");
        assert_eq!(mime_for("a.JPG"), "image/jpeg");
        assert_eq!(mime_for("a.webp"), "image/webp");
        assert_eq!(mime_for("a.unknown"), "application/octet-stream");
    }

    #[test]
    fn imported_image_lands_inside_the_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let images = dir.path().join("images");
        let source = dir.path().join("photo.png");
        std::fs::write(&source, b"not really a png").expect("write");
        let image = import_image(&images, &source, 10, 20).expect("import");
        assert!(images.join(&image.file).is_file());
        assert_eq!(image.w, 10);
        assert!(is_safe_image_name(&image.file));
    }

    #[test]
    fn oversized_import_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let images = dir.path().join("images");
        let source = dir.path().join("big.png");
        let blob = vec![0u8; (MAX_IMAGE_BYTES + 1) as usize];
        std::fs::write(&source, &blob).expect("write");
        let err = import_image(&images, &source, 0, 0).expect_err("must reject");
        assert_eq!(err.code, ErrorCode::MediaWrite);
    }

    #[test]
    fn traversal_names_are_refused_on_resolve() {
        let dir = tempfile::tempdir().expect("tempdir");
        let images = dir.path().join("images");
        std::fs::create_dir_all(&images).expect("mkdir");
        for bad in ["../secret.txt", "..\\secret.txt", "/etc/passwd", "a/b.png"] {
            let err = resolve_image(&images, bad).expect_err("must reject");
            assert_eq!(err.code, ErrorCode::MediaNameRejected, "for {bad:?}");
        }
    }

    #[test]
    fn legitimate_name_resolves_to_an_absolute_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let images = dir.path().join("images");
        std::fs::create_dir_all(&images).expect("mkdir");
        std::fs::write(images.join("ok.png"), b"x").expect("write");
        let resolved = resolve_image(&images, "ok.png").expect("resolve");
        assert!(resolved.is_absolute());
    }

    #[test]
    fn delete_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let images = dir.path().join("images");
        std::fs::create_dir_all(&images).expect("mkdir");
        delete_image(&images, "ghost.png").expect("missing is fine");
        std::fs::write(images.join("a.png"), b"x").expect("write");
        delete_image(&images, "a.png").expect("delete");
        assert!(!images.join("a.png").exists());
    }

    #[test]
    fn prune_keeps_referenced_and_removes_orphans() {
        let dir = tempfile::tempdir().expect("tempdir");
        let images = dir.path().join("images");
        std::fs::create_dir_all(&images).expect("mkdir");
        for name in ["keep.png", "orphan.png", "orphan2.png"] {
            std::fs::write(images.join(name), b"x").expect("write");
        }
        let report = prune_orphans(&images, &["keep.png".to_string()]).expect("prune");
        assert_eq!(report.removed, 2);
        assert_eq!(report.kept, 1);
        assert!(images.join("keep.png").exists());
        assert!(!images.join("orphan.png").exists());
    }

    #[test]
    fn prune_on_a_missing_directory_is_a_no_op() {
        let dir = tempfile::tempdir().expect("tempdir");
        let report = prune_orphans(&dir.path().join("nope"), &[]).expect("prune");
        assert_eq!(report.removed, 0);
    }

    #[test]
    fn referenced_names_are_deduplicated() {
        use crate::model::{ImageRef, State, Task};
        let mut state = State::default();
        let image = ImageRef {
            id: "i1".into(),
            file: "a.png".into(),
            name: String::new(),
            w: 0,
            h: 0,
        };
        state.tasks = vec![
            Task {
                id: "t1".into(),
                title: "a".into(),
                done: false,
                tags: vec![],
                subs: vec![],
                images: vec![image.clone()],
                due: String::new(),
                created_at: 1,
                done_at: 0,
                archived: false,
                archived_at: None,
            },
            Task {
                id: "t2".into(),
                title: "b".into(),
                done: false,
                tags: vec![],
                subs: vec![],
                images: vec![image],
                due: String::new(),
                created_at: 1,
                done_at: 0,
                archived: false,
                archived_at: None,
            },
        ];
        assert_eq!(referenced_names(&state), vec!["a.png".to_string()]);
    }
}
