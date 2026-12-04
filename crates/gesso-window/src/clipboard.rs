//! Zero-dependency clipboard helper for `gesso-window` (`SPEC-012`).
//!
//! Always maintains an in-process clipboard buffer so copy/paste works reliably in
//! headless/sandboxed or minimal Linux environments, while opportunistically bridging
//! to standard Wayland (`wl-copy`/`wl-paste`) or X11 (`xclip`/`xsel`) utilities when
//! installed and a display session is active.

use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Debug, Default)]
pub struct Clipboard {
    internal: String,
    use_os: bool,
}

impl Clipboard {
    pub fn new() -> Self {
        Self {
            internal: String::new(),
            use_os: true,
        }
    }

    /// Create an in-memory-only clipboard (useful for deterministic headless tests).
    pub fn in_memory() -> Self {
        Self {
            internal: String::new(),
            use_os: false,
        }
    }

    /// Store `text` in the clipboard (in-process + OS Wayland/X11 bridge if available).
    pub fn set_text(&mut self, text: impl Into<String>) {
        let s = text.into();
        self.internal = s.clone();
        if !self.use_os {
            return;
        }
        if has_non_empty_env("WAYLAND_DISPLAY") && try_pipe_stdin("wl-copy", &[], &s) {
            return;
        }
        if has_non_empty_env("DISPLAY") {
            if try_pipe_stdin("xclip", &["-selection", "clipboard", "-in"], &s) {
                return;
            }
            let _ = try_pipe_stdin("xsel", &["--clipboard", "--input"], &s);
        }
    }

    /// Retrieve text from the OS clipboard (if available), falling back to the in-process buffer.
    pub fn get_text(&self) -> Option<String> {
        if self.use_os {
            if has_non_empty_env("WAYLAND_DISPLAY") {
                if let Some(os_txt) = try_read_stdout("wl-paste", &["--no-newline"]) {
                    if !os_txt.is_empty() {
                        return Some(os_txt);
                    }
                }
            }
            if has_non_empty_env("DISPLAY") {
                if let Some(os_txt) =
                    try_read_stdout("xclip", &["-selection", "clipboard", "-out"])
                {
                    if !os_txt.is_empty() {
                        return Some(os_txt);
                    }
                }
                if let Some(os_txt) = try_read_stdout("xsel", &["--clipboard", "--output"]) {
                    if !os_txt.is_empty() {
                        return Some(os_txt);
                    }
                }
            }
        }
        if self.internal.is_empty() {
            None
        } else {
            Some(self.internal.clone())
        }
    }
}

fn has_non_empty_env(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty())
}

fn try_pipe_stdin(bin: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().is_ok_and(|st| st.success())
}

fn try_read_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}
