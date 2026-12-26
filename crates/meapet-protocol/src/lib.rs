//! Headless protocol types, unified capability registry, and local IPC transport for MeaPet.
//!
//! Strictly UI-free: zero `winit`, `tauri`, graphics, or WebView dependencies.

pub mod capabilities;
pub mod ipc;
pub mod messages;
pub mod segment;

pub use capabilities::{
    builtin_tool_definitions, validate_tool_name, CapabilityRegistry, ToolDefinition,
    ToolErrorCode, ToolExecutionError, ToolHandler, ToolInvocation,
};
pub use ipc::{
    default_endpoint_for_pid, endpoint_to_address, make_pong, sanitize_endpoint, IpcClient,
    IpcError, IpcServer, PingReply,
};
pub use messages::{
    decode_frame, encode_frame, read_frame, unix_nanos_now, ChatAttachment, IpcMessage,
    PanelCommand, PanelToPet, PetSnapshot, PetToPanel, ProtocolError, MAX_IPC_FRAME_BYTES,
};
pub use segment::{
    canonical_tts_language, normalize_voice_language, CompanionState, ConversationKey,
    ErrorCategory, FileAttachmentMeta, FrontendCapabilities, ReplySegment, SystemTimelineEntry,
    TurnStatus, TurnTranscript, REPLY_REQUIRED_FIELDS,
};
