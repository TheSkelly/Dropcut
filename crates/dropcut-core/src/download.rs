//! Getting a video from a link with `yt-dlp`.
//!
//! DropCut does not bundle yt-dlp: sites change often and a bundled copy goes
//! stale, so it uses the one the user has installed (or one sitting next to
//! the app). Only download videos you own or have permission to use.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::media::FfmpegPaths;
use crate::{Error, Result};

const PROGRESS_MARKER: &str = "DROPCUT_PROGRESS";
const FILE_MARKER: &str = "DROPCUT_FILE:";

/// Accept only plain http(s) links. Anything else (file paths, `-o` style
/// options, other schemes, whitespace tricks) is refused before it gets near a program.
pub fn validate_url(input: &str) -> Result<String> {
    let url = input.trim();
    let bad = || Error::Invalid("That doesn't look like a web link. Paste a full address starting with https://".into());
    if url.len() > 2048 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad());
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(bad)?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.starts_with('-') || host.starts_with('.') {
        return Err(bad());
    }
    Ok(url.to_string())
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    }
}

/// Where a yt-dlp might be: next to the app, in `extra_dir`, on `PATH`, and the
/// usual install folders (macOS apps launched from Finder do not see the shell's `PATH`).
fn candidate_dirs(extra_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = extra_dir {
        dirs.push(d.to_path_buf());
    }
    if let Some(p) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&p));
    }
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        dirs.push(Path::new(&home).join(".local").join("bin"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(Path::new(&local).join("Microsoft").join("WinGet").join("Links"));
    }
    dirs
}

/// The first yt-dlp found, if any.
pub fn find_ytdlp(extra_dir: Option<&Path>) -> Option<PathBuf> {
    candidate_dirs(extra_dir).into_iter().map(|d| d.join(exe_name())).find(|p| p.is_file())
}

/// Plain-words install hint for this operating system.
pub fn install_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Install it once with Homebrew: brew install yt-dlp"
    } else if cfg!(windows) {
        "Install it once with: winget install yt-dlp.yt-dlp"
    } else {
        "Install it with your package manager (for example: pipx install yt-dlp)"
    }
}

/// `"DROPCUT_PROGRESS  45.3%"` -> `Some(0.453)`.
fn parse_progress(line: &str) -> Option<f64> {
    let rest = line.trim().strip_prefix(PROGRESS_MARKER)?.trim();
    let pct: f64 = rest.trim_end_matches('%').trim().parse().ok()?;
    Some((pct / 100.0).clamp(0.0, 1.0))
}

/// Download `url` into `out_dir` (as an MP4 up to 1080p) and return the file.
/// `progress` receives 0..=1. Playlists are ignored: only the one video is fetched.
pub fn download(
    paths: &FfmpegPaths,
    ytdlp: &Path,
    url: &str,
    out_dir: &Path,
    mut progress: impl FnMut(f64),
    cancel: Option<Arc<AtomicBool>>,
) -> Result<PathBuf> {
    let url = validate_url(url)?;
    std::fs::create_dir_all(out_dir)?;
    let template = out_dir.join("%(title).80B [%(id)s].%(ext)s");

    let mut cmd = paths.command(ytdlp);
    cmd.args([
        "--no-playlist",
        "--no-warnings",
        "--newline",
        "--progress",
        "--windows-filenames",
        "--no-simulate",
        // Prefer H.264 + AAC so the in-app preview can play it.
        "-f",
        "bv*[height<=1080]+ba/b[height<=1080]/b",
        "-S",
        "vcodec:h264,res,acodec:m4a",
        "--merge-output-format",
        "mp4",
        "--progress-template",
        &format!("download:{PROGRESS_MARKER} %(progress._percent_str)s"),
        "--print",
        &format!("after_move:{FILE_MARKER}%(filepath)s"),
    ]);
    // Point yt-dlp at our ffmpeg when we have a real path (a bare name is already on PATH).
    if paths.ffmpeg.is_absolute() {
        cmd.arg("--ffmpeg-location").arg(&paths.ffmpeg);
    }
    cmd.arg("-o").arg(&template);
    // `--` ends option parsing, so a link can never be read as an option.
    cmd.arg("--").arg(&url).stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|source| Error::ToolMissing { tool: "yt-dlp".into(), source })?;
    let mut stderr = child.stderr.take().expect("stderr piped");
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let mut file: Option<PathBuf> = None;
    let mut cancelled = false;
    for line in BufReader::new(child.stdout.take().expect("stdout piped")).lines() {
        let Ok(line) = line else { break };
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            let _ = child.kill();
            cancelled = true;
            break;
        }
        if let Some(p) = parse_progress(&line) {
            progress(p);
        } else if let Some(path) = line.trim().strip_prefix(FILE_MARKER) {
            file = Some(PathBuf::from(path.trim()));
        }
    }
    let status = child.wait()?;
    let err_text = err_reader.join().unwrap_or_default();
    if cancelled {
        return Err(Error::Cancelled);
    }
    if !status.success() {
        let msg: Vec<&str> = err_text.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = msg.iter().rev().take(3).rev().cloned().collect::<Vec<_>>().join(" ");
        return Err(Error::ToolFailed { tool: "yt-dlp".into(), message: if tail.is_empty() { "download failed".into() } else { tail } });
    }
    match file.filter(|p| p.is_file()) {
        Some(p) => {
            progress(1.0);
            Ok(p)
        }
        None => Err(Error::Invalid("The download finished but no video file was found.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_normal_links_and_trims() {
        assert_eq!(validate_url("  https://youtu.be/abc123?t=5 ").unwrap(), "https://youtu.be/abc123?t=5");
        assert!(validate_url("http://example.com/video.mp4").is_ok());
        assert!(validate_url("https://www.youtube.com/watch?v=x&list=y").is_ok());
    }

    #[test]
    fn refuses_anything_that_is_not_a_plain_web_link() {
        for bad in [
            "", "   ", "youtube.com/watch?v=1", "ftp://example.com/a.mp4", "file:///etc/passwd", "/home/me/video.mp4",
            "C:\\Users\\me\\video.mp4", "--exec rm -rf /", "-o /tmp/x", "https://", "https:///nohost", "https://-evil.com",
            "https://a.com/x y", "https://a.com/x\n--exec id", "javascript:alert(1)", "https://.com",
        ] {
            assert!(validate_url(bad).is_err(), "should refuse {bad:?}");
        }
        assert!(validate_url(&format!("https://a.com/{}", "x".repeat(3000))).is_err());
    }

    #[test]
    fn progress_lines_parse() {
        assert!((parse_progress("DROPCUT_PROGRESS  45.3%").unwrap() - 0.453).abs() < 1e-9);
        assert_eq!(parse_progress("  DROPCUT_PROGRESS 100%  "), Some(1.0));
        assert_eq!(parse_progress("DROPCUT_PROGRESS NA%"), None);
        assert_eq!(parse_progress("[download] 10%"), None);
        assert_eq!(parse_progress("DROPCUT_PROGRESS 250%"), Some(1.0));
    }

    #[test]
    fn finds_ytdlp_in_the_extra_dir_only_if_it_is_a_file() {
        let dir = std::env::temp_dir().join(format!("dropcut-ytdlp-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A directory with the right name must not count.
        std::fs::create_dir_all(dir.join(exe_name())).unwrap();
        assert_ne!(find_ytdlp(Some(&dir)), Some(dir.join(exe_name())));
        std::fs::remove_dir_all(dir.join(exe_name())).unwrap();
        std::fs::write(dir.join(exe_name()), "x").unwrap();
        assert_eq!(find_ytdlp(Some(&dir)), Some(dir.join(exe_name())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_hint_names_the_tool() {
        assert!(install_hint().contains("yt-dlp"));
    }
}
