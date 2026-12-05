// Mirrors the serde types in dropcut-core. Keep in sync with the Rust side.

export interface Span {
  start: number;
  end: number;
}

export type RegionKind = "silence" | "manual" | "profanity" | "bad_take";

export interface Region {
  id: number;
  kind: RegionKind;
  span: Span;
  active: boolean;
  label?: string;
}

export interface Timeline {
  duration: number;
  regions: Region[];
}

export interface Word {
  text: string;
  start: number;
  end: number;
  confidence: number;
}

export interface Transcript {
  language: string | null;
  words: Word[];
}

export interface MediaInfo {
  path: string;
  duration: number;
  has_video: boolean;
  has_audio: boolean;
  width: number | null;
  height: number | null;
  fps: number | null;
}

export interface SilenceSettings {
  threshold_db: number | null;
  min_silence: number;
  pad_before: number;
  pad_after: number;
}

export type CensorMode = "mute" | "bleep";

export interface CleanupSettings {
  enabled: boolean;
  retakes: boolean;
  stutters: boolean;
  fillers: boolean;
  max_gap: number;
}

export interface ProfanitySettings {
  enabled: boolean;
  mode: CensorMode;
  extra_words: string[];
  allowed_words: string[];
  padding: number;
}

export interface CaptionSettings {
  max_chars: number;
  max_words: number;
  max_duration: number;
  break_on_gap: number;
  uppercase: boolean;
  mask_profanity: boolean;
}

export type CaptionStyle = "clean" | "highlight" | "pop" | "karaoke";
export type CaptionPosition = "bottom" | "raised" | "center";

export interface BurnSettings {
  enabled: boolean;
  style: CaptionStyle;
  position: CaptionPosition;
  size: number;
  highlight: string;
}

export type ZoomMode = "on_cuts" | "on_sentences";

export interface ZoomSettings {
  enabled: boolean;
  mode: ZoomMode;
  amount: number;
  min_hold: number;
  focus_y: number;
}

export interface ZoomSegment {
  start: number;
  end: number;
  scale: number;
}

export type VideoEncoder = "auto" | "x264" | "nvenc" | "video_toolbox";
export type Quality = "draft" | "high" | "max";

export interface RenderSettings {
  encoder: VideoEncoder;
  quality: Quality;
  censor_mode: CensorMode;
}

export interface CueWord {
  text: string;
  start: number;
  end: number;
}

export interface Cue {
  start: number;
  end: number;
  text: string;
  words: CueWord[];
}

export interface ModelEntry {
  id: string;
  label: string;
  size_mb: number;
  note: string;
  downloaded: boolean;
}

export interface AppInfo {
  version: string;
  gpu_backend: string;
  ffmpeg_ok: boolean;
  ytdlp_ok: boolean;
  ytdlp_hint: string;
  ffmpeg_path: string;
  models: ModelEntry[];
  default_model: string;
}

export interface ShortCandidate {
  start: number;
  end: number;
  title: string;
  hook: string;
  score: number;
  /** "llm" or "heuristic" */
  source: string;
}

export interface ShortsSettings {
  count: number;
  min_seconds: number;
  max_seconds: number;
  /** Optional plain-words request, e.g. "every time pricing comes up". */
  prompt: string;
}

export interface FoundShorts {
  shorts: ShortCandidate[];
  used_llm: boolean;
  note: string | null;
}

export interface PlacedChapter {
  title: string;
  /** Position in the edited video. */
  output_start: number;
  /** Position in the original video (for seeking the player). */
  source_start: number;
}

export interface FoundChapters {
  chapters: PlacedChapter[];
  used_llm: boolean;
  note: string | null;
}

export interface Progress {
  task: "open" | "download" | "transcribe" | "export";
  value: number | null;
  message: string;
}

export interface Settings {
  silence: SilenceSettings;
  profanity: ProfanitySettings;
  cleanup: CleanupSettings;
  captions: CaptionSettings;
  render: RenderSettings;
  burn: BurnSettings;
  zoom: ZoomSettings;
  model: string;
  language: string;
  useGpu: boolean;
  /** Keep ums and false starts in the transcript so they can be cut. */
  verbatim: boolean;
  writeSrt: boolean;
}

export const defaultSettings: Settings = {
  silence: { threshold_db: null, min_silence: 0.5, pad_before: 0.12, pad_after: 0.18 },
  profanity: { enabled: true, mode: "mute", extra_words: [], allowed_words: [], padding: 0.04 },
  cleanup: { enabled: true, retakes: true, stutters: true, fillers: true, max_gap: 10 },
  captions: { max_chars: 32, max_words: 6, max_duration: 3, break_on_gap: 0.6, uppercase: false, mask_profanity: true },
  render: { encoder: "auto", quality: "high", censor_mode: "mute" },
  burn: { enabled: false, style: "highlight", position: "raised", size: 1, highlight: "#FFD23F" },
  zoom: { enabled: false, mode: "on_cuts", amount: 1.15, min_hold: 2, focus_y: 0.4 },
  model: "large-v3-turbo-q5_0",
  language: "auto",
  useGpu: true,
  verbatim: true,
  writeSrt: true,
};
