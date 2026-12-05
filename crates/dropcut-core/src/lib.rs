//! DropCut core engine.
//!
//! Everything that touches media lives here so the desktop app and the CLI
//! share one implementation:
//!
//! * [`download`]: fetching a video from a link with yt-dlp
//! * [`media`]: probing files and decoding audio through ffmpeg
//! * [`silence`]: finding quiet stretches and building waveform peaks
//! * [`timeline`]: the edit decision list (what to keep, what to drop)
//! * [`transcript`]: word-level transcripts and transcription (Whisper)
//! * [`podcast`]: switching between speakers' cameras using their microphones
//! * [`profanity`]: finding and masking swear words
//! * [`chapters`]: splitting a video into titled topics (YouTube timestamps)
//! * [`cleanup`]: finding false starts, stutters and filler words to cut
//! * [`captions`]: grouping words into caption lines and writing SRT
//! * [`broll`]: stock cutaway clips (Pexels) laid over a short
//! * [`burn`]: animated captions burned into the video (ASS)
//! * [`publish`]: captions, hashtags and the manifest a scheduler reads
//! * [`reframe`]: finding and following the speaker's face for 9:16 crops
//! * [`zoom`]: automatic punch-in zooms
//! * [`shorts`]: finding the best short clips and framing them 9:16
//! * [`render`]: turning a timeline into a finished video with ffmpeg
//! * [`models`]: the Whisper model catalogue and downloads

pub mod broll;
pub mod burn;
pub mod cleanup;
pub mod captions;
pub mod chapters;
pub mod download;
pub mod error;
pub mod media;
pub mod models;
pub mod podcast;
pub mod profanity;
pub mod publish;
pub mod reframe;
pub mod render;
pub mod shorts;
pub mod silence;
pub mod timeline;
pub mod transcript;
pub mod zoom;

pub use error::{Error, Result};
pub use media::{FfmpegPaths, MediaInfo};
pub use timeline::{Region, RegionKind, Span, Timeline};
pub use transcript::{Transcript, Word};
