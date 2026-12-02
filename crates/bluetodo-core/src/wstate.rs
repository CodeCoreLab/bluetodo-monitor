//! Window geometry persistence.
//!
//! Geometry is stored in **logical** pixels (device-independent), matching v1's
//! `window.ini`, so a file written at 100% scaling still opens at a sensible
//! size at 200%. Conversion to and from device pixels happens in the host layer,
//! which is the only place that knows the current monitor DPI.

use crate::error::{Error, ErrorCode, Result};

/// Smallest allowed logical width.
pub const MIN_LOGICAL_W: u32 = 340;
/// Largest allowed logical width.
pub const MAX_LOGICAL_W: u32 = 620;
/// Smallest allowed logical height.
pub const MIN_LOGICAL_H: u32 = 460;
/// Largest allowed logical height.
pub const MAX_LOGICAL_H: u32 = 920;
/// Default logical width, matching v1.
pub const DEFAULT_LOGICAL_W: u32 = 380;
/// Default logical height, matching v1.
pub const DEFAULT_LOGICAL_H: u32 = 680;
/// Height of the compact bar with normal font.
pub const COMPACT_H: u32 = 48;
/// Height of the compact bar with the XL accessibility font.
pub const COMPACT_H_XLARGE: u32 = 72;

/// Saved window geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowState {
    /// X position in device pixels, if previously saved.
    pub x: Option<i32>,
    /// Y position in device pixels, if previously saved.
    pub y: Option<i32>,
    /// Expanded width in logical pixels.
    pub width: u32,
    /// Expanded height in logical pixels.
    pub height: u32,
    /// Whether the window stays above other windows.
    pub topmost: bool,
    /// Whether the window is collapsed to the compact bar.
    pub compact: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: DEFAULT_LOGICAL_W,
            height: DEFAULT_LOGICAL_H,
            topmost: true,
            compact: false,
        }
    }
}

fn clamp_u32(value: u32, lo: u32, hi: u32) -> u32 {
    value.max(lo).min(hi)
}

impl WindowState {
    /// Normalise every field into its documented range.
    pub fn clamp(&mut self) {
        self.width = clamp_u32(self.width, MIN_LOGICAL_W, MAX_LOGICAL_W);
        self.height = clamp_u32(self.height, MIN_LOGICAL_H, MAX_LOGICAL_H);
    }

    /// Parse the `key=value` lines of `window.ini`.
    ///
    /// Unknown keys are ignored and malformed values fall back to defaults,
    /// because a corrupt geometry file must never prevent the app from opening.
    pub fn parse(text: &str) -> Self {
        let mut state = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match key.as_str() {
                "x" => state.x = value.parse().ok(),
                "y" => state.y = value.parse().ok(),
                "w" | "width" => {
                    if let Ok(v) = value.parse::<u32>() {
                        state.width = v;
                    }
                }
                "h" | "height" => {
                    if let Ok(v) = value.parse::<u32>() {
                        state.height = v;
                    }
                }
                "topmost" => state.topmost = value != "0" && !value.eq_ignore_ascii_case("false"),
                "compact" => state.compact = value == "1" || value.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
        state.clamp();
        state
    }

    /// Render as `window.ini` text.
    pub fn to_ini(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        // `write!` into the existing buffer instead of `push_str(&format!(..))`:
        // one allocation rather than two per line. Writing to a `String` cannot
        // fail, so the result is discarded.
        if let Some(x) = self.x {
            let _ = writeln!(out, "x={x}");
        }
        if let Some(y) = self.y {
            let _ = writeln!(out, "y={y}");
        }
        let _ = writeln!(out, "w={}", self.width);
        let _ = writeln!(out, "h={}", self.height);
        let _ = writeln!(out, "topmost={}", i32::from(self.topmost));
        let _ = writeln!(out, "compact={}", i32::from(self.compact));
        out
    }

    /// Compact-bar height for the given font tier.
    pub fn compact_height(font_size: &str) -> u32 {
        if font_size == "xlarge" {
            COMPACT_H_XLARGE
        } else {
            COMPACT_H
        }
    }
}

/// Convert logical pixels to device pixels at `scale` (1.0 == 96 DPI).
///
/// Rounds away from zero on `.5` so a 6px resize grip stays 6px rather than
/// collapsing to 5 at 125% scaling.
pub fn logical_to_device(logical: u32, scale: f64) -> i32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (f64::from(logical) * scale).round() as i32
}

/// Convert device pixels back to logical pixels at `scale`.
pub fn device_to_logical(device: i32, scale: f64) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let logical = (f64::from(device) / scale).round();
    if logical <= 0.0 {
        0
    } else {
        logical as u32
    }
}

/// Validate a resize direction token coming from the front end.
pub fn is_valid_resize_dir(dir: &str) -> bool {
    matches!(dir, "n" | "s" | "e" | "w" | "nw" | "ne" | "sw" | "se")
}

/// Clamp a window origin so at least part of it stays on screen.
///
/// Prevents a saved position on a monitor that no longer exists from opening the
/// window off-screen where the user cannot reach it.
pub fn clamp_origin(
    x: i32,
    y: i32,
    win_w: i32,
    win_h: i32,
    area: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (left, top, right, bottom) = area;
    let max_x = (right - win_w).max(left);
    let max_y = (bottom - win_h).max(top);
    (x.max(left).min(max_x), y.max(top).min(max_y))
}

/// Parse failure that callers may choose to ignore.
pub fn parse_or_default(text: &str) -> Result<WindowState> {
    if text.trim().is_empty() {
        return Err(Error::new(
            ErrorCode::WindowInvalid,
            "empty geometry document",
        ));
    }
    Ok(WindowState::parse(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_v1() {
        let state = WindowState::default();
        assert_eq!(state.width, 380);
        assert_eq!(state.height, 680);
        assert!(state.topmost);
    }

    #[test]
    fn roundtrip_preserves_all_fields() {
        let state = WindowState {
            x: Some(-100),
            y: Some(48),
            width: 420,
            height: 700,
            topmost: false,
            compact: true,
        };
        let parsed = WindowState::parse(&state.to_ini());
        assert_eq!(parsed, state);
    }

    #[test]
    fn legacy_v1_file_without_compact_key_parses() {
        // v1 wrote exactly these five lines and no `compact` key.
        let parsed = WindowState::parse("x=10\ny=20\nw=400\nh=650\ntopmost=0\n");
        assert_eq!(parsed.width, 400);
        assert_eq!(parsed.height, 650);
        assert!(!parsed.topmost);
        assert!(!parsed.compact, "missing key must default to expanded");
    }

    #[test]
    fn out_of_range_sizes_are_clamped_on_load() {
        let parsed = WindowState::parse("w=9999\nh=1\n");
        assert_eq!(parsed.width, MAX_LOGICAL_W);
        assert_eq!(parsed.height, MIN_LOGICAL_H);
    }

    #[test]
    fn garbage_lines_do_not_prevent_opening() {
        let parsed = WindowState::parse("x=abc\nnot a pair\nw=\nh=700\n");
        assert_eq!(parsed.x, None);
        assert_eq!(parsed.height, 700);
    }

    #[test]
    fn dpi_conversion_roundtrips_common_scales() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for logical in [340u32, 380, 460, 620, 920] {
                let device = logical_to_device(logical, scale);
                let back = device_to_logical(device, scale);
                assert_eq!(back, logical, "logical {logical} at scale {scale}");
            }
        }
    }

    #[test]
    fn degenerate_scale_does_not_produce_zero_geometry() {
        assert_eq!(logical_to_device(380, 0.0), 380);
        assert_eq!(logical_to_device(380, f64::NAN), 380);
        assert!(device_to_logical(380, 0.0) > 0);
    }

    #[test]
    fn compact_height_tracks_the_accessibility_font() {
        assert_eq!(WindowState::compact_height("normal"), 48);
        assert_eq!(WindowState::compact_height("xlarge"), 72);
        assert_eq!(WindowState::compact_height("large"), 48);
    }

    #[test]
    fn origin_is_pulled_back_onto_the_screen() {
        let area = (0, 0, 1920, 1080);
        assert_eq!(clamp_origin(5000, 5000, 380, 680, area), (1540, 400));
        assert_eq!(clamp_origin(-500, -500, 380, 680, area), (0, 0));
        // Already valid positions are untouched.
        assert_eq!(clamp_origin(100, 50, 380, 680, area), (100, 50));
    }

    #[test]
    fn resize_directions_are_validated() {
        for good in ["n", "s", "e", "w", "nw", "ne", "sw", "se"] {
            assert!(is_valid_resize_dir(good));
        }
        for bad in ["", "north", "NE", "n s", "n;s"] {
            assert!(!is_valid_resize_dir(bad));
        }
    }
}
