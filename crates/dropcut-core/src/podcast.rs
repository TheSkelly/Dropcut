//! Podcast mode: one microphone and camera per speaker, switched automatically.
//!
//! [`plan_shots`] listens to every microphone and decides, moment by moment, whose
//! camera to show: the speaker whose mic is clearly loudest, a wide shot when
//! people talk over each other (if there is one), and otherwise whoever spoke last.
//! Short blips (a "yeah" from the listener) never cause a cut away. [`compose`]
//! then renders the switched picture plus the mixed audio to one file, which goes
//! through the rest of DropCut (silence cutting, captions, shorts) like any video.
//!
//! All files are assumed to start at the same moment (a shared recording). If they
//! do not, trim them to line up first.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::media::FfmpegPaths;
use crate::silence::FRAME_SECS;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PodcastSettings {
    /// Never show a camera for less than this many seconds.
    pub min_shot: f64,
    /// A speaker must be this many dB louder than the next mic to count as the only speaker.
    pub margin_db: f64,
    /// People must talk over each other for this long before the wide shot is used.
    pub overlap_seconds: f64,
}

impl Default for PodcastSettings {
    fn default() -> Self {
        Self { min_shot: 1.5, margin_db: 6.0, overlap_seconds: 0.8 }
    }
}

/// One stretch of the output showing one camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    pub start: f64,
    pub end: f64,
    /// Camera index: `0..speakers` for each speaker, `speakers` for the wide shot.
    pub camera: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Label {
    Speaker(usize),
    Overlap,
}

/// Moving average over `win` frames (edges use what is available).
fn smooth(levels: &[f32], win: usize) -> Vec<f32> {
    let half = win / 2;
    (0..levels.len())
        .map(|i| {
            let lo = i.saturating_sub(half);
            let hi = (i + half + 1).min(levels.len());
            levels[lo..hi].iter().sum::<f32>() / (hi - lo) as f32
        })
        .collect()
}

/// Decide the shots from each microphone's loudness (`levels[mic]`, 10 ms dBFS frames).
pub fn plan_shots(levels: &[Vec<f32>], settings: &PodcastSettings, has_wide: bool) -> Vec<Shot> {
    let n = levels.len();
    let frames = levels.iter().map(Vec::len).min().unwrap_or(0);
    if n == 0 || frames == 0 {
        return Vec::new();
    }
    let sm: Vec<Vec<f32>> = levels.iter().map(|l| smooth(&l[..frames], 30)).collect();

    // "Active" means well above the quiet floor, relative to how loud speech is here.
    let mut all: Vec<f32> = sm.iter().flatten().copied().collect();
    all.sort_by(f32::total_cmp);
    let speech = all[(all.len() * 90 / 100).min(all.len() - 1)];
    let active = (speech - 25.0).max(-70.0);

    // Raw label per frame; None = nobody clearly speaking (hold the last shot).
    let raw: Vec<Option<Label>> = (0..frames)
        .map(|f| {
            let mut best = (0usize, f32::MIN);
            let mut second = f32::MIN;
            for (k, m) in sm.iter().enumerate() {
                let l = m[f];
                if l > best.1 {
                    second = best.1;
                    best = (k, l);
                } else if l > second {
                    second = l;
                }
            }
            if best.1 < active {
                None
            } else if n > 1 && second > active && best.1 - second < settings.margin_db as f32 {
                Some(Label::Overlap)
            } else {
                Some(Label::Speaker(best.0))
            }
        })
        .collect();

    // Runs of equal labels.
    let mut runs: Vec<(Option<Label>, usize, usize)> = Vec::new(); // (label, start, end) frames
    for (i, l) in raw.iter().enumerate() {
        match runs.last_mut() {
            Some((pl, _, e)) if pl == l => *e = i + 1,
            _ => runs.push((*l, i, i + 1)),
        }
    }
    let secs = |a: usize, b: usize| (b - a) as f64 * FRAME_SECS;

    // A brief overlap is just two people interrupting each other: ignore it.
    for r in runs.iter_mut() {
        if r.0 == Some(Label::Overlap) && secs(r.1, r.2) < settings.overlap_seconds {
            r.0 = None;
        }
    }
    // Nobody speaking: keep whoever spoke last (or the first speaker, at the very start).
    let first_known = runs.iter().find_map(|r| r.0);
    let mut last = first_known;
    for r in runs.iter_mut() {
        match r.0 {
            Some(l) => last = Some(l),
            None => r.0 = last,
        }
    }
    let Some(fallback) = first_known else {
        return vec![Shot { start: 0.0, end: frames as f64 * FRAME_SECS, camera: 0 }];
    };
    for r in runs.iter_mut() {
        r.0 = r.0.or(Some(fallback));
    }

    // Merge adjacent equal labels, then absorb runs shorter than min_shot into a neighbour.
    let merge = |runs: &mut Vec<(Option<Label>, usize, usize)>| {
        let mut out: Vec<(Option<Label>, usize, usize)> = Vec::new();
        for r in runs.drain(..) {
            match out.last_mut() {
                Some(p) if p.0 == r.0 => p.2 = r.2,
                _ => out.push(r),
            }
        }
        *runs = out;
    };
    merge(&mut runs);
    loop {
        if runs.len() < 2 {
            break;
        }
        let Some(k) = (0..runs.len()).filter(|&k| secs(runs[k].1, runs[k].2) < settings.min_shot).min_by_key(|&k| runs[k].2 - runs[k].1) else {
            break;
        };
        // Give it to the longer neighbour, so the surviving shot is the established one.
        let prev = k.checked_sub(1).map(|p| runs[p].2 - runs[p].1);
        let next = runs.get(k + 1).map(|r| r.2 - r.1);
        let target = match (prev, next) {
            (Some(p), Some(nx)) => if p >= nx { k - 1 } else { k + 1 },
            (Some(_), None) => k - 1,
            (None, _) => k + 1,
        };
        let (a, b) = (runs[k].1, runs[k].2);
        if target < k {
            runs[target].2 = b;
        } else {
            runs[target].1 = a;
        }
        runs.remove(k);
        merge(&mut runs);
    }

    let wide = n;
    let mut shots: Vec<Shot> = Vec::new();
    let mut prev_cam = 0usize;
    for (l, a, b) in runs {
        let camera = match l {
            Some(Label::Speaker(k)) => k,
            Some(Label::Overlap) if has_wide => wide,
            _ => prev_cam, // overlap with no wide camera: stay on the current speaker
        };
        prev_cam = camera;
        match shots.last_mut() {
            Some(p) if p.camera == camera => p.end = b as f64 * FRAME_SECS,
            _ => shots.push(Shot { start: a as f64 * FRAME_SECS, end: b as f64 * FRAME_SECS, camera }),
        }
    }
    if let Some(f) = shots.first_mut() {
        f.start = 0.0;
    }
    shots
}

// ------------------------------------------------------------------ composing

/// Everything [`compose`] needs to know about one recording.
#[derive(Debug, Clone)]
pub struct Rig {
    /// One camera per speaker, in speaker order.
    pub cameras: Vec<PathBuf>,
    /// One microphone file per speaker, in the same order. Use the camera file itself
    /// if the microphone is recorded into it.
    pub mics: Vec<PathBuf>,
    /// Optional wide shot, used when people talk over each other.
    pub wide: Option<PathBuf>,
}

/// Output picture size and frame rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

impl Default for Canvas {
    fn default() -> Self {
        Self { width: 1920, height: 1080, fps: 30.0 }
    }
}

/// `between(t,a,b)+between(t,c,d)+...` for one camera's shots (commas escaped for a filter graph).
fn enable_expr(shots: &[Shot], camera: usize) -> String {
    shots
        .iter()
        .filter(|s| s.camera == camera)
        .map(|s| format!("between(t\\,{:.3}\\,{:.3})", s.start, s.end))
        .collect::<Vec<_>>()
        .join("+")
}

/// The ffmpeg `-filter_complex` graph. Inputs are the cameras (`0..cameras`), then the
/// wide shot if any, then each microphone file that is not a camera (as listed in
/// `audio_inputs`, which gives the ffmpeg input index to take audio from for each mic).
/// Outputs are `[v]` and `[a]`.
pub fn filter_graph(shots: &[Shot], videos: usize, audio_inputs: &[usize], canvas: Canvas) -> String {
    let (w, h, fps) = (canvas.width, canvas.height, canvas.fps);
    let mut g: Vec<String> = Vec::new();
    for i in 0..videos {
        g.push(format!(
            "[{i}:v:0]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps}[v{i}]"
        ));
    }
    // Camera 0 is the base picture; every other camera is laid over it while it is on air.
    let mut base = "v0".to_string();
    for cam in 1..videos {
        let expr = enable_expr(shots, cam);
        if expr.is_empty() {
            continue;
        }
        let out = format!("o{cam}");
        g.push(format!("[{base}][v{cam}]overlay=eof_action=pass:enable='{expr}'[{out}]"));
        base = out;
    }
    g.push(format!("[{base}]null[v]"));
    let mut mix: Vec<String> = Vec::new();
    for (k, input) in audio_inputs.iter().enumerate() {
        g.push(format!("[{input}:a:0]aresample=48000,aformat=channel_layouts=stereo[m{k}]"));
        mix.push(format!("[m{k}]"));
    }
    if mix.len() == 1 {
        g.push(format!("{}anull[a]", mix[0]));
    } else {
        g.push(format!("{}amix=inputs={}:normalize=0:duration=longest[a]", mix.concat(), mix.len()));
    }
    g.join(";\n")
}

/// Loudness of each microphone, aligned to the shortest.
pub fn mic_levels(paths: &FfmpegPaths, mics: &[PathBuf]) -> Result<Vec<Vec<f32>>> {
    mics.iter()
        .map(|m| {
            let samples = crate::media::decode_audio(paths, m)?;
            Ok(crate::silence::frame_levels_db(&samples, crate::media::ANALYSIS_RATE))
        })
        .collect()
}

/// Render the switched picture and mixed audio to `output`. `progress` gets 0..=1.
pub fn compose(
    paths: &FfmpegPaths,
    rig: &Rig,
    shots: &[Shot],
    canvas: Canvas,
    output: &Path,
    mut progress: impl FnMut(f64),
    cancel: Option<Arc<AtomicBool>>,
) -> Result<()> {
    if rig.cameras.is_empty() || rig.mics.len() != rig.cameras.len() {
        return Err(Error::Invalid("each speaker needs one camera and one microphone".into()));
    }
    if shots.is_empty() {
        return Err(Error::Invalid("nothing to compose".into()));
    }
    // Input order: cameras, wide, then microphone files that are not already a camera.
    let mut inputs: Vec<PathBuf> = rig.cameras.clone();
    if let Some(w) = &rig.wide {
        inputs.push(w.clone());
    }
    let videos = inputs.len();
    let mut audio_inputs = Vec::new();
    for m in &rig.mics {
        match inputs.iter().position(|p| p == m) {
            Some(i) => audio_inputs.push(i),
            None => {
                inputs.push(m.clone());
                audio_inputs.push(inputs.len() - 1);
            }
        }
    }
    let total = shots.last().map(|s| s.end).unwrap_or(0.0).max(0.001);
    let graph = filter_graph(shots, videos, &audio_inputs, canvas);
    let work = std::env::temp_dir().join(format!("dropcut-podcast-{}", std::process::id()));
    std::fs::create_dir_all(&work)?;
    std::fs::write(work.join("filter.txt"), &graph)?;
    if let Some(dir) = output.parent() {
        std::fs::create_dir_all(dir)?;
    }

    let mut cmd = paths.command(&paths.ffmpeg);
    cmd.args(["-nostdin", "-y", "-hide_banner", "-v", "error", "-progress", "pipe:1"]);
    for i in &inputs {
        cmd.arg("-i").arg(std::path::absolute(i)?);
    }
    cmd.arg("-filter_complex_script").arg(work.join("filter.txt"));
    cmd.args(["-map", "[v]", "-map", "[a]", "-t", &format!("{total:.3}")]);
    cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k"]);
    cmd.args(["-movflags", "+faststart"]).arg(std::path::absolute(output)?);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|source| Error::ToolMissing { tool: "ffmpeg".into(), source })?;
    let mut stderr = child.stderr.take().expect("stderr piped");
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let mut cancelled = false;
    for line in BufReader::new(child.stdout.take().expect("stdout piped")).lines() {
        let Ok(line) = line else { break };
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            let _ = child.kill();
            cancelled = true;
            break;
        }
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
            progress((us / 1_000_000.0 / total).clamp(0.0, 1.0));
        }
    }
    let status = child.wait()?;
    let err_text = err_reader.join().unwrap_or_default();
    let _ = std::fs::remove_dir_all(&work);
    if cancelled {
        let _ = std::fs::remove_file(output);
        return Err(Error::Cancelled);
    }
    if !status.success() {
        return Err(Error::ToolFailed { tool: "ffmpeg".into(), message: err_text.trim().to_string() });
    }
    progress(1.0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOUD: f32 = -18.0;
    const QUIET: f32 = -80.0;
    const BLEED: f32 = -45.0; // the other speaker's voice leaking into a mic

    /// Mic levels for a conversation: `turns` is (seconds, speaker); everyone else is `bleed`.
    fn convo(turns: &[(f64, Option<usize>)], speakers: usize, bleed: f32) -> Vec<Vec<f32>> {
        let mut m: Vec<Vec<f32>> = vec![Vec::new(); speakers];
        for (secs, who) in turns {
            for _ in 0..(secs * 100.0).round() as usize {
                for (k, mic) in m.iter_mut().enumerate() {
                    mic.push(match who {
                        Some(w) if *w == k => LOUD,
                        Some(_) => bleed,
                        None => QUIET,
                    });
                }
            }
        }
        m
    }

    /// Both speak at once.
    fn crosstalk(secs: f64, speakers: usize) -> Vec<Vec<f32>> {
        (0..speakers).map(|_| vec![LOUD; (secs * 100.0) as usize]).collect()
    }

    fn cat(parts: Vec<Vec<Vec<f32>>>) -> Vec<Vec<f32>> {
        let n = parts[0].len();
        (0..n).map(|k| parts.iter().flat_map(|p| p[k].clone()).collect()).collect()
    }

    fn cams(shots: &[Shot]) -> Vec<usize> {
        shots.iter().map(|s| s.camera).collect()
    }

    #[test]
    fn follows_who_is_speaking_despite_bleed() {
        let l = convo(&[(6.0, Some(0)), (6.0, Some(1)), (4.0, Some(0))], 2, BLEED);
        let shots = plan_shots(&l, &PodcastSettings::default(), false);
        assert_eq!(cams(&shots), vec![0, 1, 0], "{shots:?}");
        assert_eq!(shots[0].start, 0.0);
        assert!((shots[0].end - 6.0).abs() < 0.2 && (shots[1].end - 12.0).abs() < 0.2, "{shots:?}");
        assert!((shots.last().unwrap().end - 16.0).abs() < 0.02, "covers the whole recording");
    }

    #[test]
    fn shots_are_contiguous() {
        let l = convo(&[(5.0, Some(1)), (5.0, Some(0)), (3.0, None), (4.0, Some(1))], 2, BLEED);
        let shots = plan_shots(&l, &PodcastSettings::default(), false);
        for w in shots.windows(2) {
            assert!((w[0].end - w[1].start).abs() < 1e-9, "{shots:?}");
        }
    }

    #[test]
    fn a_short_interjection_does_not_cut_away() {
        // A talks 8 s, B says "yeah" for 0.5 s in the middle, A continues.
        let l = convo(&[(4.0, Some(0)), (0.5, Some(1)), (4.0, Some(0))], 2, BLEED);
        let shots = plan_shots(&l, &PodcastSettings::default(), false);
        assert_eq!(cams(&shots), vec![0], "{shots:?}");
    }

    #[test]
    fn silence_holds_the_last_speaker() {
        let l = convo(&[(5.0, Some(1)), (4.0, None), (5.0, Some(0))], 2, BLEED);
        let shots = plan_shots(&l, &PodcastSettings::default(), false);
        assert_eq!(cams(&shots), vec![1, 0], "{shots:?}");
        // The pause stays with speaker 1 (the one who had just spoken).
        assert!((shots[0].end - 9.0).abs() < 0.3, "{shots:?}");
    }

    #[test]
    fn leading_silence_starts_on_the_first_speaker() {
        let l = convo(&[(3.0, None), (5.0, Some(1))], 2, BLEED);
        let shots = plan_shots(&l, &PodcastSettings::default(), false);
        assert_eq!(cams(&shots), vec![1], "{shots:?}");
        assert_eq!(shots[0].start, 0.0);
    }

    #[test]
    fn crosstalk_goes_wide_only_when_there_is_a_wide_camera_and_it_lasts() {
        let l = cat(vec![convo(&[(5.0, Some(0))], 2, BLEED), crosstalk(2.0, 2), convo(&[(5.0, Some(1))], 2, BLEED)]);
        let with_wide = plan_shots(&l, &PodcastSettings::default(), true);
        assert_eq!(cams(&with_wide), vec![0, 2, 1], "wide camera index is the speaker count: {with_wide:?}");
        let without = plan_shots(&l, &PodcastSettings::default(), false);
        assert_eq!(cams(&without), vec![0, 1], "no wide camera: stay with the speaker: {without:?}");
        // A half-second of talking over each other is not worth a wide shot.
        let brief = cat(vec![convo(&[(5.0, Some(0))], 2, BLEED), crosstalk(0.5, 2), convo(&[(5.0, Some(0))], 2, BLEED)]);
        assert_eq!(cams(&plan_shots(&brief, &PodcastSettings::default(), true)), vec![0]);
    }

    #[test]
    fn short_turns_are_absorbed_into_the_established_speaker() {
        // 1 s from B between two long A turns, with the min shot at 1.5 s.
        let l = convo(&[(6.0, Some(0)), (1.0, Some(1)), (6.0, Some(0))], 2, BLEED);
        assert_eq!(cams(&plan_shots(&l, &PodcastSettings::default(), false)), vec![0]);
        // But with a lower minimum it is kept.
        let s = PodcastSettings { min_shot: 0.5, ..Default::default() };
        assert_eq!(cams(&plan_shots(&l, &s, false)), vec![0, 1, 0]);
    }

    #[test]
    fn three_speakers_and_one_mic_and_empty_input() {
        let l = convo(&[(5.0, Some(2)), (5.0, Some(0)), (5.0, Some(1))], 3, BLEED);
        assert_eq!(cams(&plan_shots(&l, &PodcastSettings::default(), false)), vec![2, 0, 1]);
        let one = convo(&[(5.0, Some(0))], 1, BLEED);
        assert_eq!(cams(&plan_shots(&one, &PodcastSettings::default(), false)), vec![0]);
        assert!(plan_shots(&[], &PodcastSettings::default(), false).is_empty());
        assert!(plan_shots(&[vec![], vec![]], &PodcastSettings::default(), false).is_empty());
    }

    #[test]
    fn graph_overlays_each_other_camera_during_its_shots() {
        let shots = vec![
            Shot { start: 0.0, end: 5.0, camera: 0 },
            Shot { start: 5.0, end: 9.0, camera: 1 },
            Shot { start: 9.0, end: 12.0, camera: 0 },
            Shot { start: 12.0, end: 14.0, camera: 1 },
        ];
        let g = filter_graph(&shots, 2, &[0, 1], Canvas::default());
        assert!(g.contains("[0:v:0]scale=1920:1080"), "{g}");
        assert!(g.contains("[v0][v1]overlay=eof_action=pass:enable='between(t\\,5.000\\,9.000)+between(t\\,12.000\\,14.000)'[o1]"), "{g}");
        assert!(g.contains("[o1]null[v]"));
        assert!(g.contains("[m0][m1]amix=inputs=2:normalize=0:duration=longest[a]"));
    }

    #[test]
    fn graph_skips_unused_cameras_and_handles_one_mic() {
        let shots = vec![Shot { start: 0.0, end: 5.0, camera: 0 }];
        let g = filter_graph(&shots, 3, &[2], Canvas::default());
        assert!(!g.contains("overlay"), "no camera but the first is ever shown: {g}");
        assert!(g.contains("[v0]null[v]") && g.contains("[m0]anull[a]"), "{g}");
    }

    #[test]
    fn compose_rejects_a_mismatched_rig() {
        let paths = FfmpegPaths::default();
        let shots = vec![Shot { start: 0.0, end: 1.0, camera: 0 }];
        let rig = Rig { cameras: vec!["a.mp4".into(), "b.mp4".into()], mics: vec!["a.wav".into()], wide: None };
        assert!(compose(&paths, &rig, &shots, Canvas::default(), Path::new("o.mp4"), |_| {}, None).is_err());
        let ok = Rig { cameras: vec!["a.mp4".into()], mics: vec!["a.wav".into()], wide: None };
        assert!(compose(&paths, &ok, &[], Canvas::default(), Path::new("o.mp4"), |_| {}, None).is_err());
    }
}
