//! DropCut desktop app: thin Tauri layer over `dropcut-core`.
//!
//! The React UI owns the editable state (timeline, transcript, settings) and
//! sends it with each command; the backend only caches decoded audio so
//! re-running silence detection with new settings is instant.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dropcut_core::burn::{self, BurnSettings};
use dropcut_core::broll::{self, BrollSettings};
use dropcut_core::chapters::{self, ChapterSettings};
use dropcut_core::cleanup::{self, CleanupSettings};
use dropcut_core::download;
use dropcut_core::captions::{self, CaptionSettings};
use dropcut_core::media::{self, FfmpegPaths, MediaInfo};
use dropcut_core::podcast::{self, PodcastSettings};
use dropcut_core::profanity::{self, ProfanitySettings};
use dropcut_core::reframe::{self, UltraFace};
use dropcut_core::render::{self, RenderSettings, VideoEffects};
use dropcut_core::shorts::{self, ShortCandidate, ShortsSettings, Vertical};
use dropcut_core::silence::{self, SilenceSettings};
use dropcut_core::transcript::{self, TranscribeOptions, Transcript};
use dropcut_core::zoom::{self, ZoomSegment, ZoomSettings};
use dropcut_core::{models, RegionKind, Timeline};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

/// Decoded audio for the currently open file.
struct Loaded {
    path: PathBuf,
    samples: Arc<Vec<f32>>,
    levels: Arc<Vec<f32>>,
}

#[derive(Default)]
struct AppState {
    loaded: Mutex<Option<Loaded>>,
    cancel: Arc<AtomicBool>,
}

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn ffmpeg_paths() -> FfmpegPaths {
    // Installers place the ffmpeg sidecars next to the app executable.
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    FfmpegPaths::from_dir_or_path(exe_dir.as_deref())
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
}

fn models_dir(app: &AppHandle) -> CmdResult<PathBuf> {
    Ok(app.path().app_data_dir().map_err(err)?.join("models"))
}

#[derive(Clone, Serialize)]
struct Progress {
    task: &'static str,
    /// 0..1, or null when unknown.
    value: Option<f64>,
    message: String,
}

fn emit(app: &AppHandle, task: &'static str, value: Option<f64>, message: impl Into<String>) {
    let _ = app.emit("progress", Progress { task, value, message: message.into() });
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

// ---------------------------------------------------------------- app info

#[derive(Serialize)]
struct ModelEntry {
    id: &'static str,
    label: &'static str,
    size_mb: u32,
    note: &'static str,
    downloaded: bool,
}

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    gpu_backend: &'static str,
    ffmpeg_ok: bool,
    /// yt-dlp (for opening videos from a link) is installed.
    ytdlp_ok: bool,
    ytdlp_hint: &'static str,
    ffmpeg_path: String,
    models: Vec<ModelEntry>,
    default_model: &'static str,
}

fn gpu_backend() -> &'static str {
    if cfg!(feature = "cuda") {
        "NVIDIA CUDA"
    } else if cfg!(feature = "vulkan") {
        "Vulkan (NVIDIA / AMD / Intel)"
    } else if cfg!(feature = "metal") {
        "Apple Metal"
    } else {
        "CPU only"
    }
}

#[tauri::command]
fn app_info(app: AppHandle) -> CmdResult<AppInfo> {
    let dir = models_dir(&app)?;
    let paths = ffmpeg_paths();
    let ffmpeg_ok = paths.command_ok();
    Ok(AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        gpu_backend: gpu_backend(),
        ffmpeg_ok,
        ytdlp_ok: download::find_ytdlp(exe_dir().as_deref()).is_some(),
        ytdlp_hint: download::install_hint(),
        ffmpeg_path: paths.ffmpeg.display().to_string(),
        models: models::MODELS
            .iter()
            .map(|m| ModelEntry {
                id: m.id,
                label: m.label,
                size_mb: m.size_mb,
                note: m.note,
                downloaded: models::is_downloaded(&dir, m.id),
            })
            .collect(),
        default_model: models::DEFAULT_MODEL,
    })
}

#[tauri::command]
fn cancel(state: State<'_, AppState>) {
    state.cancel.store(true, Ordering::Relaxed);
}

fn reset_cancel(state: &AppState) -> Arc<AtomicBool> {
    state.cancel.store(false, Ordering::Relaxed);
    state.cancel.clone()
}

// ---------------------------------------------------------------- open + silences

#[derive(Serialize)]
struct Opened {
    info: MediaInfo,
    /// [min, max] pairs for drawing the waveform.
    peaks: Vec<[f32; 2]>,
    threshold_db: f32,
    timeline: Timeline,
}

#[tauri::command]
async fn open_media(
    app: AppHandle,
    state: State<'_, AppState>,
    path: PathBuf,
    silence: SilenceSettings,
) -> CmdResult<Opened> {
    let paths = ffmpeg_paths();
    emit(&app, "open", None, "Reading file");
    let p = path.clone();
    let (info, samples) = blocking(move || {
        let info = media::probe(&paths, &p).map_err(err)?;
        if !info.has_audio {
            return Err("This file has no audio track, so there is nothing to cut or caption.".into());
        }
        let samples = media::decode_audio(&paths, &p).map_err(err)?;
        Ok((info, samples))
    })
    .await?;

    let levels = silence::frame_levels_db(&samples, media::ANALYSIS_RATE);
    let peaks = silence::waveform_peaks(&samples, 4000);
    let analysis = silence::detect_from_levels(&levels, &silence);
    let mut timeline = Timeline::new(info.duration);
    timeline.replace_kind(RegionKind::Silence, analysis.silences.iter().map(|s| (*s, None)));

    *state.loaded.lock().unwrap() = Some(Loaded { path, samples: Arc::new(samples), levels: Arc::new(levels) });
    emit(&app, "open", Some(1.0), "Ready");
    Ok(Opened { info, peaks, threshold_db: analysis.threshold_db, timeline })
}

#[derive(Serialize)]
struct Detected {
    threshold_db: f32,
    timeline: Timeline,
}

/// Re-run silence detection with new settings, keeping every other region.
#[tauri::command]
fn detect_silences(state: State<'_, AppState>, timeline: Timeline, silence: SilenceSettings) -> CmdResult<Detected> {
    let guard = state.loaded.lock().unwrap();
    let loaded = guard.as_ref().ok_or("No file is open.")?;
    let analysis = silence::detect_from_levels(&loaded.levels, &silence);
    let mut timeline = timeline;
    timeline.replace_kind(RegionKind::Silence, analysis.silences.iter().map(|s| (*s, None)));
    Ok(Detected { threshold_db: analysis.threshold_db, timeline })
}

// ---------------------------------------------------------------- models + transcription

#[tauri::command]
async fn download_model(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let dir = models_dir(&app)?;
    let cancel = reset_cancel(&state);
    let label = models::find(&id).map(|m| m.label).unwrap_or("model");
    let a = app.clone();
    blocking(move || {
        let mut last = -1i64;
        models::download(
            &dir,
            &id,
            |done, total| {
                let pct = total.map(|t| done as f64 / t.max(1) as f64);
                let step = pct.map(|p| (p * 200.0) as i64).unwrap_or((done >> 22) as i64);
                if step != last {
                    last = step;
                    emit(&a, "download", pct, format!("Downloading {label}: {} MB", done / 1_000_000));
                }
            },
            Some(cancel),
        )
        .map(|_| ())
        .map_err(err)
    })
    .await
}

#[derive(Deserialize)]
struct TranscribeRequest {
    model: String,
    language: Option<String>,
    use_gpu: bool,
    silence: SilenceSettings,
    profanity: ProfanitySettings,
    timeline: Timeline,
    /// Keep ums and false starts in the transcript so they can be cut.
    #[serde(default)]
    verbatim: bool,
}

#[derive(Serialize)]
struct Transcribed {
    transcript: Transcript,
    timeline: Timeline,
}

#[tauri::command]
async fn transcribe(app: AppHandle, state: State<'_, AppState>, req: TranscribeRequest) -> CmdResult<Transcribed> {
    let model = models::path_in(&models_dir(&app)?, &req.model);
    if !model.is_file() {
        return Err("That speech model isn't downloaded yet.".into());
    }
    let (samples, levels) = {
        let guard = state.loaded.lock().unwrap();
        let l = guard.as_ref().ok_or("No file is open.")?;
        (l.samples.clone(), l.levels.clone())
    };
    let cancel = reset_cancel(&state);
    let a = app.clone();
    let opts = TranscribeOptions {
        language: req.language.filter(|l| !l.is_empty() && l != "auto"),
        use_gpu: req.use_gpu,
        verbatim: req.verbatim,
        ..Default::default()
    };
    emit(&app, "transcribe", Some(0.0), "Loading speech model");

    let mut transcript = blocking(move || {
        let progress = move |p: i32| emit(&a, "transcribe", Some(p as f64 / 100.0), format!("Transcribing {p}%"));
        transcript::transcribe(&model, &samples, &opts, progress, Some(cancel)).map_err(err)
    })
    .await?;

    let threshold = req.silence.threshold_db.unwrap_or_else(|| silence::auto_threshold(&levels));
    transcript::align_to_speech(&mut transcript.words, &silence::speech_spans(&levels, threshold, 0.25));

    let mut timeline = req.timeline;
    timeline.replace_kind(RegionKind::Profanity, profanity::find(&transcript.words, &req.profanity));
    emit(&app, "transcribe", Some(1.0), format!("{} words", transcript.words.len()));
    Ok(Transcribed { transcript, timeline })
}

/// Re-scan for swear words after the user edits the word list or transcript.
#[tauri::command]
fn find_profanity(timeline: Timeline, words: Vec<transcript::Word>, profanity: ProfanitySettings) -> Timeline {
    let mut timeline = timeline;
    timeline.replace_kind(RegionKind::Profanity, profanity::find(&words, &profanity));
    timeline
}

/// Find false starts, stutters and fillers; replaces any earlier bad-take regions.
#[tauri::command]
fn find_bad_takes(state: State<'_, AppState>, timeline: Timeline, words: Vec<transcript::Word>, cleanup: CleanupSettings) -> Timeline {
    let mut timeline = timeline;
    // Snap cuts into real pauses when the file's audio is loaded (word timings alone are rough).
    let found = match state.loaded.lock().unwrap().as_ref() {
        Some(l) => cleanup::find_snapped(&words, &cleanup, &l.levels),
        None => cleanup::find(&words, &cleanup),
    };
    timeline.replace_kind(RegionKind::BadTake, found);
    timeline
}

// ---------------------------------------------------------------- export

#[derive(Deserialize)]
struct ExportRequest {
    output: PathBuf,
    timeline: Timeline,
    words: Vec<transcript::Word>,
    render: RenderSettings,
    captions: CaptionSettings,
    write_srt: bool,
    #[serde(default)]
    burn: BurnSettings,
    #[serde(default)]
    zoom: ZoomSettings,
}

#[derive(Serialize)]
struct Exported {
    output: PathBuf,
    srt: Option<PathBuf>,
    encoder: render::VideoEncoder,
    duration: f64,
    /// Something worth telling the user (e.g. face tracking fell back to a fixed crop).
    note: Option<String>,
}

#[tauri::command]
async fn export(app: AppHandle, state: State<'_, AppState>, req: ExportRequest) -> CmdResult<Exported> {
    let source = {
        let guard = state.loaded.lock().unwrap();
        guard.as_ref().ok_or("No file is open.")?.path.clone()
    };
    if source == req.output {
        return Err("Choose a different file name; exporting over the original isn't allowed.".into());
    }
    let cancel = reset_cancel(&state);
    let fonts_dir = app.path().resource_dir().ok().map(|d| d.join("fonts"));
    let a = app.clone();
    blocking(move || {
        let paths = ffmpeg_paths();
        let info = media::probe(&paths, &source).map_err(err)?;
        emit(&a, "export", Some(0.0), "Starting export");

        let out_words = captions::output_words(&req.words, &req.timeline, &req.captions);
        let mut effects = VideoEffects { zoom_focus_y: req.zoom.focus_y, ..Default::default() };
        if info.has_video {
            effects.zoom = zoom::plan(&req.timeline, &out_words, &req.zoom);
            if req.burn.enabled && !req.words.is_empty() {
                let cues = captions::build_cues(&req.words, &req.timeline, &req.captions);
                let (w, h) = (info.width.unwrap_or(1920), info.height.unwrap_or(1080));
                effects.subtitles = Some(burn::to_ass(&cues, &req.burn, w, h));
                effects.fonts_dir = fonts_dir.filter(|d| d.is_dir());
            }
        }

        let outcome = render::render(
            &paths,
            &info,
            &req.timeline,
            &req.output,
            &req.render,
            &effects,
            |p| emit(&a, "export", Some(p), format!("Exporting {:.0}%", p * 100.0)),
            Some(cancel),
        )
        .map_err(err)?;

        let srt = if req.write_srt && !req.words.is_empty() {
            let srt_path = req.output.with_extension("srt");
            let cues = captions::build_cues(&req.words, &req.timeline, &req.captions);
            std::fs::write(&srt_path, captions::to_srt(&cues)).map_err(err)?;
            Some(srt_path)
        } else {
            None
        };
        emit(&a, "export", Some(1.0), "Done");
        Ok(Exported { output: outcome.output, srt, encoder: outcome.encoder, duration: outcome.duration, note: None })
    })
    .await
}

// ---------------------------------------------------------------- chapters

#[derive(Deserialize)]
struct FindChaptersRequest {
    words: Vec<transcript::Word>,
    /// The edit as it stands; chapter times are given on this timeline.
    timeline: Timeline,
    #[serde(default)]
    settings: ChapterSettings,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    llm_model: Option<String>,
}

/// One chapter, with where it is in the edited video and in the original (for seeking).
#[derive(Serialize)]
struct PlacedChapter {
    title: String,
    output_start: f64,
    source_start: f64,
}

#[derive(Serialize)]
struct FoundChapters {
    chapters: Vec<PlacedChapter>,
    used_llm: bool,
    note: Option<String>,
}

#[tauri::command]
async fn find_chapters(req: FindChaptersRequest) -> CmdResult<FoundChapters> {
    if req.words.is_empty() {
        return Err("Transcribe the video first; chapters are found from what is said.".into());
    }
    blocking(move || {
        let duration = req.timeline.duration;
        let mut note = None;
        let mut found: Option<Vec<chapters::Chapter>> = None;
        let mut used_llm = false;
        if let Some(key) = req.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            let model = req.llm_model.as_deref().unwrap_or("claude-sonnet-5-5");
            match chapters::find_with_llm(&req.words, duration, &req.settings, key, model) {
                Ok(c) if !c.is_empty() => {
                    found = Some(c);
                    used_llm = true;
                }
                Ok(_) => note = Some("Claude returned no usable chapters, so the offline method was used.".to_string()),
                Err(e) => note = Some(format!("Claude couldn't be used ({e}), so the offline method was used.")),
            }
        }
        let source = found.unwrap_or_else(|| chapters::find_heuristic(&req.words, duration, &req.settings));
        if source.is_empty() {
            let hint = "No chapters found. YouTube needs at least 3, each 10 seconds or longer, so the video may be too short or too uniform.";
            note = Some(match note {
                Some(n) => format!("{n} {hint}"),
                None => hint.to_string(),
            });
        }
        let placed = chapters::to_output(&source, &req.timeline)
            .into_iter()
            .map(|c| PlacedChapter { source_start: chapters::output_to_source(&req.timeline, c.start), output_start: c.start, title: c.title })
            .collect();
        Ok(FoundChapters { chapters: placed, used_llm, note })
    })
    .await
}

// ---------------------------------------------------------------- podcast mode

#[derive(Deserialize)]
struct ComposePodcastRequest {
    /// One camera per speaker, in speaker order.
    cameras: Vec<PathBuf>,
    /// One microphone per speaker; an empty path means "use that camera's own audio".
    mics: Vec<PathBuf>,
    #[serde(default)]
    wide: Option<PathBuf>,
}

/// Switch between the speakers' cameras by who is talking and write one video.
#[tauri::command]
async fn compose_podcast(app: AppHandle, state: State<'_, AppState>, req: ComposePodcastRequest) -> CmdResult<PathBuf> {
    if req.cameras.len() < 2 {
        return Err("Podcast mode needs at least two speakers, each with a camera.".into());
    }
    let mics: Vec<PathBuf> = req
        .cameras
        .iter()
        .enumerate()
        .map(|(i, cam)| match req.mics.get(i) {
            Some(m) if !m.as_os_str().is_empty() => m.clone(),
            _ => cam.clone(),
        })
        .collect();
    let dir = app.path().app_data_dir().map_err(err)?.join("podcasts");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let stem = req.cameras[0].file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "podcast".into());
    let mut output = dir.join(format!("{stem}-podcast.mp4"));
    let mut n = 2;
    while output.exists() {
        output = dir.join(format!("{stem}-podcast-{n}.mp4"));
        n += 1;
    }
    let cancel = reset_cancel(&state);
    let a = app.clone();
    emit(&app, "export", None, "Listening to each microphone");
    blocking(move || {
        let paths = ffmpeg_paths();
        let levels = podcast::mic_levels(&paths, &mics).map_err(err)?;
        let shots = podcast::plan_shots(&levels, &PodcastSettings::default(), req.wide.is_some());
        if shots.is_empty() {
            return Err("There was no audio to follow.".into());
        }
        let info = media::probe(&paths, &req.cameras[0]).map_err(err)?;
        let canvas = podcast::Canvas {
            width: info.width.unwrap_or(1920) / 2 * 2,
            height: info.height.unwrap_or(1080) / 2 * 2,
            fps: info.fps.filter(|f| *f > 1.0 && *f < 121.0).unwrap_or(30.0),
        };
        let rig = podcast::Rig { cameras: req.cameras.clone(), mics, wide: req.wide.clone() };
        podcast::compose(
            &paths,
            &rig,
            &shots,
            canvas,
            &output,
            |p| emit(&a, "export", Some(p), format!("Switching cameras {:.0}%", p * 100.0)),
            Some(cancel),
        )
        .map_err(err)?;
        Ok(output)
    })
    .await
}

// ---------------------------------------------------------------- open from a link

/// Download a video from a web link (via the user's yt-dlp) and return the file's path.
#[tauri::command]
async fn fetch_video(app: AppHandle, state: State<'_, AppState>, url: String) -> CmdResult<PathBuf> {
    let url = download::validate_url(&url).map_err(err)?;
    let ytdlp = download::find_ytdlp(exe_dir().as_deref())
        .ok_or_else(|| format!("yt-dlp isn't installed. {}", download::install_hint()))?;
    let dir = app.path().app_data_dir().map_err(err)?.join("downloads");
    let cancel = reset_cancel(&state);
    let a = app.clone();
    emit(&app, "download", None, "Contacting the site");
    blocking(move || {
        let paths = ffmpeg_paths();
        download::download(
            &paths,
            &ytdlp,
            &url,
            &dir,
            |p| emit(&a, "download", Some(p), format!("Downloading {:.0}%", p * 100.0)),
            Some(cancel),
        )
        .map_err(err)
    })
    .await
}

// ---------------------------------------------------------------- shorts

#[derive(Deserialize)]
struct FindShortsRequest {
    words: Vec<transcript::Word>,
    duration: f64,
    #[serde(default)]
    settings: ShortsSettings,
    /// Anthropic API key. Without one, the offline heuristic is used.
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    llm_model: Option<String>,
}

#[derive(Serialize)]
struct FoundShorts {
    shorts: Vec<ShortCandidate>,
    used_llm: bool,
    /// Why the heuristic was used instead of Claude, when that happened.
    note: Option<String>,
}

#[tauri::command]
async fn find_shorts(req: FindShortsRequest) -> CmdResult<FoundShorts> {
    if req.words.is_empty() {
        return Err("Transcribe the video first; shorts are picked from the transcript.".into());
    }
    blocking(move || {
        let key = req.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
        let mut note = None;
        if let Some(key) = key {
            let model = req.llm_model.as_deref().unwrap_or("claude-sonnet-5-5");
            match shorts::find_with_llm(&req.words, req.duration, &req.settings, key, model) {
                Ok(found) if !found.is_empty() => return Ok(FoundShorts { shorts: found, used_llm: true, note: None }),
                Ok(_) => note = Some("Claude returned no usable moments, so the offline picker was used.".to_string()),
                Err(e) => note = Some(format!("Claude couldn't be used ({e}), so the offline picker was used.")),
            }
        }
        let shorts = shorts::find_heuristic(&req.words, &req.settings);
        if shorts.is_empty() && req.settings.brief().is_some() {
            let hint = "No moments mention those words. Try other words, or add an Anthropic key so Claude can match by meaning.";
            note = Some(match note {
                Some(n) => format!("{n} {hint}"),
                None => hint.to_string(),
            });
        }
        Ok(FoundShorts { shorts, used_llm: false, note })
    })
    .await
}

#[derive(Deserialize)]
struct ExportShortRequest {
    output: PathBuf,
    pick: ShortCandidate,
    words: Vec<transcript::Word>,
    #[serde(default)]
    render: RenderSettings,
    #[serde(default)]
    burn: BurnSettings,
    #[serde(default)]
    silence: SilenceSettings,
    #[serde(default)]
    profanity: ProfanitySettings,
    /// Remove pauses inside the clip.
    #[serde(default)]
    tighten: bool,
    /// 0 = left, 0.5 = centre, 1 = right.
    #[serde(default = "centre")]
    focus_x: f64,
    /// Pan the crop to follow the speaker's face.
    #[serde(default = "yes")]
    follow_face: bool,
    /// Show the clip's title at the top for the first few seconds.
    #[serde(default = "yes")]
    title_card: bool,
    /// Stack two people in a split-screen when both are on camera.
    #[serde(default = "yes")]
    split_screen: bool,
    /// Source ranges the user deleted by hand in the editor; they carry over to the short.
    #[serde(default)]
    cuts: Vec<dropcut_core::Span>,
    /// Cut false starts, stutters and fillers inside the short.
    #[serde(default = "yes")]
    clean_takes: bool,
    /// Add stock cutaways from Pexels (needs `pexels_key`).
    #[serde(default)]
    broll: bool,
    #[serde(default)]
    pexels_key: Option<String>,
    /// Anthropic key: lets Claude choose where B-roll goes and what to search for.
    #[serde(default)]
    api_key: Option<String>,
}

fn yes() -> bool {
    true
}

fn centre() -> f64 {
    0.5
}

#[tauri::command]
async fn export_short(app: AppHandle, state: State<'_, AppState>, req: ExportShortRequest) -> CmdResult<Exported> {
    let (source, levels) = {
        let guard = state.loaded.lock().unwrap();
        let l = guard.as_ref().ok_or("No file is open.")?;
        (l.path.clone(), l.levels.clone())
    };
    if source == req.output {
        return Err("Choose a different file name; exporting over the original isn't allowed.".into());
    }
    let cancel = reset_cancel(&state);
    let fonts_dir = app.path().resource_dir().ok().map(|d| d.join("fonts"));
    let broll_dir = app.path().app_data_dir().map_err(err)?.join("broll");
    let a = app.clone();
    blocking(move || {
        let paths = ffmpeg_paths();
        let info = media::probe(&paths, &source).map_err(err)?;
        if !info.has_video {
            return Err("Shorts need a video file.".into());
        }
        emit(&a, "export", Some(0.0), "Starting export");

        let silences = if req.tighten { silence::detect_from_levels(&levels, &req.silence).silences } else { Vec::new() };
        let mut timeline = shorts::clip_timeline_with(info.duration, &req.pick, &silences, &req.cuts);
        if req.clean_takes {
            shorts::apply_cleanup(&mut timeline, &req.words, &req.pick, &CleanupSettings::default(), Some(&levels));
        }
        timeline.replace_kind(RegionKind::Profanity, profanity::find(&req.words, &req.profanity));

        let mut vertical = Vertical { focus_x: req.focus_x.clamp(0.0, 1.0), ..Default::default() };
        let mut note = None;
        let mut split_layout = false;
        if req.follow_face && info.width.unwrap_or(0) as f64 / info.height.unwrap_or(1).max(1) as f64 > 9.0 / 16.0 {
            emit(&a, "export", None, "Looking for faces");
            let frames = UltraFace::new().and_then(|mut det| {
                reframe::detect_frames(&paths, &source, req.pick.start, req.pick.end, &mut det, 3.0, |p| {
                    emit(&a, "export", Some(p), format!("Looking for faces {:.0}%", p * 100.0))
                })
            });
            match frames {
                Ok(frames) => {
                    let plan = reframe::plan_reframe(&frames, &timeline, req.split_screen);
                    split_layout = plan.layout == reframe::Layout::Split;
                    if plan.layout == reframe::Layout::Fixed {
                        note = Some("No steady face was found, so the crop position setting was used.".to_string());
                    }
                    vertical.apply(&plan);
                }
                Err(e) => note = Some(format!("Face tracking failed ({e}); the crop position setting was used.")),
            }
        }

        let cues = captions::build_cues(&req.words, &timeline, &shorts::caption_settings());
        // Stock cutaways (optional). Failures here never stop the export; they become a note.
        let mut credits: Vec<String> = Vec::new();
        let mut broll_cuts = Vec::new();
        if req.broll {
            match req.pexels_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
                None => note = Some("B-roll needs a free Pexels API key, so none was added.".to_string()),
                Some(key) => {
                    emit(&a, "export", None, "Finding B-roll");
                    let out_words: Vec<transcript::Word> = captions::output_words(&req.words, &timeline, &shorts::caption_settings())
                        .iter()
                        .map(|w| transcript::Word { text: w.text.clone(), start: w.start, end: w.end, confidence: 1.0 })
                        .collect();
                    let bs = BrollSettings::default();
                    let dur = timeline.output_duration();
                    let mut moments = Vec::new();
                    if let Some(k) = req.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
                        if let Ok(m) = broll::find_with_llm(&out_words, dur, &bs, k, "claude-sonnet-5-5") {
                            moments = m;
                        }
                    }
                    if moments.is_empty() {
                        moments = broll::plan_heuristic(&out_words, dur, &bs);
                    }
                    let portrait = info.width.unwrap_or(0) > 0; // shorts are always vertical
                    let g = broll::gather(broll::PEXELS_API, key, &moments, &broll_dir, portrait, |p| {
                        emit(&a, "export", Some(p), format!("Finding B-roll {:.0}%", p * 100.0))
                    });
                    if let Some(first) = g.notes.first() {
                        note = Some(format!("Some B-roll was skipped ({first})."));
                    }
                    broll_cuts = g.cuts;
                    credits = g.credits;
                }
            }
        }

        let mut effects = VideoEffects { zoom_focus_y: 0.4, vertical: Some(vertical), broll: broll_cuts, ..Default::default() };
        if req.burn.enabled {
            let mut burn_settings = req.burn.clone();
            if split_layout {
                // Captions on the seam between the two people, not over a face.
                burn_settings.position = burn::CaptionPosition::Center;
            }
            // A title card would sit on the top person's head in a split-screen, so skip it there.
            let card = if req.title_card && !split_layout { shorts::title_card(&req.pick, timeline.output_duration()) } else { None };
            effects.subtitles = Some(burn::to_ass_with_title(&cues, &burn_settings, shorts::OUT_W, shorts::OUT_H, card.as_ref()));
            effects.fonts_dir = fonts_dir.filter(|d| d.is_dir());
        }
        let outcome = render::render(
            &paths,
            &info,
            &timeline,
            &req.output,
            &req.render,
            &effects,
            |p| emit(&a, "export", Some(p), format!("Exporting short {:.0}%", p * 100.0)),
            Some(cancel),
        )
        .map_err(err)?;
        // Record caption + hashtags for the scheduler hand-off; never fail the export over it.
        if let Some(dir) = outcome.output.parent() {
            let file = outcome.output.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let src_name = source.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let entry = dropcut_core::publish::entry_with_credits(&file, &req.pick, &req.words, outcome.duration, credits);
            if let Err(e) = dropcut_core::publish::record(dir, &src_name, entry) {
                note.get_or_insert_with(|| format!("Couldn't update {} ({e}).", dropcut_core::publish::MANIFEST_FILE));
            }
        }
        emit(&a, "export", Some(1.0), "Done");
        Ok(Exported { output: outcome.output, srt: None, encoder: outcome.encoder, duration: outcome.duration, note })
    })
    .await
}

/// Captions for the current edit, for previewing in the UI.
#[tauri::command]
fn preview_captions(timeline: Timeline, words: Vec<transcript::Word>, captions: CaptionSettings) -> Vec<captions::Cue> {
    captions::build_cues(&words, &timeline, &captions)
}

/// Punch-in zooms for the current edit, for previewing in the UI.
#[tauri::command]
fn preview_zoom(timeline: Timeline, words: Vec<transcript::Word>, captions: CaptionSettings, zoom: ZoomSettings) -> Vec<ZoomSegment> {
    let out_words = captions::output_words(&words, &timeline, &captions);
    zoom::plan(&timeline, &out_words, &zoom)
}

#[tauri::command]
fn reveal(path: PathBuf) -> CmdResult<()> {
    let target = path.parent().unwrap_or(&path).to_path_buf();
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener).arg(target).spawn().map(|_| ()).map_err(err)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            app_info,
            cancel,
            open_media,
            detect_silences,
            download_model,
            transcribe,
            find_profanity,
            find_bad_takes,
            export,
            fetch_video,
            compose_podcast,
            find_chapters,
            find_shorts,
            export_short,
            preview_captions,
            preview_zoom,
            reveal,
        ])
        .run(tauri::generate_context!())
        .expect("error while running DropCut");
}
