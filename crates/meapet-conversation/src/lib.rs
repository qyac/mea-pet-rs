//! Headless conversation layer for MeaPet:
//! - [`parser`]: Streaming & full segmented reply protocol parser (`<MEAPET_SEGMENT>` & legacy `<MEA_PET_SEGMENT>`)
//! - [`sentence_splitter`]: Pure sentence-level streaming splitter
//! - [`generation`]: Single `CancellationToken` / `GenerationToken` guard preventing cross-turn races
//! - [`presentation`]: Headless bubble & TTS synchronization state machine
//! - [`prompts`]: Segmented output contract prompt builder
//!
//! Strictly UI-free: zero window, graphics, or WebView dependencies.

pub mod generation;
pub mod parser;
pub mod presentation;
pub mod prompts;
pub mod sentence_splitter;

pub use generation::{GenerationGuard, TurnToken};
pub use parser::{
    parse_reply_output, MeaPetOutputStreamParser, ParseResult, ProtocolIssue, StreamParseEvent,
    MAX_RAW_CHARS,
};
pub use presentation::{PresentationAction, PresentationInput, TurnPresentation};
pub use prompts::build_output_protocol_prompt;
pub use sentence_splitter::{
    is_sentence_boundary, normalize_for_voice_match, SentenceBuffer, DEFAULT_MIN_CHARS,
};
