//! Finding bad takes in a transcript: false starts, stutters and filler words.
//!
//! Everything works from word timings, so no audio analysis is needed. A cut
//! always removes the *earlier* attempt and keeps the last one.
//!
//! * **Retake**: the speaker starts a phrase, abandons it and restarts it
//!   ("So the first mistake is... the first mistake is pricing"). Found as a run
//!   of 3+ words that repeats shortly after, where the first attempt trails off.
//!   If the first attempt ends with proper punctuation it is deliberate
//!   repetition ("I want to go. I want to stay.") and is left alone.
//! * **Stutter**: a short function word said twice in a row ("I I think").
//! * **Filler**: a spoken "um", "uh", "er".
//!
//! Note: Whisper sometimes tidies disfluencies away before this ever sees them,
//! especially the larger models, so what is found depends on the transcript.

use serde::{Deserialize, Serialize};

use crate::timeline::Span;
use crate::transcript::{normalize, Word};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CleanupSettings {
    pub enabled: bool,
    pub retakes: bool,
    pub stutters: bool,
    pub fillers: bool,
    /// A restart must begin within this many seconds of the first attempt.
    pub max_gap: f64,
}

impl Default for CleanupSettings {
    fn default() -> Self {
        Self { enabled: true, retakes: true, stutters: true, fillers: true, max_gap: 10.0 }
    }
}

const FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "uhm", "er", "erm", "ehm", "ah", "hmm", "hm", "mm", "mmm"];

/// Function words that are stuttered ("I I", "the the") rather than emphasised.
const STUTTER_WORDS: &[&str] = &["i", "a", "the", "to", "and", "we", "it", "so", "but", "you", "that", "my", "is", "of", "in", "they", "he", "she"];

/// Words that do not make a repeated phrase meaningful on their own.
const STOP: &[&str] = &[
    "i", "a", "an", "the", "to", "and", "of", "in", "on", "it", "is", "are", "was", "we", "you", "he", "she", "they", "that",
    "this", "so", "but", "or", "for", "with", "at", "as", "be", "have", "has", "do", "its", "im", "my", "our", "your",
    "like", "just", "know", "mean", "kind", "sort", "going", "gonna", "will", "would", "can", "could", "um", "uh",
    "then", "there", "here", "what", "when", "if", "also", "very", "not", "no", "yes", "okay", "right", "well", "oh",
    "all", "some", "about", "think", "really", "actually", "basically", "because", "which", "who", "how", "why",
];

const MIN_RETAKE_WORDS: usize = 3;
/// A restart usually follows a break: this much silence between words, or punctuation.
const RESTART_PAUSE: f64 = 0.15;
/// A restart further away than this many words is a different sentence, not a retake.
const MAX_REGION_WORDS: usize = 30;
const MIN_CUT: f64 = 0.15;

fn is_stop(w: &str) -> bool {
    STOP.contains(&w)
}

/// True if there is a break (punctuation or a pause) between word `j - 1` and `j`.
fn is_break(words: &[Word], j: usize) -> bool {
    let prev = &words[j - 1];
    prev.text.trim_end_matches(['"', '\'', ')']).ends_with(['.', ',', ';', ':', '!', '?', '-', '\u{2014}', '\u{2026}'])
        || words[j].start - prev.end >= RESTART_PAUSE
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', ')']).ends_with(['.', '?', '!', '…'])
}

/// Spans to cut, each with a label for the UI ("retake: the first mistake is").
pub fn find(words: &[Word], settings: &CleanupSettings) -> Vec<(Span, Option<String>)> {
    if !settings.enabled || words.is_empty() {
        return Vec::new();
    }
    let norm: Vec<String> = words.iter().map(|w| normalize(&w.text)).collect();
    let mut cuts: Vec<(Span, Option<String>)> = Vec::new();

    if settings.retakes {
        // Every plausible (first attempt, restart) pair, scored by how much it looks like a
        // real restart; then the strongest non-overlapping set wins. (Scanning left to right
        // and taking the first match mistakes parallel phrasing for a retake.)
        struct Cand {
            i: usize,
            j: usize,
            l: usize,
            score: f64,
        }
        let mut cands: Vec<Cand> = Vec::new();
        for i in 0..words.len().saturating_sub(MIN_RETAKE_WORDS) {
            if norm[i].is_empty() {
                continue;
            }
            let mut best: Option<Cand> = None;
            for j in i + 1..words.len() {
                if j - i > MAX_REGION_WORDS || words[j].start - words[i].start > settings.max_gap {
                    break;
                }
                let max_len = j - i; // the two attempts must not overlap
                let mut l = 0;
                while l < max_len && j + l < words.len() && !norm[i + l].is_empty() && norm[i + l] == norm[j + l] {
                    l += 1;
                }
                if l < MIN_RETAKE_WORDS || !norm[i..i + l].iter().any(|w| !is_stop(w)) {
                    continue;
                }
                // The first attempt must trail off: repeated exactly, or free of sentence endings.
                let exact = l == j - i;
                if !exact && words[i..j].iter().any(|w| ends_sentence(&w.text)) {
                    continue;
                }
                // Evidence of a restart: a break (punctuation or pause) right before it.
                let brk = is_break(words, j);
                if !exact && !brk {
                    continue; // smooth parallel phrasing, not a restart
                }
                let pause = words[j].start - words[j - 1].end;
                let score = l as f64 + if brk { 2.0 } else { 0.0 } + if pause >= 0.3 { 2.0 } else { 0.0 } - 0.1 * (j - i - l) as f64;
                if best.as_ref().is_none_or(|b| score > b.score) {
                    best = Some(Cand { i, j, l, score });
                }
            }
            cands.extend(best);
        }
        cands.sort_by(|a, b| b.score.total_cmp(&a.score).then((a.j - a.i).cmp(&(b.j - b.i))).then(a.i.cmp(&b.i)));
        let mut taken: Vec<(usize, usize)> = Vec::new();
        for c in cands {
            if taken.iter().any(|&(a, b)| c.i < b && a < c.j) {
                continue;
            }
            let span = Span::new((words[c.i].start - 0.02).max(0.0), (words[c.j].start - 0.04).max(words[c.i].start));
            if span.len() >= MIN_CUT {
                let phrase: Vec<&str> = words[c.i..c.i + c.l.min(5)].iter().map(|w| w.text.as_str()).collect();
                cuts.push((span, Some(format!("retake: {}", phrase.join(" ").to_lowercase()))));
                taken.push((c.i, c.j));
            }
        }
    }

    if settings.stutters {
        let mut i = 0;
        while i + 1 < words.len() {
            if !norm[i].is_empty() && norm[i] == norm[i + 1] && STUTTER_WORDS.contains(&norm[i].as_str()) {
                let mut j = i + 1;
                while j + 1 < words.len() && norm[j + 1] == norm[i] {
                    j += 1;
                }
                // Drop all but the last repeat, from the first one's start to the last one's start.
                let span = Span::new(words[i].start, (words[j].start - 0.02).max(words[i].start));
                if span.len() >= 0.05 {
                    cuts.push((span, Some(format!("stutter: {}", words[i].text.to_lowercase()))));
                }
                i = j + 1;
            } else {
                i += 1;
            }
        }
    }

    if settings.fillers {
        for (w, n) in words.iter().zip(&norm) {
            if FILLERS.contains(&n.as_str()) {
                let span = Span::new((w.start - 0.03).max(0.0), w.end + 0.03);
                if span.len() >= 0.1 {
                    cuts.push((span, Some(format!("filler: {n}"))));
                }
            }
        }
    }

    cuts.sort_by(|a, b| a.0.start.total_cmp(&b.0.start));
    cuts
}

// ------------------------------------------------------- snapping to real pauses

/// How far a cut edge may move to reach a pause.
const SNAP_OUT: f64 = 0.6;
const SNAP_IN: f64 = 0.6;

/// Stretches of near-silence in `levels` (10 ms frames, dBFS): at least 30 ms
/// and well below the loudness of the speech around them.
pub fn quiet_runs(levels: &[f32]) -> Vec<Span> {
    if levels.is_empty() {
        return Vec::new();
    }
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let speech = sorted[(sorted.len() * 85 / 100).min(sorted.len() - 1)];
    let threshold = (speech - 18.0).min(-30.0);
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &l) in levels.iter().chain(std::iter::once(&0.0)).enumerate() {
        match (l < threshold, start) {
            (true, None) => start = Some(i),
            (false, Some(a)) => {
                if i - a >= 3 {
                    runs.push(Span::new(a as f64 * crate::silence::FRAME_SECS, i as f64 * crate::silence::FRAME_SECS));
                }
                start = None;
            }
            _ => {}
        }
    }
    runs
}

fn centre(r: &Span) -> f64 {
    (r.start + r.end) / 2.0
}

/// How good a pause is as a place to cut: long pauses (a real break between words
/// or sentences) beat tiny dips (the closure inside a word like "ask"), and a pause
/// further from the proposed edge is worse. Moving inward costs double, so edges
/// prefer to enclose the unwanted words whole.
fn pause_score(run: &Span, edge: f64, inward_is_later: bool) -> f64 {
    let c = centre(run);
    let outward = if inward_is_later { c <= edge } else { c >= edge };
    let dist = (c - edge).abs();
    3.0 * run.len().min(0.5) - if outward { dist } else { 2.0 * dist }
}

/// Move a cut's edges into the best nearby pauses. Speech recognisers time words
/// only roughly (a few tenths of a second), so a cut at a word boundary can land
/// inside a neighbouring word. If there is no pause nearby an edge stays put.
pub fn snap_span(span: Span, quiet: &[Span]) -> Span {
    let best = |edge: f64, lo: f64, hi: f64, start_edge: bool| -> f64 {
        quiet
            .iter()
            .filter(|r| (edge - lo..=edge + hi).contains(&centre(r)))
            .map(|r| (pause_score(r, edge, start_edge), centre(r)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, c)| c)
            .unwrap_or(edge)
    };
    let start = best(span.start, SNAP_OUT, SNAP_IN, true);
    let end = best(span.end, SNAP_IN, SNAP_OUT, false);
    if start + 0.1 <= end {
        Span::new(start.max(0.0), end)
    } else {
        span
    }
}

/// [`find`], with every cut edge snapped into a real pause in the audio.
pub fn find_snapped(words: &[Word], settings: &CleanupSettings, levels: &[f32]) -> Vec<(Span, Option<String>)> {
    let quiet = quiet_runs(levels);
    find(words, settings)
        .into_iter()
        .map(|(span, label)| (snap_span(span, &quiet), label))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words spaced 0.4 s apart starting at `t0`; returns them and the next free time.
    fn say(text: &str, t0: f64) -> (Vec<Word>, f64) {
        let mut t = t0;
        let words = text
            .split_whitespace()
            .map(|w| {
                let start = t;
                t += 0.4;
                Word { text: w.to_string(), start, end: start + 0.35, confidence: 1.0 }
            })
            .collect();
        (words, t)
    }

    fn all(text: &str) -> Vec<Word> {
        say(text, 0.0).0
    }

    fn labels(cuts: &[(Span, Option<String>)]) -> Vec<String> {
        cuts.iter().map(|(_, l)| l.clone().unwrap_or_default()).collect()
    }

    #[test]
    fn false_start_is_cut_and_the_last_take_survives() {
        let w = all("So the first mistake is the first mistake is pricing and it hurts.");
        let cuts = find(&w, &CleanupSettings::default());
        assert_eq!(cuts.len(), 1, "{cuts:?}");
        // First attempt is words 1..5 ("the first mistake is"); second starts at word 5 (t=2.0).
        assert!((cuts[0].0.start - 0.38).abs() < 0.01 && (cuts[0].0.end - 1.96).abs() < 0.01, "{:?}", cuts[0].0);
        assert!(labels(&cuts)[0].starts_with("retake: the first mistake is"));
    }

    #[test]
    fn partial_first_sentence_then_a_full_restart() {
        let w = all("Our pricing changed three times last. Our pricing changed three times last year because customers hated it.");
        // The first attempt ends with a period, but the restart repeats all of it (l == region) so it is a retake.
        let cuts = find(&w, &CleanupSettings::default());
        assert_eq!(cuts.len(), 1, "{cuts:?}");
        assert!(cuts[0].0.end < 2.4, "cuts only the first attempt: {:?}", cuts[0].0);
    }

    #[test]
    fn deliberate_repetition_is_left_alone() {
        for text in [
            "I want to go home. I want to stay here.",
            "We tried pricing changes in March. We tried pricing changes in June and nothing worked.",
            "Very good. Very good.",
            "The first mistake is pricing. The second mistake is hiring.",
        ] {
            assert!(find(&all(text), &CleanupSettings::default()).is_empty(), "wrongly cut: {text}");
        }
    }

    #[test]
    fn parallel_phrasing_is_not_mistaken_for_a_retake() {
        // JFK: "can do for you ... can do for you ..." repeats without a restart break.
        let w = all("ask not what your country can do for you, ask what you can do for your country.");
        assert!(find(&w, &CleanupSettings::default()).is_empty(), "{:?}", find(&w, &CleanupSettings::default()));
    }

    #[test]
    fn a_truncated_first_take_inside_parallel_phrasing_is_found_precisely() {
        // The speaker started "ask what you can do for you," and restarted after a pause.
        let (mut w, t) = say("ask not what your country can do for you, ask what you can do for you,", 0.0);
        let (b, _) = say("ask what you can do for your country.", t + 0.4);
        w.extend(b);
        let cuts = find(&w, &CleanupSettings::default());
        assert_eq!(cuts.len(), 1, "{cuts:?}");
        let label = labels(&cuts)[0].clone();
        assert!(label.starts_with("retake: ask what you can do"), "{label}");
        // It removes the false start (words 9..16), not the genuine first sentence.
        assert!(cuts[0].0.start > w[8].start && cuts[0].0.end <= w[16].start, "{:?}", cuts[0].0);
    }

    #[test]
    fn needs_a_meaningful_word_not_just_filler_words() {
        // "and then the" repeats but says nothing.
        let w = all("it was and then the thing and then the other and then done");
        assert!(find(&w, &CleanupSettings { stutters: false, fillers: false, ..Default::default() }).is_empty());
    }

    #[test]
    fn a_distant_repeat_is_not_a_retake() {
        let (mut a, t) = say("the biggest problem with pricing is", 0.0);
        let (b, _) = say("the biggest problem with pricing is clear", t + 30.0);
        a.extend(b);
        assert!(find(&a, &CleanupSettings::default()).is_empty(), "30 s apart");
    }

    #[test]
    fn chains_of_retakes_collapse_to_the_last() {
        let w = all("the real secret is the real secret is the real secret is patience");
        let cuts = find(&w, &CleanupSettings { stutters: false, ..Default::default() });
        assert_eq!(cuts.len(), 2, "{cuts:?}");
        let last_start = w[8].start; // the final "the real secret is patience" begins here
        assert!(cuts.iter().all(|(s, _)| s.end < last_start), "never cuts the surviving take");
    }

    #[test]
    fn stutters_and_fillers() {
        let w = all("I I think we we should um go to the the the market");
        let cuts = find(&w, &CleanupSettings::default());
        let l = labels(&cuts);
        assert!(l.contains(&"stutter: i".to_string()), "{l:?}");
        assert!(l.contains(&"stutter: we".to_string()), "{l:?}");
        assert!(l.contains(&"filler: um".to_string()), "{l:?}");
        assert!(l.contains(&"stutter: the".to_string()), "{l:?}");
        // "the the the" is one cut covering the first two.
        assert_eq!(l.iter().filter(|x| x.as_str() == "stutter: the").count(), 1);
    }

    #[test]
    fn emphasis_repeats_of_content_words_are_not_stutters() {
        assert!(find(&all("it was very very good and really really big"), &CleanupSettings::default()).is_empty());
    }

    #[test]
    fn switches_and_empty_input() {
        let w = all("um so the first mistake is the first mistake is pricing");
        assert!(find(&w, &CleanupSettings { enabled: false, ..Default::default() }).is_empty());
        assert!(find(&[], &CleanupSettings::default()).is_empty());
        let only_fillers = CleanupSettings { retakes: false, stutters: false, ..Default::default() };
        assert_eq!(labels(&find(&w, &only_fillers)), vec!["filler: um"]);
    }

    /// Levels for `secs` seconds of loud speech with quiet gaps at the given (start, end) times.
    fn levels_with_gaps(secs: f64, gaps: &[(f64, f64)]) -> Vec<f32> {
        (0..(secs * 100.0) as usize)
            .map(|i| {
                let t = i as f64 / 100.0;
                if gaps.iter().any(|(a, b)| t >= *a && t < *b) {
                    -60.0
                } else {
                    -20.0
                }
            })
            .collect()
    }

    #[test]
    fn quiet_runs_finds_real_pauses_only() {
        let lv = levels_with_gaps(10.0, &[(1.0, 1.4), (3.0, 3.02), (5.0, 5.3)]);
        let runs = quiet_runs(&lv);
        assert_eq!(runs.len(), 2, "a 20 ms dip is not a pause: {runs:?}");
        assert!((runs[0].start - 1.0).abs() < 0.02 && (runs[0].end - 1.4).abs() < 0.02);
        assert!(quiet_runs(&[]).is_empty());
        // A recording with no variation has no pauses.
        assert!(quiet_runs(&vec![-20.0; 500]).is_empty());
    }

    #[test]
    fn snap_moves_edges_outward_into_the_nearest_pause() {
        // Pauses centred at 2.0 and 5.5; Whisper says the cut is 2.1..5.4.
        let quiet = quiet_runs(&levels_with_gaps(10.0, &[(1.9, 2.1), (5.4, 5.6)]));
        let s = snap_span(Span::new(2.1, 5.4), &quiet);
        assert!((s.start - 2.0).abs() < 0.02, "{s:?}");
        assert!((s.end - 5.5).abs() < 0.02, "{s:?}");
    }

    #[test]
    fn snap_prefers_enclosing_the_unwanted_word() {
        // A short "um" really sits between pauses at 11.6 and 12.26; Whisper puts it 0.2 s late.
        let quiet = quiet_runs(&levels_with_gaps(14.0, &[(11.4, 11.8), (12.16, 12.36), (13.24, 13.3)]));
        let s = snap_span(Span::new(11.96, 12.52), &quiet);
        assert!((s.start - 11.6).abs() < 0.03, "start goes outward to the pause before the um: {s:?}");
        assert!((s.end - 12.26).abs() < 0.03, "end uses the only nearby pause: {s:?}");
    }

    #[test]
    fn snap_prefers_a_real_pause_over_a_tiny_dip_inside_a_word() {
        // Edge at 10.46. A 40 ms dip (the "k" in "ask") sits right at 10.44;
        // the real 400 ms pause is about half a second earlier.
        let quiet = quiet_runs(&levels_with_gaps(14.0, &[(9.78, 10.18), (10.42, 10.46)]));
        assert_eq!(quiet.len(), 2);
        let s = snap_span(Span::new(5.0, 10.46), &quiet);
        assert!((s.end - 9.98).abs() < 0.03, "end goes to the long pause, not the dip: {s:?}");
    }

    #[test]
    fn snap_leaves_edges_alone_without_pauses_and_never_inverts() {
        let none = quiet_runs(&vec![-20.0; 1000]);
        assert_eq!(snap_span(Span::new(2.0, 3.0), &none), Span::new(2.0, 3.0));
        // Both edges would land in the same pause: keep the original.
        let one = quiet_runs(&levels_with_gaps(10.0, &[(2.4, 2.6)]));
        assert_eq!(snap_span(Span::new(2.3, 2.7), &one), Span::new(2.3, 2.7));
    }

    #[test]
    fn find_snapped_applies_to_every_cut() {
        let w = all("So the first mistake is the first mistake is pricing");
        let plain = find(&w, &CleanupSettings::default());
        // Pauses just before the first attempt (0.3) and just before the retake (2.0).
        let lv = levels_with_gaps(6.0, &[(0.2, 0.4), (1.9, 2.1)]);
        let snapped = find_snapped(&w, &CleanupSettings::default(), &lv);
        assert_eq!(snapped.len(), plain.len());
        assert!((snapped[0].0.start - 0.3).abs() < 0.03 && (snapped[0].0.end - 2.0).abs() < 0.03, "{:?}", snapped[0].0);
    }

    #[test]
    fn results_are_in_time_order() {
        let w = all("um the plan is the plan is simple and and honestly it works");
        let cuts = find(&w, &CleanupSettings::default());
        assert!(cuts.len() >= 2);
        assert!(cuts.windows(2).all(|p| p[0].0.start <= p[1].0.start));
    }
}
