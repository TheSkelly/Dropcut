//! Face-following 9:16 reframing for vertical shorts.
//!
//! The pipeline is deliberately split so everything except the neural net can
//! be unit tested with plain numbers:
//!
//! 1. [`sample_frames`] pulls small RGB frames out of ffmpeg a few times a second.
//! 2. A [`FaceDetector`] finds faces in each frame ([`UltraFace`], a 1 MB
//!    model that runs on the CPU through pure-Rust `tract`; feature `faces`).
//! 3. [`pick_subjects`] follows one person over time (it won't flip between
//!    two people just because one is momentarily larger).
//! 4. [`smooth`] turns the raw positions into a calm camera path: gaps are
//!    bridged, glitches removed, small drift ignored, real moves eased in.
//! 5. [`to_output_keys`] moves that path onto the edited timeline, and
//!    [`crate::shorts::vertical_filter`] turns it into an ffmpeg crop that
//!    pans with the speaker.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;

use crate::media::FfmpegPaths;
use crate::timeline::Timeline;
use crate::{Error, Result};

/// Detector input size. Frames are scaled to exactly this before detection.
pub const DET_W: usize = 320;
pub const DET_H: usize = 240;
const FRAME_BYTES: usize = DET_W * DET_H * 3;

/// A face, everything normalised to 0..1 of the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    pub cx: f64,
    pub cy: f64,
    pub w: f64,
    pub h: f64,
    pub score: f32,
}

impl Face {
    pub fn area(&self) -> f64 {
        self.w * self.h
    }
}

pub trait FaceDetector {
    /// `rgb` is `DET_W * DET_H * 3` bytes, row-major RGB.
    fn detect(&mut self, rgb: &[u8]) -> Result<Vec<Face>>;
}

// ------------------------------------------------------------ detection output

fn iou(a: &Face, b: &Face) -> f64 {
    let (ax1, ax2, ay1, ay2) = (a.cx - a.w / 2.0, a.cx + a.w / 2.0, a.cy - a.h / 2.0, a.cy + a.h / 2.0);
    let (bx1, bx2, by1, by2) = (b.cx - b.w / 2.0, b.cx + b.w / 2.0, b.cy - b.h / 2.0, b.cy + b.h / 2.0);
    let iw = (ax2.min(bx2) - ax1.max(bx1)).max(0.0);
    let ih = (ay2.min(by2) - ay1.max(by1)).max(0.0);
    let inter = iw * ih;
    let union = a.area() + b.area() - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// Turn the model's raw tensors into faces: `scores` is `[n, 2]` (background,
/// face), `boxes` is `[n, 4]` as normalised `x1, y1, x2, y2`. Boxes below
/// `threshold` are dropped and overlapping ones merged (non-maximum suppression).
pub fn decode_detections(scores: &[f32], boxes: &[f32], threshold: f32) -> Vec<Face> {
    let n = (scores.len() / 2).min(boxes.len() / 4);
    let mut found: Vec<Face> = (0..n)
        .filter_map(|i| {
            let p = scores[i * 2 + 1];
            if p < threshold {
                return None;
            }
            let b = &boxes[i * 4..i * 4 + 4];
            let (x1, y1) = (b[0].clamp(0.0, 1.0) as f64, b[1].clamp(0.0, 1.0) as f64);
            let (x2, y2) = (b[2].clamp(0.0, 1.0) as f64, b[3].clamp(0.0, 1.0) as f64);
            if x2 <= x1 || y2 <= y1 {
                return None;
            }
            Some(Face { cx: (x1 + x2) / 2.0, cy: (y1 + y2) / 2.0, w: x2 - x1, h: y2 - y1, score: p })
        })
        .collect();
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Face> = Vec::new();
    for f in found {
        if kept.iter().all(|k| iou(k, &f) < 0.3) {
            kept.push(f);
        }
    }
    kept
}

#[cfg(feature = "faces")]
mod ultra {
    use super::*;
    use tract_onnx::prelude::*;

    const MODEL: &[u8] = include_bytes!("../models/version-RFB-320.onnx");

    /// Ultra-Light-Fast-Generic-Face-Detector (RFB-320), MIT licensed.
    pub struct UltraFace {
        model: TypedRunnableModel<TypedModel>,
        pub threshold: f32,
    }

    impl UltraFace {
        pub fn new() -> Result<Self> {
            let fail = |e: TractError| Error::Invalid(format!("face model failed to load: {e}"));
            let model = tract_onnx::onnx()
                .model_for_read(&mut std::io::Cursor::new(MODEL))
                .map_err(fail)?
                .with_input_fact(0, f32::fact([1, 3, DET_H, DET_W]).into())
                .map_err(fail)?
                .into_optimized()
                .map_err(fail)?
                .into_runnable()
                .map_err(fail)?;
            Ok(Self { model, threshold: 0.7 })
        }
    }

    impl FaceDetector for UltraFace {
        fn detect(&mut self, rgb: &[u8]) -> Result<Vec<Face>> {
            if rgb.len() != FRAME_BYTES {
                return Err(Error::Invalid("face detector got a frame of the wrong size".into()));
            }
            let fail = |e: TractError| Error::Invalid(format!("face detection failed: {e}"));
            let input: Tensor = tract_ndarray::Array4::from_shape_fn((1, 3, DET_H, DET_W), |(_, c, y, x)| {
                (rgb[(y * DET_W + x) * 3 + c] as f32 - 127.0) / 128.0
            })
            .into();
            let out = self.model.run(tvec!(input.into())).map_err(fail)?;
            let scores = out[0].to_array_view::<f32>().map_err(fail)?;
            let boxes = out[1].to_array_view::<f32>().map_err(fail)?;
            let (s, b) = (scores.as_slice().unwrap_or(&[]), boxes.as_slice().unwrap_or(&[]));
            Ok(decode_detections(s, b, self.threshold))
        }
    }
}

#[cfg(feature = "faces")]
pub use ultra::UltraFace;

// ------------------------------------------------------------------- sampling

/// Decode `[start, end)` of `input` to `fps` small RGB frames and call
/// `each(source_time, rgb)` for every one. Stops early if `each` errors.
pub fn sample_frames(
    paths: &FfmpegPaths,
    input: &Path,
    start: f64,
    end: f64,
    fps: f64,
    mut each: impl FnMut(f64, &[u8]) -> Result<()>,
) -> Result<()> {
    let vf = format!("fps={fps},scale={DET_W}:{DET_H}:flags=bilinear,format=rgb24");
    let mut child = paths
        .command(&paths.ffmpeg)
        .args(["-nostdin", "-v", "error", "-ss"])
        .arg(format!("{start:.3}"))
        .arg("-t")
        .arg(format!("{:.3}", (end - start).max(0.0)))
        .arg("-i")
        .arg(input)
        .args(["-an", "-vf", &vf, "-f", "rawvideo", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|source| Error::ToolMissing { tool: "ffmpeg".into(), source })?;
    let mut out = child.stdout.take().expect("stdout piped");
    let mut buf = vec![0u8; FRAME_BYTES];
    let mut i = 0usize;
    let result = loop {
        match out.read_exact(&mut buf) {
            Ok(()) => {
                if let Err(e) = each(start + i as f64 / fps, &buf) {
                    break Err(e);
                }
                i += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break Ok(()),
            Err(e) => break Err(e.into()),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

// ------------------------------------------------------------------- tracking

/// A face this far (normalised x) from the one being followed is the same person.
const SAME_PERSON: f64 = 0.2;
/// Samples with no matching face before switching to someone else (~1.3 s at 3 fps).
const SWITCH_AFTER: usize = 4;

/// Follow one person through the clip. Returns `(time, face_centre_x)` per
/// sample, `None` while the subject is not visible. The subject only changes
/// after nobody resembling them has been seen for a while, so two people
/// talking don't make the camera ping-pong.
pub fn pick_subjects(frames: &[(f64, Vec<Face>)]) -> Vec<(f64, Option<f64>)> {
    let mut cur: Option<f64> = None;
    let mut missing = 0usize;
    let largest = |faces: &[Face]| faces.iter().copied().max_by(|a, b| a.area().total_cmp(&b.area()));
    frames
        .iter()
        .map(|(t, faces)| {
            if faces.is_empty() {
                missing += 1;
                return (*t, None);
            }
            let chosen = match cur {
                Some(c) => {
                    let near = faces
                        .iter()
                        .copied()
                        .filter(|f| (f.cx - c).abs() <= SAME_PERSON)
                        .min_by(|a, b| (a.cx - c).abs().total_cmp(&(b.cx - c).abs()));
                    match near {
                        Some(f) => {
                            missing = 0;
                            Some(f)
                        }
                        None => {
                            missing += 1;
                            if missing >= SWITCH_AFTER {
                                missing = 0;
                                largest(faces)
                            } else {
                                None
                            }
                        }
                    }
                }
                None => largest(faces),
            };
            if let Some(f) = chosen {
                cur = Some(f.cx);
            }
            (*t, chosen.map(|f| f.cx))
        })
        .collect()
}

/// Moves smaller than this (fraction of frame width) are ignored.
const DEADBAND: f64 = 0.025;
/// Jumps bigger than this are treated as a cut or a speaker change and followed at once.
const SNAP: f64 = 0.30;
/// How quickly a real move is followed (0..1 per sample).
const EASE: f64 = 0.35;

/// Calm camera path from raw subject positions: bridge gaps, drop one-frame
/// glitches (median of 5), hold still through small drift and ease into real
/// moves. Empty if the subject was never seen.
pub fn smooth(samples: &[(f64, Option<f64>)]) -> Vec<(f64, f64)> {
    let known: Vec<(f64, f64)> = samples.iter().filter_map(|(t, c)| c.map(|c| (*t, c))).collect();
    if known.is_empty() {
        return Vec::new();
    }
    // Fill gaps by linear interpolation, holding the ends.
    let filled: Vec<f64> = samples
        .iter()
        .map(|(t, _)| {
            let after = known.iter().position(|(kt, _)| kt >= t);
            match after {
                None => known.last().unwrap().1,
                Some(0) => known[0].1,
                Some(i) => {
                    let ((t0, c0), (t1, c1)) = (known[i - 1], known[i]);
                    if t1 - t0 <= 1e-9 {
                        c1
                    } else {
                        c0 + (c1 - c0) * (t - t0) / (t1 - t0)
                    }
                }
            }
        })
        .collect();
    // Median of 5 removes single-sample detector glitches.
    let med: Vec<f64> = (0..filled.len())
        .map(|i| {
            let lo = i.saturating_sub(2);
            let hi = (i + 3).min(filled.len());
            let mut w = filled[lo..hi].to_vec();
            w.sort_by(f64::total_cmp);
            w[w.len() / 2]
        })
        .collect();
    let mut cur = med[0];
    samples
        .iter()
        .zip(&med)
        .map(|((t, _), &v)| {
            let d = v - cur;
            if d.abs() > SNAP {
                cur = v;
            } else if d.abs() > DEADBAND {
                cur += EASE * d;
            }
            (*t, cur)
        })
        .collect()
}

/// Everything [`track_faces`] learned about a clip.
#[derive(Debug, Clone, Default)]
pub struct Track {
    /// Smoothed `(source_time, centre_x)`; empty if no face was ever found.
    pub path: Vec<(f64, f64)>,
    /// Frames sampled, and how many of them had a face.
    pub frames: usize,
    pub with_faces: usize,
}

impl Track {
    /// Enough of the clip had a face for panning to be trustworthy.
    pub fn is_usable(&self) -> bool {
        self.frames > 0 && !self.path.is_empty() && self.with_faces as f64 >= 0.25 * self.frames as f64
    }
}

/// Run `detector` over `[start, end)` of `input` at `fps` frames a second.
pub fn detect_frames(
    paths: &FfmpegPaths,
    input: &Path,
    start: f64,
    end: f64,
    detector: &mut dyn FaceDetector,
    fps: f64,
    mut progress: impl FnMut(f64),
) -> Result<Vec<(f64, Vec<Face>)>> {
    let total = ((end - start) * fps).max(1.0);
    let mut frames: Vec<(f64, Vec<Face>)> = Vec::new();
    sample_frames(paths, input, start, end, fps, |t, rgb| {
        frames.push((t, detector.detect(rgb)?));
        progress((frames.len() as f64 / total).min(1.0));
        Ok(())
    })?;
    Ok(frames)
}

/// Follow one speaker through already-detected frames.
pub fn track_from_frames(frames: &[(f64, Vec<Face>)]) -> Track {
    let with_faces = frames.iter().filter(|(_, f)| !f.is_empty()).count();
    Track { path: smooth(&pick_subjects(frames)), frames: frames.len(), with_faces }
}

/// Detect and follow the speaker between `start` and `end` of `input`.
pub fn track_faces(
    paths: &FfmpegPaths,
    input: &Path,
    start: f64,
    end: f64,
    detector: &mut dyn FaceDetector,
    fps: f64,
    progress: impl FnMut(f64),
) -> Result<Track> {
    Ok(track_from_frames(&detect_frames(paths, input, start, end, detector, fps, progress)?))
}

// ---------------------------------------------------------------- two people

/// Two faces this far apart (fraction of frame width) are two people, not one
/// face detected twice or a face and its reflection.
const SPLIT_MIN_SEPARATION: f64 = 0.22;
/// The smaller face must be at least this fraction of the larger's area, or the
/// second "person" is probably someone in the background.
const SPLIT_MIN_SIZE_RATIO: f64 = 0.4;
/// Share of frames that must show both people before a split layout is used.
const SPLIT_MIN_SHARE: f64 = 0.4;

/// The two main people in a frame as `(left, right)`, if there are two.
pub fn two_faces(faces: &[Face]) -> Option<(Face, Face)> {
    let mut by_size: Vec<Face> = faces.to_vec();
    by_size.sort_by(|a, b| b.area().total_cmp(&a.area()));
    let (big, small) = (*by_size.first()?, *by_size.get(1)?);
    if small.area() < SPLIT_MIN_SIZE_RATIO * big.area() || (big.cx - small.cx).abs() < SPLIT_MIN_SEPARATION {
        return None;
    }
    Some(if big.cx < small.cx { (big, small) } else { (small, big) })
}

/// Camera paths for a two-person split-screen: one per person, in source time.
#[derive(Debug, Clone, Default)]
pub struct SplitTrack {
    pub left: Vec<(f64, f64)>,
    pub right: Vec<(f64, f64)>,
    /// Frames sampled, and how many showed both people.
    pub frames: usize,
    pub paired: usize,
}

/// Decide whether this is a two-person scene and, if so, follow both people.
/// Returns `None` for a single speaker (use [`track_from_frames`]).
pub fn plan_split(frames: &[(f64, Vec<Face>)]) -> Option<SplitTrack> {
    let paired = frames.iter().filter(|(_, f)| two_faces(f).is_some()).count();
    if frames.is_empty() || (paired as f64) < SPLIT_MIN_SHARE * frames.len() as f64 {
        return None;
    }
    let first = frames.iter().find_map(|(_, f)| two_faces(f))?;
    let (mut last_l, mut last_r) = (first.0.cx, first.1.cx);
    let mut left: Vec<(f64, Option<f64>)> = Vec::with_capacity(frames.len());
    let mut right: Vec<(f64, Option<f64>)> = Vec::with_capacity(frames.len());
    for (t, faces) in frames {
        if let Some((l, r)) = two_faces(faces) {
            (last_l, last_r) = (l.cx, r.cx);
            left.push((*t, Some(l.cx)));
            right.push((*t, Some(r.cx)));
        } else if let Some(f) = faces.iter().copied().max_by(|a, b| a.area().total_cmp(&b.area())) {
            // One person visible: give them to whoever they were closest to.
            if (f.cx - last_l).abs() <= (f.cx - last_r).abs() {
                last_l = f.cx;
                left.push((*t, Some(f.cx)));
                right.push((*t, None));
            } else {
                last_r = f.cx;
                left.push((*t, None));
                right.push((*t, Some(f.cx)));
            }
        } else {
            left.push((*t, None));
            right.push((*t, None));
        }
    }
    let (left, right) = (smooth(&left), smooth(&right));
    if left.is_empty() || right.is_empty() {
        return None;
    }
    Some(SplitTrack { left, right, frames: frames.len(), paired })
}

/// How a short ended up framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// No usable face: the fixed crop position.
    Fixed,
    /// One crop that pans after the speaker.
    Follow,
    /// Two people stacked, each followed in their own half.
    Split,
}

/// The decision for one clip, ready to copy into a [`crate::shorts::Vertical`].
#[derive(Debug, Clone)]
pub struct ReframePlan {
    pub layout: Layout,
    /// Camera path on the output timeline (the left person in a split).
    pub track: Vec<(f64, f64)>,
    /// The right person's path (split only).
    pub track2: Vec<(f64, f64)>,
    /// Plain-words explanation, for logs and the app's notes.
    pub detail: String,
}

/// Choose and build the framing from detected `frames`: a two-person split if
/// `allow_split` and both people are on screen often enough, else follow one
/// speaker, else fall back to the fixed crop. Paths are moved onto `timeline`.
pub fn plan_reframe(frames: &[(f64, Vec<Face>)], timeline: &Timeline, allow_split: bool) -> ReframePlan {
    if allow_split {
        if let Some(sp) = plan_split(frames) {
            let (a, b) = (to_output_keys(&sp.left, timeline), to_output_keys(&sp.right, timeline));
            if a.len() >= 2 && b.len() >= 2 {
                return ReframePlan {
                    layout: Layout::Split,
                    track: a,
                    track2: b,
                    detail: format!("two people on screen in {}/{} frames: split-screen", sp.paired, sp.frames),
                };
            }
        }
    }
    let t = track_from_frames(frames);
    if t.is_usable() {
        let keys = to_output_keys(&t.path, timeline);
        if keys.len() >= 2 {
            return ReframePlan {
                layout: Layout::Follow,
                track: keys,
                track2: Vec::new(),
                detail: format!("face found in {}/{} frames", t.with_faces, t.frames),
            };
        }
    }
    ReframePlan {
        layout: Layout::Fixed,
        track: Vec::new(),
        track2: Vec::new(),
        detail: format!("no steady face ({}/{} frames); using a fixed crop", t.with_faces, t.frames),
    }
}

/// Move a source-time path onto the edited timeline, dropping points inside cuts.
pub fn to_output_keys(path: &[(f64, f64)], timeline: &Timeline) -> Vec<(f64, f64)> {
    let kept = timeline.kept();
    let mut keys: Vec<(f64, f64)> = Vec::new();
    for (t, c) in path {
        if let Some(o) = crate::timeline::map_time_in(&kept, *t) {
            if keys.last().is_none_or(|(lt, _)| o > *lt + 1e-6) {
                keys.push((o, *c));
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{RegionKind, Span};

    fn face(cx: f64, size: f64) -> Face {
        Face { cx, cy: 0.4, w: size, h: size, score: 0.99 }
    }

    #[test]
    fn decode_filters_by_score_and_merges_overlaps() {
        // Three candidates: two overlapping strong ones, one weak one elsewhere.
        let scores = [0.01, 0.99, 0.05, 0.95, 0.9, 0.1];
        let boxes = [0.40, 0.2, 0.60, 0.5, 0.41, 0.21, 0.61, 0.51, 0.0, 0.0, 0.1, 0.1];
        let faces = decode_detections(&scores, &boxes, 0.7);
        assert_eq!(faces.len(), 1, "{faces:?}");
        assert!((faces[0].cx - 0.5).abs() < 1e-6 && (faces[0].w - 0.2).abs() < 1e-6);
        assert!(faces[0].score > 0.98, "kept the higher-scoring box");
    }

    #[test]
    fn decode_ignores_degenerate_boxes_and_short_input() {
        assert!(decode_detections(&[0.0, 1.0], &[0.5, 0.5, 0.5, 0.5], 0.5).is_empty());
        assert!(decode_detections(&[], &[], 0.5).is_empty());
        assert!(decode_detections(&[0.0, 1.0, 0.0, 1.0], &[0.1, 0.1, 0.3, 0.3], 0.5).len() == 1);
    }

    #[test]
    fn subject_is_followed_not_swapped_for_a_bigger_face() {
        // Speaker A at 0.3 stays; a larger B appears at 0.75 and stays too.
        let frames: Vec<_> = (0..6)
            .map(|i| (i as f64 / 3.0, vec![face(0.3 + 0.01 * i as f64, 0.15), face(0.75, 0.3)]))
            .collect();
        let s = pick_subjects(&frames);
        // First sample picks the largest (B); it must then keep following B, not flip.
        assert!(s.iter().all(|(_, c)| (c.unwrap() - 0.75).abs() < 0.05), "{s:?}");
    }

    #[test]
    fn subject_switches_after_sustained_absence() {
        let mut frames = vec![(0.0, vec![face(0.3, 0.2)]), (0.33, vec![face(0.3, 0.2)])];
        for i in 0..6 {
            frames.push((0.66 + i as f64 / 3.0, vec![face(0.8, 0.2)])); // original left; someone else
        }
        let s = pick_subjects(&frames);
        assert_eq!(s[1].1, Some(0.3));
        assert_eq!(s[2].1, None, "brief absence: hold");
        assert!((s.last().unwrap().1.unwrap() - 0.8).abs() < 1e-9, "eventually follows the new person: {s:?}");
    }

    #[test]
    fn no_faces_means_no_path() {
        let s = pick_subjects(&[(0.0, vec![]), (0.3, vec![])]);
        assert!(s.iter().all(|(_, c)| c.is_none()));
        assert!(smooth(&s).is_empty());
    }

    fn series(f: impl Fn(usize) -> Option<f64>, n: usize) -> Vec<(f64, Option<f64>)> {
        (0..n).map(|i| (i as f64 / 3.0, f(i))).collect()
    }

    #[test]
    fn smoothing_ignores_jitter_and_glitches() {
        let raw = series(|i| Some(if i == 10 { 0.9 } else { 0.5 + if i % 2 == 0 { 0.01 } else { -0.01 } }), 30);
        let p = smooth(&raw);
        assert_eq!(p.len(), 30);
        assert!(p.iter().all(|(_, c)| (c - 0.5).abs() < 0.02), "steady: {p:?}");
    }

    #[test]
    fn smoothing_bridges_gaps_and_holds_the_ends() {
        let raw = series(|i| if (5..15).contains(&i) { None } else { Some(0.4) }, 20);
        assert!(smooth(&raw).iter().all(|(_, c)| (c - 0.4).abs() < 1e-9));
        let lead = series(|i| if i < 3 { None } else { Some(0.6) }, 8);
        assert!((smooth(&lead)[0].1 - 0.6).abs() < 1e-9, "start holds the first known position");
    }

    #[test]
    fn smoothing_eases_real_moves_and_snaps_on_cuts() {
        // Gradual walk right: follows, but lags slightly and never overshoots.
        let walk = series(|i| Some(0.3 + 0.01 * i as f64), 30);
        let p = smooth(&walk);
        assert!(p.last().unwrap().1 > 0.45 && p.last().unwrap().1 <= 0.59 + 1e-9, "{:?}", p.last());
        assert!(p.windows(2).all(|w| w[1].1 >= w[0].1 - 1e-12), "monotonic");
        // Scene cut: a 0.4 jump is followed immediately once confirmed by the median.
        let cut = series(|i| Some(if i < 10 { 0.25 } else { 0.7 }), 20);
        let p = smooth(&cut);
        assert!((p[19].1 - 0.7).abs() < 1e-9 && (p[0].1 - 0.25).abs() < 1e-9);
        assert!(p[12].1 > 0.6, "snapped, not glided: {}", p[12].1);
    }

    #[test]
    fn output_keys_skip_cuts_and_shift_time() {
        let mut t = Timeline::new(100.0);
        t.add(RegionKind::Manual, Span::new(0.0, 10.0), None);
        t.add(RegionKind::Manual, Span::new(40.0, 100.0), None);
        t.add(RegionKind::Silence, Span::new(20.0, 25.0), None);
        let path = vec![(5.0, 0.1), (12.0, 0.2), (22.0, 0.3), (30.0, 0.4), (50.0, 0.9)];
        let keys = to_output_keys(&path, &t);
        assert_eq!(keys, vec![(2.0, 0.2), (15.0, 0.4)], "{keys:?}");
    }

    fn pair(l: f64, r: f64) -> Vec<Face> {
        vec![face(l, 0.18), face(r, 0.16)]
    }

    #[test]
    fn two_faces_needs_two_comparable_separated_people() {
        let (l, r) = two_faces(&pair(0.7, 0.25)).unwrap();
        assert!(l.cx < r.cx, "returned left to right");
        assert!(two_faces(&[face(0.5, 0.2)]).is_none(), "one person");
        assert!(two_faces(&pair(0.5, 0.6)).is_none(), "too close: the same person twice");
        assert!(two_faces(&[face(0.2, 0.30), face(0.8, 0.05)]).is_none(), "tiny face in the background");
        assert!(two_faces(&[]).is_none());
        // Three people: the two largest are used.
        let three = vec![face(0.15, 0.10), face(0.45, 0.20), face(0.85, 0.19)];
        let (l, r) = two_faces(&three).unwrap();
        assert!((l.cx - 0.45).abs() < 1e-9 && (r.cx - 0.85).abs() < 1e-9);
    }

    #[test]
    fn split_needs_both_people_in_enough_of_the_clip() {
        let both: Vec<_> = (0..30).map(|i| (i as f64 / 3.0, pair(0.25, 0.75))).collect();
        let s = plan_split(&both).expect("interview");
        assert!(s.left.iter().all(|(_, c)| (c - 0.25).abs() < 0.02));
        assert!(s.right.iter().all(|(_, c)| (c - 0.75).abs() < 0.02));
        assert_eq!((s.frames, s.paired), (30, 30));

        let single: Vec<_> = (0..30).map(|i| (i as f64 / 3.0, vec![face(0.5, 0.2)])).collect();
        assert!(plan_split(&single).is_none());
        // Two people for only a quarter of the clip: stay single.
        let mostly_one: Vec<_> =
            (0..40).map(|i| (i as f64 / 3.0, if i < 10 { pair(0.25, 0.75) } else { vec![face(0.25, 0.2)] })).collect();
        assert!(plan_split(&mostly_one).is_none());
        assert!(plan_split(&[]).is_none());
    }

    #[test]
    fn split_keeps_each_person_on_their_own_side_when_one_leaves_frame() {
        // Both visible, then only the right person for a while, then both again.
        let frames: Vec<_> = (0..30)
            .map(|i| {
                let faces = if (10..18).contains(&i) { vec![face(0.76, 0.2)] } else { pair(0.24, 0.75) };
                (i as f64 / 3.0, faces)
            })
            .collect();
        let s = plan_split(&frames).unwrap();
        assert!(s.left.iter().all(|(_, c)| (c - 0.24).abs() < 0.03), "left stays put while absent: {:?}", s.left);
        assert!(s.right.iter().all(|(_, c)| (c - 0.75).abs() < 0.03), "{:?}", s.right);
    }

    #[test]
    fn split_follows_each_person_as_they_move() {
        let frames: Vec<_> = (0..45)
            .map(|i| (i as f64 / 3.0, pair(0.25 + 0.004 * i as f64, 0.75)))
            .collect();
        let s = plan_split(&frames).unwrap();
        assert!(s.left.last().unwrap().1 > 0.32, "left person drifted right and was followed");
        assert!((s.right.last().unwrap().1 - 0.75).abs() < 0.02);
    }

    fn whole(d: f64) -> Timeline {
        Timeline::new(d)
    }

    #[test]
    fn plan_reframe_picks_split_follow_or_fixed() {
        let two: Vec<_> = (0..30).map(|i| (i as f64 / 3.0, pair(0.25, 0.75))).collect();
        let one: Vec<_> = (0..30).map(|i| (i as f64 / 3.0, vec![face(0.4, 0.2)])).collect();
        let none: Vec<_> = (0..30).map(|i| (i as f64 / 3.0, Vec::new())).collect();
        let t = whole(10.0);

        let p = plan_reframe(&two, &t, true);
        assert_eq!(p.layout, Layout::Split);
        assert!(p.track.len() >= 2 && p.track2.len() >= 2, "{}", p.detail);
        assert_eq!(plan_reframe(&two, &t, false).layout, Layout::Follow, "split switched off: follow one person");
        assert_eq!(plan_reframe(&one, &t, true).layout, Layout::Follow);
        let f = plan_reframe(&none, &t, true);
        assert_eq!(f.layout, Layout::Fixed);
        assert!(f.track.is_empty() && f.detail.contains("fixed crop"));
        assert_eq!(plan_reframe(&[], &t, true).layout, Layout::Fixed);
    }

    #[test]
    fn plan_reframe_falls_back_when_cuts_remove_the_whole_path() {
        let two: Vec<_> = (0..30).map(|i| (i as f64 / 3.0, pair(0.25, 0.75))).collect();
        let mut t = Timeline::new(10.0);
        t.add(RegionKind::Manual, Span::new(0.0, 10.0), None);
        assert_eq!(plan_reframe(&two, &t, true).layout, Layout::Fixed);
    }

    #[test]
    fn usable_needs_enough_faces() {
        let t = Track { path: vec![(0.0, 0.5)], frames: 100, with_faces: 10 };
        assert!(!t.is_usable());
        let t = Track { path: vec![(0.0, 0.5)], frames: 100, with_faces: 60 };
        assert!(t.is_usable());
        assert!(!Track::default().is_usable());
    }
}
