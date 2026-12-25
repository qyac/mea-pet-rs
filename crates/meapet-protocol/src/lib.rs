//! Headless protocol types and local IPC transport for MeaPet dual-shell architecture.
//!
//! Strictly UI-free: zero `winit`, `tauri`, graphics, or WebView dependencies.

pub mod ipc;
pub mod messages;

pub use ipc::{
    default_endpoint_for_pid, endpoint_to_address, make_pong, sanitize_endpoint, IpcClient,
    IpcError, IpcServer, PingReply,
};
pub use messages::{
    decode_frame, encode_frame, read_frame, unix_nanos_now, IpcMessage, PanelCommand, PanelToPet,
    PetSnapshot, PetToPanel, ProtocolError, MAX_IPC_FRAME_BYTES,
};
