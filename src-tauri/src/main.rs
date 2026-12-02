//! BlueTodo Monitor entry point.
//!
//! Two modes:
//!
//! * default — start the desktop widget;
//! * `--selftest` — run the headless smoke test against a throw-away data
//!   directory, print a report and exit non-zero on the first failure. CI runs
//!   this against the *shipped* executable, so a broken link, a stripped-away
//!   resource or a regression in the command surface fails the build without a
//!   display server.
//!
//! `--version` and `--help` are also handled here so the binary is usable from a
//! terminal without launching a window.
//!
//! `TZ_OFFSET_MINUTES` is exported before the clock is first read. Windows does
//! not expose the local UTC offset through `std`, and pulling in `chrono` for one
//! value is not worth it, so the offset is computed once at start-up from
//! `GetTimeZoneInformation` and published for `bluetodo_core::clock`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // Console output is needed for the CLI modes; the shipped binary is a GUI
    // subsystem app, so attach to the parent console when one exists.
    if !args.is_empty() {
        attach_console();
    }

    for arg in &args {
        match arg.as_str() {
            "--selftest" | "-t" => return run_selftest(),
            "--version" | "-V" => {
                println!(
                    "BlueTodo {} (core {})",
                    env!("CARGO_PKG_VERSION"),
                    bluetodo_core::VERSION
                );
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            _ => {}
        }
    }

    publish_timezone_offset();
    ExitCode::from(bluetodo_lib::run() as u8)
}

/// Run the headless self-test against a temporary directory.
fn run_selftest() -> ExitCode {
    publish_timezone_offset();

    // A fresh temporary directory: the self-test must never touch the user's
    // real store, and the checks assume an empty starting state.
    let dir = match TempDir::new() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("cannot create a temporary directory: {e}");
            return ExitCode::from(4);
        }
    };

    let report = bluetodo_lib::selftest::run(dir.path());
    print!("{}", report.render());
    if report.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Print usage.
fn print_help() {
    println!(
        "BlueTodo {} — floating desktop todo widget",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    println!("USAGE:");
    println!("    bluetodo [OPTIONS]");
    println!();
    println!("OPTIONS:");
    println!("    -h, --help       Print this help and exit");
    println!("    -V, --version    Print the version and exit");
    println!("    -t, --selftest   Run the headless smoke test and exit");
    println!();
    println!("ENVIRONMENT:");
    println!("    BLUETODO_DATA_DIR      Override the data directory");
    println!("    TZ_OFFSET_MINUTES      Local UTC offset in minutes (set automatically)");
}

/// Attach to the parent console so `--selftest` output is visible from a shell.
///
/// The release binary is built for the Windows GUI subsystem, which has no
/// stdout of its own. Without this, CI would capture an empty log.
fn attach_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        // Fails harmlessly when there is no parent console (double-click launch).
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// Publish the local UTC offset for `bluetodo_core::clock`.
#[cfg(windows)]
fn publish_timezone_offset() {
    if let Some(minutes) = windows_offset_minutes() {
        std::env::set_var("TZ_OFFSET_MINUTES", minutes.to_string());
    }
}

/// Non-Windows builds read `TZ_OFFSET_MINUTES` from the environment directly;
/// nothing to publish.
#[cfg(not(windows))]
fn publish_timezone_offset() {}

/// Local UTC offset in minutes, read from `GetTimeZoneInformation`.
///
/// The returned value is `-(Bias + DaylightBias)` while daylight saving is in
/// effect and `-Bias` otherwise, because Win32 defines `Bias` as UTC minus local
/// (the opposite sign of every other API).
#[cfg(windows)]
fn windows_offset_minutes() -> Option<i32> {
    use windows_sys::Win32::System::SystemServices::TIME_ZONE_ID_DAYLIGHT;
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

    // SAFETY: `info` is a plain-old-data struct that the API only writes into;
    // the pointer is valid for the duration of the call and the return value is
    // a documented discriminant.
    let mut info = TIME_ZONE_INFORMATION::default();
    let status = unsafe { GetTimeZoneInformation(&mut info) };
    if status == u32::MAX {
        return None;
    }
    let bias = if status == TIME_ZONE_ID_DAYLIGHT {
        info.Bias + info.DaylightBias
    } else {
        info.Bias + info.StandardBias
    };
    let minutes = -bias;
    if (-720..=840).contains(&minutes) {
        Some(minutes)
    } else {
        None
    }
}

/// Minimal temporary-directory guard.
///
/// `tempfile` is a `dev-dependency` and therefore unavailable here, so this is the
/// ten-line version: create under the OS temp root with a collision-resistant
/// name, and remove the tree on drop so a self-test run leaves nothing behind.
struct TempDir {
    path: std::path::PathBuf,
}

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("bluetodo-selftest-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
