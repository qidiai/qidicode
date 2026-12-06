//! xAI Speech-to-Text: streaming `wss://api.x.ai/v1/stt`, plus the local
//! offline engine backend (`stt::local`).

pub mod local;
mod streaming;
mod types;

pub use streaming::{StreamingSttEvent, StreamingSttSession};
pub use types::{SttServerEvent, SttTranscriptPartial};
