//! `dropcut` command-line tool: the same engine as the desktop app, handy for
//! batch jobs and for testing.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[cfg(feature = "whisper")]
use dropcut_core::broll;
use dropcut_core::burn::{self, BurnSettings, CaptionStyle};
use dropcut_core::chapters::{self, ChapterSettings};
use dropcut_core::cleanup::{self, CleanupSettings};
use dropcut_core::captions::{self, CaptionSettings};
use dropcut_core::media::{self, FfmpegPaths};
use dropcut_core::podcast::{self, PodcastSettings};
use dropcut_core::profanity::{self, CensorMode, ProfanitySettings};
use dropcut_core::render::{self, RenderSettings, VideoEffects, VideoEncoder};
use dropcut_core::shorts::{self, ShortCandidate, ShortsSettings, Vertical};
use dropcut_core::silence::{self, SilenceSettings};
use dropcut_core::transcript::{self, TranscribeOptions, Transcript};
use dropcut_core::zoom::{self, ZoomSettings};
use dropcut_core::{models, RegionKind, Timeline};

const USAGE: &str = "\
DropCut: remove silences, caption and censor videos.

USAGE:
  dropcut cut <input> -o <output> [options]   Edit and export
  dropcut analyze <input> [options]           Show what would be cut (JSON)
  dropcut transcribe <input> [-o words.json]  Word-level transcript
  dropcut shorts <input> -o <folder> [opts]   Find the best moments and export vertical clips
  dropcut podcast --cam A.mp4 --cam B.mp4 [--mic ...] -o out.mp4   Switch between speakers' cameras by who is talking
  dropcut chapters <input> [-o chapters.txt]  Chapter list for a YouTube description (needs a transcript)
  dropcut fetch <link> [-o folder]            Download a video from a link (needs yt-dlp installed)
  dropcut models                              List speech models
  dropcut download <model>                    Download a speech model

OPTIONS:
  -o, --output <path>      Output file
  --srt <path>             Also write captions (SRT) matching the edited video
  --model <id|path>        Speech model (default: large-v3-turbo-q5_0)
  --language <code>        Spoken language, e.g. en (default: auto-detect)
  --threshold <dB>         Silence threshold, e.g. -40 (default: automatic)
  --min-silence <secs>     Shortest pause to remove (default 0.5)
  --padding <secs>         Audio kept around speech (default 0.15)
  --keep-silences          Don't remove silences
  --no-captions            Skip speech recognition entirely
  --no-profanity           Don't censor swear words
  --verbatim               Keep ums and false starts in the transcript (automatic with --bad-takes and for shorts)
  --bad-takes              Also cut false starts, stutters and filler words (uses the transcript)
  --bleep                  Bleep swear words instead of muting
  --encoder <name>         auto | x264 | nvenc | videotoolbox
  --cpu                    Don't use the GPU for speech recognition
  --burn <style>           Burn animated captions into the video:
                           clean | highlight | pop | karaoke
  --fonts <dir>            Caption font folder (default: next to dropcut)
  --zoom [amount]          Automatic punch-in zooms (default 1.15)

PODCAST OPTIONS (dropcut podcast):
  --cam <file>             One camera per speaker, in speaker order (repeat the option)
  --mic <file>             One microphone per speaker, same order (default: each camera's own audio)
  --wide <file>            Wide shot, used when people talk over each other
  --min-shot <secs>        Shortest time on one camera (default 1.5)
  All files must start at the same moment. The result is an ordinary video you can
  then run `dropcut shorts` or `dropcut cut` on.

CHAPTERS OPTIONS (dropcut chapters):
  --min-chapter <secs>     Shortest chapter (default 45)
  --words <words.json>     Reuse a transcript; ANTHROPIC_API_KEY lets Claude write the titles

SHORTS OPTIONS (dropcut shorts; <input> may be a web link):
  --count <n>              How many clips (default 5)
  --min-len <secs>         Shortest clip (default 20)
  --max-len <secs>         Longest clip (default 75)
  --prompt <text>          What you want, e.g. 'every time pricing comes up' (Claude, or keyword match offline)
  --words <words.json>     Reuse a transcript from `dropcut transcribe` (skips speech recognition)
  --focus-x <0..1>         Crop position when no face is found (default 0.5 = centre)
  --broll                  Add stock cutaways (needs a free Pexels key in PEXELS_API_KEY; Claude chooses them if ANTHROPIC_API_KEY is set)
  --keep-takes             Keep false starts, stutters and fillers in shorts (default: cut them)
  --no-title               Don't show the title card at the start of each clip
  --no-split               With two people on screen, don't stack them; follow one
  --no-follow              Don't follow the speaker's face; use a fixed crop
  --llm-model <id>         Claude model for picking clips (default claude-sonnet-5-5)
  --list                   Only list the chosen moments (JSON); don't render
  Set ANTHROPIC_API_KEY to let Claude pick the moments; without it an offline
  heuristic is used. Captions are burned in (default style: highlight).
";

#[derive(Default)]
struct Args {
    command: String,
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    srt: Option<PathBuf>,
    model: Option<String>,
    language: Option<String>,
    silence: SilenceSettings,
    keep_silences: bool,
    no_captions: bool,
    profanity: ProfanitySettings,
    encoder: VideoEncoder,
    cpu: bool,
    burn: Option<CaptionStyle>,
    fonts: Option<PathBuf>,
    zoom: Option<f64>,
    shorts: ShortsSettings,
    words_file: Option<PathBuf>,
    focus_x: f64,
    no_follow: bool,
    no_split: bool,
    no_title: bool,
    bad_takes: bool,
    verbatim: bool,
    keep_takes: bool,
    broll: bool,
    min_chapter: Option<f64>,
    cams: Vec<PathBuf>,
    mics: Vec<PathBuf>,
    wide: Option<PathBuf>,
    min_shot: Option<f64>,
    llm_model: Option<String>,
    list_only: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut raw = std::env::args().skip(1).peekable();
    let mut a = Args { command: raw.next().unwrap_or_default(), focus_x: 0.5, ..Default::default() };
    let mut positional = Vec::new();
    while let Some(arg) = raw.next() {
        let mut value = |name: &str| raw.next().ok_or_else(|| format!("{name} needs a value"));
        let num = |v: String, name: &str| v.parse::<f64>().map_err(|_| format!("{name}: not a number: {v}"));
        match arg.as_str() {
            "-o" | "--output" => a.output = Some(value(&arg)?.into()),
            "--srt" => a.srt = Some(value(&arg)?.into()),
            "--model" => a.model = Some(value(&arg)?),
            "--language" => a.language = Some(value(&arg)?),
            "--threshold" => a.silence.threshold_db = Some(num(value(&arg)?, &arg)? as f32),
            "--min-silence" => a.silence.min_silence = num(value(&arg)?, &arg)?,
            "--padding" => {
                let p = num(value(&arg)?, &arg)?;
                a.silence.pad_before = p;
                a.silence.pad_after = p;
            }
            "--keep-silences" => a.keep_silences = true,
            "--no-captions" => a.no_captions = true,
            "--no-profanity" => a.profanity.enabled = false,
            "--bleep" => a.profanity.mode = CensorMode::Bleep,
            "--cpu" => a.cpu = true,
            "--burn" => {
                a.burn = Some(match value(&arg)?.as_str() {
                    "clean" => CaptionStyle::Clean,
                    "highlight" => CaptionStyle::Highlight,
                    "pop" => CaptionStyle::Pop,
                    "karaoke" => CaptionStyle::Karaoke,
                    other => return Err(format!("unknown caption style {other}")),
                })
            }
            "--count" => a.shorts.count = num(value(&arg)?, &arg)? as usize,
            "--min-len" => a.shorts.min_seconds = num(value(&arg)?, &arg)?,
            "--max-len" => a.shorts.max_seconds = num(value(&arg)?, &arg)?,
            "--prompt" => a.shorts.prompt = value(&arg)?,
            "--words" => a.words_file = Some(value(&arg)?.into()),
            "--focus-x" => a.focus_x = num(value(&arg)?, &arg)?.clamp(0.0, 1.0),
            "--llm-model" => a.llm_model = Some(value(&arg)?),
            "--list" => a.list_only = true,
            "--no-follow" => a.no_follow = true,
            "--no-split" => a.no_split = true,
            "--no-title" => a.no_title = true,
            "--bad-takes" => a.bad_takes = true,
            "--verbatim" => a.verbatim = true,
            "--cam" => a.cams.push(value(&arg)?.into()),
            "--mic" => a.mics.push(value(&arg)?.into()),
            "--wide" => a.wide = Some(value(&arg)?.into()),
            "--min-shot" => a.min_shot = Some(num(value(&arg)?, &arg)?),
            "--min-chapter" => a.min_chapter = Some(num(value(&arg)?, &arg)?),
            "--keep-takes" => a.keep_takes = true,
            "--broll" => a.broll = true,
            "--fonts" => a.fonts = Some(value(&arg)?.into()),
            "--zoom" => {
                // Optional numeric amount right after the flag.
                let next = raw.peek().cloned();
                match next.as_deref().and_then(|v| v.parse::<f64>().ok()) {
                    Some(v) => {
                        raw.next();
                        a.zoom = Some(v);
                    }
                    None => a.zoom = Some(1.15),
                }
            }
            "--encoder" => {
                a.encoder = match value(&arg)?.as_str() {
                    "auto" => VideoEncoder::Auto,
                    "x264" | "cpu" => VideoEncoder::X264,
                    "nvenc" => VideoEncoder::Nvenc,
                    "videotoolbox" => VideoEncoder::VideoToolbox,
                    other => return Err(format!("unknown encoder {other}")),
                }
            }
            "-h" | "--help" => a.command = "help".into(),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            _ => positional.push(arg),
        }
    }
    a.input = positional.into_iter().next().map(PathBuf::from);
    Ok(a)
}

fn models_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DROPCUT_MODELS") {
        return d.into();
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default();
    Path::new(&home).join(".dropcut").join("models")
}

/// Accepts either a catalogue id (downloaded on demand) or a path to a model file.
fn resolve_model(spec: Option<&str>) -> Result<PathBuf, String> {
    let spec = spec.unwrap_or(models::DEFAULT_MODEL);
    let as_path = Path::new(spec);
    if as_path.is_file() {
        return Ok(as_path.to_path_buf());
    }
    let dir = models_dir();
    if !models::is_downloaded(&dir, spec) {
        download_model(spec)?;
    }
    Ok(models::path_in(&dir, spec))
}

#[cfg(feature = "whisper")]
fn download_model(id: &str) -> Result<(), String> {
    eprintln!("Downloading speech model {id} to {} ...", models_dir().display());
    let mut last = 0;
    models::download(
        &models_dir(),
        id,
        |done, total| {
            if let Some(t) = total {
                let pct = done * 100 / t.max(1);
                if pct != last {
                    last = pct;
                    eprint!("\r  {pct}%");
                }
            }
        },
        None,
    )
    .map_err(|e| e.to_string())?;
    eprintln!();
    Ok(())
}

#[cfg(not(feature = "whisper"))]
fn download_model(_id: &str) -> Result<(), String> {
    Err("this build has no speech recognition; rebuild with --features whisper".into())
}

fn transcribe_file(samples: &[f32], a: &Args) -> Result<Transcript, String> {
    let model = resolve_model(a.model.as_deref())?;
    let verbatim = a.verbatim || a.bad_takes || (a.command == "shorts" && !a.keep_takes);
    let opts = TranscribeOptions { language: a.language.clone(), use_gpu: !a.cpu, verbatim, ..Default::default() };
    eprintln!("Transcribing with {} ...", model.display());
    let t = transcript::transcribe(&model, samples, &opts, |p| eprint!("\r  {p}%"), None).map_err(|e| e.to_string())?;
    eprintln!("\r  done, {} words ({})", t.words.len(), t.language.as_deref().unwrap_or("?"));
    Ok(t)
}

fn slug(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let t = t.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    t.chars().take(40).collect::<String>().trim_matches('-').to_string()
}

fn pick_shorts(words: &[transcript::Word], duration: f64, a: &Args) -> Vec<ShortCandidate> {
    #[cfg(feature = "whisper")]
    if let Ok(key) = std::env::var("ANTHROPIC_API_KEY") {
        if !key.trim().is_empty() {
            let model = a.llm_model.as_deref().unwrap_or("claude-sonnet-5-5");
            eprintln!("Asking Claude ({model}) to pick the best moments ...");
            match shorts::find_with_llm(words, duration, &a.shorts, key.trim(), model) {
                Ok(c) if !c.is_empty() => return c,
                Ok(_) => eprintln!("Claude returned no usable clips; using the offline heuristic."),
                Err(e) => eprintln!("Claude selection failed ({e}); using the offline heuristic."),
            }
        }
    }
    #[cfg(not(feature = "whisper"))]
    let _ = (duration, &a.llm_model);
    eprintln!("Picking moments with the offline heuristic ...");
    shorts::find_heuristic(words, &a.shorts)
}

/// If `input` is a web link, download it into `dest` with yt-dlp and return the file.
fn fetch_if_url(input: &Path, dest: &Path, paths: &FfmpegPaths) -> Result<PathBuf, String> {
    let link = input.to_string_lossy().to_string();
    if !(link.starts_with("http://") || link.starts_with("https://")) {
        return Ok(input.to_path_buf());
    }
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let ytdlp = dropcut_core::download::find_ytdlp(exe_dir.as_deref())
        .ok_or_else(|| format!("yt-dlp isn't installed. {}", dropcut_core::download::install_hint()))?;
    eprintln!("Downloading {link} (only use videos you own or have permission to use) ...");
    let file = dropcut_core::download::download(paths, &ytdlp, &link, dest, |p| eprint!("\r  downloading {:>3.0}%", p * 100.0), None)
        .map_err(|e| e.to_string())?;
    eprintln!("\nSaved {}", file.display());
    Ok(file)
}

fn run_podcast(a: &Args, paths: &FfmpegPaths) -> Result<(), String> {
    if a.cams.len() < 2 {
        return Err("podcast mode needs at least two cameras: --cam A.mp4 --cam B.mp4".into());
    }
    let output = a.output.clone().ok_or("missing -o <output.mp4>")?;
    let mics = if a.mics.is_empty() { a.cams.clone() } else { a.mics.clone() };
    if mics.len() != a.cams.len() {
        return Err(format!("{} cameras but {} microphones: give one microphone per camera (or none to use the cameras' audio)", a.cams.len(), mics.len()));
    }
    eprintln!("Listening to {} microphones ...", mics.len());
    let levels = podcast::mic_levels(paths, &mics).map_err(|e| e.to_string())?;
    let mut settings = PodcastSettings::default();
    if let Some(m) = a.min_shot {
        settings.min_shot = m;
    }
    let shots = podcast::plan_shots(&levels, &settings, a.wide.is_some());
    if shots.is_empty() {
        return Err("no audio to follow".into());
    }
    for (i, _) in a.cams.iter().enumerate().chain(a.wide.iter().map(|_| (a.cams.len(), &a.cams[0]))) {
        let air: f64 = shots.iter().filter(|s| s.camera == i).map(|s| s.end - s.start).sum();
        let name = if i < a.cams.len() { format!("speaker {}", i + 1) } else { "wide shot".to_string() };
        eprintln!("  {name}: {air:.1}s on air");
    }
    eprintln!("{} shots over {:.1}s", shots.len(), shots.last().map(|s| s.end).unwrap_or(0.0));
    // Match the first camera's picture size.
    let info = media::probe(paths, &a.cams[0]).map_err(|e| e.to_string())?;
    let canvas = podcast::Canvas {
        width: info.width.unwrap_or(1920) / 2 * 2,
        height: info.height.unwrap_or(1080) / 2 * 2,
        fps: info.fps.filter(|f| *f > 1.0 && *f < 121.0).unwrap_or(30.0),
    };
    let rig = podcast::Rig { cameras: a.cams.clone(), mics, wide: a.wide.clone() };
    podcast::compose(paths, &rig, &shots, canvas, &output, |p| eprint!("\r  composing {:>3.0}%", p * 100.0), None)
        .map_err(|e| e.to_string())?;
    eprintln!("\nWrote {}", output.display());
    Ok(())
}

fn run_chapters(a: &Args, paths: &FfmpegPaths) -> Result<(), String> {
    let input = a.input.clone().ok_or("missing input file")?;
    let info = media::probe(paths, &input).map_err(|e| e.to_string())?;
    let words = match &a.words_file {
        Some(p) => {
            let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
            serde_json::from_str::<Transcript>(&text).map_err(|e| format!("{}: {e}", p.display()))?.words
        }
        None => {
            eprintln!("Decoding audio ({:.1}s) ...", info.duration);
            let samples = media::decode_audio(paths, &input).map_err(|e| e.to_string())?;
            let levels = silence::frame_levels_db(&samples, media::ANALYSIS_RATE);
            let analysis = silence::detect_from_levels(&levels, &a.silence);
            let mut t = transcribe_file(&samples, a)?;
            transcript::align_to_speech(&mut t.words, &silence::speech_spans(&levels, analysis.threshold_db, 0.25));
            t.words
        }
    };
    let settings = ChapterSettings { min_seconds: a.min_chapter.unwrap_or(ChapterSettings::default().min_seconds), ..Default::default() };
    let mut found: Option<Vec<chapters::Chapter>> = None;
    #[cfg(feature = "whisper")]
    if let Ok(key) = std::env::var("ANTHROPIC_API_KEY") {
        if !key.trim().is_empty() {
            let model = a.llm_model.as_deref().unwrap_or("claude-sonnet-5-5");
            eprintln!("Asking Claude ({model}) for chapters ...");
            match chapters::find_with_llm(&words, info.duration, &settings, key.trim(), model) {
                Ok(c) if !c.is_empty() => found = Some(c),
                Ok(_) => eprintln!("Claude returned no usable chapters; using the offline method."),
                Err(e) => eprintln!("Claude failed ({e}); using the offline method."),
            }
        }
    }
    let list = found.unwrap_or_else(|| chapters::find_heuristic(&words, info.duration, &settings));
    if list.is_empty() {
        return Err("no chapters found (YouTube needs at least 3, each 10 s or longer; try a longer video or a lower --min-chapter)".into());
    }
    let text = chapters::youtube_text(&list);
    match &a.output {
        Some(p) => std::fs::write(p, format!("{text}\n")).map_err(|e| e.to_string())?,
        None => println!("{text}"),
    }
    eprintln!("{} chapters (times are in the original video; paste into a YouTube description)", list.len());
    Ok(())
}

fn run_shorts(a: &Args, paths: &FfmpegPaths) -> Result<(), String> {
    let input = a.input.clone().ok_or("missing input file")?;
    // A downloaded source goes beside the clips folder (not inside it, which may be synced).
    let source_dir = match &a.output {
        Some(o) => {
            let name = o.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "shorts".into());
            o.with_file_name(format!("{name}-source"))
        }
        None => std::env::temp_dir().join("dropcut-downloads"),
    };
    let input = fetch_if_url(&input, &source_dir, paths)?;
    let info = media::probe(paths, &input).map_err(|e| e.to_string())?;
    if !info.has_video || !info.has_audio {
        return Err("shorts need a file with both video and audio".into());
    }
    eprintln!("Decoding audio ({:.1}s) ...", info.duration);
    let samples = media::decode_audio(paths, &input).map_err(|e| e.to_string())?;
    let levels = silence::frame_levels_db(&samples, media::ANALYSIS_RATE);
    let analysis = silence::detect_from_levels(&levels, &a.silence);

    let transcript = match &a.words_file {
        Some(p) => {
            let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
            serde_json::from_str::<Transcript>(&text).map_err(|e| format!("{}: {e}", p.display()))?
        }
        None => {
            let mut t = transcribe_file(&samples, a)?;
            transcript::align_to_speech(&mut t.words, &silence::speech_spans(&levels, analysis.threshold_db, 0.25));
            t
        }
    };
    let picks = pick_shorts(&transcript.words, info.duration, a);
    if picks.is_empty() {
        return Err(if a.shorts.brief().is_some() {
            "no moments match that request. Try other words, or set ANTHROPIC_API_KEY so Claude can match by meaning".into()
        } else {
            "no suitable moments found (try a longer video or a lower --min-len)".into()
        });
    }
    for (i, c) in picks.iter().enumerate() {
        eprintln!("  {:>2}. {:>6.1}s to {:>6.1}s  score {:>3}  {}", i + 1, c.start, c.end, c.score, c.title);
    }
    if a.list_only {
        println!("{}", serde_json::to_string_pretty(&picks).unwrap());
        return Ok(());
    }

    let out_dir = a.output.clone().ok_or("missing -o <output folder>")?;
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let stem = input.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "short".into());
    let settings = RenderSettings { encoder: a.encoder, censor_mode: a.profanity.mode, ..Default::default() };
    let caption_settings = shorts::caption_settings();
    let style = a.burn.unwrap_or(CaptionStyle::Highlight);
    let fonts = a.fonts.clone().or_else(|| {
        std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("fonts"))).filter(|d| d.is_dir())
    });

    #[cfg(feature = "faces")]
    let mut detector = if a.no_follow {
        None
    } else {
        match dropcut_core::reframe::UltraFace::new() {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("Face tracking unavailable ({e}); using a fixed crop.");
                None
            }
        }
    };

    let mut written = Vec::new();
    for (i, c) in picks.iter().enumerate() {
        // Everything outside the pick is cut; pauses inside it are tightened.
        let silences = if a.keep_silences { Vec::new() } else { analysis.silences.clone() };
        let mut timeline = shorts::clip_timeline(info.duration, c, &silences);
        if !a.keep_takes {
            shorts::apply_cleanup(&mut timeline, &transcript.words, c, &CleanupSettings::default(), Some(&levels));
        }
        timeline.replace_kind(RegionKind::Profanity, profanity::find(&transcript.words, &a.profanity));

        let mut vertical = Vertical { focus_x: a.focus_x, ..Default::default() };
        #[cfg(feature = "faces")]
        let mut split_layout = false;
        #[cfg(feature = "faces")]
        if let Some(det) = detector.as_mut() {
            eprintln!("  clip {}/{}: looking for faces ...", i + 1, picks.len());
            match dropcut_core::reframe::detect_frames(paths, &input, c.start, c.end, det, 3.0, |_| {}) {
                Ok(frames) => {
                    let plan = dropcut_core::reframe::plan_reframe(&frames, &timeline, !a.no_split);
                    eprintln!("  {}", plan.detail);
                    split_layout = plan.layout == dropcut_core::reframe::Layout::Split;
                    vertical.apply(&plan);
                }
                Err(e) => eprintln!("  face tracking failed ({e}); using a fixed crop"),
            }
        }
        #[cfg(not(feature = "faces"))]
        let _ = (a.no_follow, a.no_split);

        let cues = captions::build_cues(&transcript.words, &timeline, &caption_settings);
        // A title card would sit on the top person's head in a split-screen, so skip it there.
        #[cfg(feature = "faces")]
        let show_card = !a.no_title && !split_layout;
        #[cfg(not(feature = "faces"))]
        let show_card = !a.no_title;
        let card = if show_card { shorts::title_card(c, timeline.output_duration()) } else { None };
        #[allow(unused_mut)]
        let mut bs = BurnSettings { enabled: true, style, ..Default::default() };
        #[cfg(feature = "faces")]
        if split_layout {
            // Captions on the seam between the two people, not over a face.
            bs.position = burn::CaptionPosition::Center;
        }
        #[allow(unused_mut)]
        let mut credits: Vec<String> = Vec::new();
        #[allow(unused_mut)]
        let mut broll_cuts = Vec::new();
        if a.broll {
            #[cfg(feature = "whisper")]
            match std::env::var("PEXELS_API_KEY") {
                Ok(key) if !key.trim().is_empty() => {
                    let out_words: Vec<transcript::Word> = captions::output_words(&transcript.words, &timeline, &caption_settings)
                        .iter()
                        .map(|w| transcript::Word { text: w.text.clone(), start: w.start, end: w.end, confidence: 1.0 })
                        .collect();
                    let bs = broll::BrollSettings::default();
                    let dur = timeline.output_duration();
                    let mut moments = Vec::new();
                    if let Ok(k) = std::env::var("ANTHROPIC_API_KEY") {
                        if !k.trim().is_empty() {
                            let model = a.llm_model.as_deref().unwrap_or("claude-sonnet-5-5");
                            match broll::find_with_llm(&out_words, dur, &bs, k.trim(), model) {
                                Ok(m) => moments = m,
                                Err(e) => eprintln!("  Claude couldn't plan B-roll ({e}); using keywords."),
                            }
                        }
                    }
                    if moments.is_empty() {
                        moments = broll::plan_heuristic(&out_words, dur, &bs);
                    }
                    let cache = std::env::temp_dir().join("dropcut-broll");
                    eprintln!("  clip {}/{}: finding B-roll for {} moments ...", i + 1, picks.len(), moments.len());
                    for m in &moments {
                        eprintln!("    {:>5.1}s to {:>5.1}s  {}", m.start, m.end, m.query);
                    }
                    // PEXELS_API_BASE lets tests (or a self-hosted proxy) stand in for the real service.
                    let base = std::env::var("PEXELS_API_BASE").unwrap_or_else(|_| broll::PEXELS_API.to_string());
                    let g = broll::gather(&base, key.trim(), &moments, &cache, true, |_| {});
                    for n in &g.notes {
                        eprintln!("  B-roll skipped: {n}");
                    }
                    eprintln!("  {} cutaways added", g.cuts.len());
                    broll_cuts = g.cuts;
                    credits = g.credits;
                }
                _ => eprintln!("  --broll needs a free Pexels API key in the PEXELS_API_KEY environment variable; skipping B-roll."),
            }
            #[cfg(not(feature = "whisper"))]
            eprintln!("  this build has no network support for B-roll; rebuild with --features whisper");
        }

        let effects = VideoEffects {
            zoom_focus_y: 0.4,
            broll: broll_cuts,
            vertical: Some(vertical),
            subtitles: Some(burn::to_ass_with_title(&cues, &bs, shorts::OUT_W, shorts::OUT_H, card.as_ref())),
            fonts_dir: fonts.clone(),
            ..Default::default()
        };
        let name = format!("{stem}_{:02}_{}.mp4", i + 1, slug(&c.title));
        let out = out_dir.join(name);
        let outcome = render::render(paths, &info, &timeline, &out, &settings, &effects, |p| eprint!("\r  clip {}/{} {:>3.0}%", i + 1, picks.len(), p * 100.0), None)
            .map_err(|e| e.to_string())?;
        eprintln!("\nWrote {} ({:.1}s)", outcome.output.display(), outcome.duration);
        let file_name = outcome.output.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let entry = dropcut_core::publish::entry_with_credits(&file_name, c, &transcript.words, outcome.duration, credits);
        if let Err(e) = dropcut_core::publish::record(&out_dir, &stem, entry) {
            eprintln!("  could not update {}: {e}", dropcut_core::publish::MANIFEST_FILE);
        }
        written.push(outcome.output);
    }
    std::fs::write(out_dir.join("shorts.json"), serde_json::to_string_pretty(&picks).unwrap()).map_err(|e| e.to_string())?;
    eprintln!("Done: {} shorts in {} (captions and hashtags in {})", written.len(), out_dir.display(), dropcut_core::publish::MANIFEST_FILE);
    Ok(())
}

fn run(a: Args) -> Result<(), String> {
    let paths = FfmpegPaths::from_dir_or_path(std::env::current_exe().ok().as_deref().and_then(Path::parent));
    match a.command.as_str() {
        "models" => {
            let dir = models_dir();
            for m in models::MODELS {
                let mark = if models::is_downloaded(&dir, m.id) { "downloaded" } else { "" };
                println!("{:<22} {:>5} MB  {:<11} {}", m.id, m.size_mb, mark, m.note);
            }
            Ok(())
        }
        "download" => {
            let id = a.input.as_ref().ok_or("which model?")?.to_string_lossy().to_string();
            download_model(&id)
        }
        "shorts" => run_shorts(&a, &paths),
        "chapters" => run_chapters(&a, &paths),
        "podcast" => run_podcast(&a, &paths),
        "fetch" => {
            let link = a.input.clone().ok_or("missing link")?;
            let dest = a.output.clone().unwrap_or_else(|| PathBuf::from("."));
            if !(link.to_string_lossy().starts_with("http://") || link.to_string_lossy().starts_with("https://")) {
                return Err("fetch needs a web link starting with https://".into());
            }
            let file = fetch_if_url(&link, &dest, &paths)?;
            println!("{}", file.display());
            Ok(())
        }
        "analyze" | "transcribe" | "cut" => {
            let input = a.input.clone().ok_or("missing input file")?;
            let info = media::probe(&paths, &input).map_err(|e| e.to_string())?;
            if !info.has_audio {
                return Err("this file has no audio track".into());
            }
            eprintln!("Decoding audio ({:.1}s) ...", info.duration);
            let samples = media::decode_audio(&paths, &input).map_err(|e| e.to_string())?;

            if a.command == "transcribe" {
                let levels = silence::frame_levels_db(&samples, media::ANALYSIS_RATE);
                let threshold = a.silence.threshold_db.unwrap_or_else(|| silence::auto_threshold(&levels));
                let mut t = transcribe_file(&samples, &a)?;
                if std::env::var_os("DROPCUT_NO_ALIGN").is_none() {
                    transcript::align_to_speech(&mut t.words, &silence::speech_spans(&levels, threshold, 0.25));
                }
                let json = serde_json::to_string_pretty(&t).unwrap();
                match &a.output {
                    Some(p) => std::fs::write(p, json).map_err(|e| e.to_string())?,
                    None => println!("{json}"),
                }
                return Ok(());
            }

            let mut timeline = Timeline::new(info.duration);
            let levels = silence::frame_levels_db(&samples, media::ANALYSIS_RATE);
            let analysis = silence::detect_from_levels(&levels, &a.silence);
            if !a.keep_silences {
                timeline.replace_kind(RegionKind::Silence, analysis.silences.iter().map(|s| (*s, None)));
            }

            let transcript = if a.no_captions {
                None
            } else {
                let mut t = transcribe_file(&samples, &a)?;
                transcript::align_to_speech(&mut t.words, &silence::speech_spans(&levels, analysis.threshold_db, 0.25));
                Some(t)
            };
            if let Some(t) = &transcript {
                timeline.replace_kind(RegionKind::Profanity, profanity::find(&t.words, &a.profanity));
                if a.bad_takes {
                    timeline.replace_kind(RegionKind::BadTake, cleanup::find_snapped(&t.words, &CleanupSettings::default(), &levels));
                    eprintln!("{} false starts, stutters and fillers cut", timeline.regions.iter().filter(|r| r.kind == RegionKind::BadTake).count());
                }
            }

            eprintln!(
                "Threshold {:.1} dB: {} silences, {} censored words. {:.1}s -> {:.1}s",
                analysis.threshold_db,
                timeline.regions.iter().filter(|r| r.kind == RegionKind::Silence).count(),
                timeline.regions.iter().filter(|r| r.kind == RegionKind::Profanity).count(),
                info.duration,
                timeline.output_duration()
            );

            if a.command == "analyze" {
                println!("{}", serde_json::to_string_pretty(&timeline).unwrap());
                return Ok(());
            }

            let output = a.output.clone().ok_or("missing -o <output>")?;
            let settings = RenderSettings { encoder: a.encoder, censor_mode: a.profanity.mode, ..Default::default() };
            let caption_settings = CaptionSettings::default();
            let out_words = transcript.as_ref().map(|t| captions::output_words(&t.words, &timeline, &caption_settings)).unwrap_or_default();
            let mut effects = VideoEffects { zoom_focus_y: 0.4, ..Default::default() };
            if let Some(amount) = a.zoom {
                let zs = ZoomSettings { enabled: true, amount, ..Default::default() };
                effects.zoom = zoom::plan(&timeline, &out_words, &zs);
                eprintln!("{} punch-in zooms", effects.zoom.len());
            }
            if let (Some(style), Some(t)) = (a.burn, &transcript) {
                let cues = captions::build_cues(&t.words, &timeline, &caption_settings);
                let bs = BurnSettings { enabled: true, style, ..Default::default() };
                effects.subtitles = Some(burn::to_ass(&cues, &bs, info.width.unwrap_or(1920), info.height.unwrap_or(1080)));
                effects.fonts_dir = a.fonts.clone().or_else(|| {
                    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("fonts"))).filter(|d| d.is_dir())
                });
            }
            let outcome = render::render(&paths, &info, &timeline, &output, &settings, &effects, |p| eprint!("\r  rendering {:>3.0}%", p * 100.0), None)
                .map_err(|e| e.to_string())?;
            eprintln!("\nWrote {} ({:?})", outcome.output.display(), outcome.encoder);

            if let (Some(srt), Some(t)) = (&a.srt, &transcript) {
                let cues = captions::build_cues(&t.words, &timeline, &CaptionSettings::default());
                std::fs::write(srt, captions::to_srt(&cues)).map_err(|e| e.to_string())?;
                eprintln!("Wrote {} ({} captions)", srt.display(), cues.len());
            }
            Ok(())
        }
        _ => {
            print!("{USAGE}");
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    match parse_args().and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
