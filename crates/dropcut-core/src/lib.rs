//! DropCut core engine.
//!
//! Everything that touches media lives here so the desktop app and the CLI
//! share one implementation:
//!
//! * [`media`]: probing files and decoding audio through ffmpeg
//! * [`silence`]: finding quiet stretches and building waveform peaks
//! * [`timeline`]: the edit decision list (what to keep, what to drop)
//! * [`transcript`]: word-level transcripts and transcription (Whisper)
//! * [`profanity`]: finding and masking swear words
//! * [`captions`]: grouping words into caption lines and writing SRT
//! * [`burn`]: animated captions burned into the video (ASS)
//! * [`zoom`]: automatic punch-in zooms
//! * [`render`]: turning a timeline into a finished video with ffmpeg
//! * [`models`]: the Whisper model catalogue and downloads
//! * [`priority`]: Gaming mode (low priority, capped threads)

pub mod burn;
pub mod captions;
pub mod error;
pub mod media;
pub mod models;
pub mod priority;
pub mod profanity;
pub mod render;
pub mod silence;
pub mod timeline;
pub mod transcript;
pub mod zoom;

pub use error::{Error, Result};
pub use media::{FfmpegPaths, MediaInfo};
pub use timeline::{Region, RegionKind, Span, Timeline};
pub use transcript::{Transcript, Word};
