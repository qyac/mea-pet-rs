//! Native transparent frameless desktop pet window with pixel-alpha click-through,
//! smooth drag vs pat/click disambiguation, and reliable right-click handling.
//!
//! Phase 0 Gate 1 deliverable for MeaPet PC Rust rewrite.

pub mod hit_mask;
pub mod image_surface;
pub mod interaction;
pub mod metrics;
pub mod platform;
pub mod renderer;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowAttributes, WindowId, WindowLevel};

use crate::hit_mask::{AlphaHitMask, DEFAULT_ALPHA_THRESHOLD};
use crate::image_surface::{AlphaStats, PremultipliedFrame};
use crate::interaction::{
    ClientPoint, InteractionConfig, InteractionStateMachine, PetEvent, PointerButton, ScreenPoint,
};
use crate::metrics::{sample_memory, CpuSampler, MemoryMetrics};
use crate::platform::{
    attach_backend, global_cursor_position, set_pointer_capture, window_screen_origin,
    BackendAttachOptions,
};
use crate::renderer::{HitTestProbeReport, NativeWindowInfo, PetRenderer, WindowError};
#[cfg(not(target_os = "windows"))]
use crate::renderer::RenderBackendKind;

/// Runtime configuration for launching the native desktop pet window.
#[derive(Clone, Debug)]
pub struct PetWindowConfig {
    /// Path to an external alpha PNG or WebP sprite (never bundled in repo).
    pub sprite_path: PathBuf,
    /// Scale multiplier applied to sprite dimensions (ignored if `target_size` is set).
    pub scale: f32,
    /// Explicit `(width, height)` override in physical pixels.
    pub target_size: Option<(u32, u32)>,
    /// Pixels with `alpha > alpha_threshold` capture input; `alpha <= alpha_threshold` click through.
    pub alpha_threshold: u8,
    /// Optional initial screen position `(x, y)`. Defaults to bottom-right of primary monitor.
    pub initial_position: Option<(i32, i32)>,
    /// Pointer travel threshold (px) before left-press transitions into window drag.
    pub drag_threshold_px: f32,
    /// Hide from taskbar/Alt-Tab (desktop pet default = true).
    pub skip_taskbar: bool,
    /// Zero visual alpha for pixels <= `alpha_threshold` in the Win32 layered DIB (default = false
    /// to preserve full anti-aliasing smoothness while `alpha == 0` clicks through cross-process).
    pub clip_visual_alpha: bool,
    /// Optional timer (ms) after startup to sample RSS, idle CPU %, native window styles, and
    /// run a live `WM_NCHITTEST` probe, emitting a JSON report to stdout.
    pub metrics_after_ms: Option<u64>,
    /// Exit cleanly right after printing the `--metrics-after-ms` report.
    pub exit_after_metrics: bool,
    /// Optional hook: exit cleanly on right-click (useful for manual smoke tests).
    pub right_click_quits: bool,
}

impl PetWindowConfig {
    pub fn new(sprite_path: PathBuf) -> Self {
        Self {
            sprite_path,
            scale: 1.0,
            target_size: None,
            alpha_threshold: DEFAULT_ALPHA_THRESHOLD,
            initial_position: None,
            drag_threshold_px: 5.0,
            skip_taskbar: true,
            clip_visual_alpha: false,
            metrics_after_ms: None,
            exit_after_metrics: false,
            right_click_quits: false,
        }
    }
}

/// Structured metrics and live self-check report emitted by `--metrics-after-ms` / `--smoke-test`.
#[derive(Clone, Debug, Serialize)]
pub struct Gate1MetricsReport {
    pub sprite_path: String,
    pub alpha_threshold: u8,
    pub alpha_stats: AlphaStats,
    pub hit_mask_rect_count: usize,
    pub startup_ms: u64,
    pub settle_ms: u64,
    pub cpu_sample_window_ms: u64,
    pub idle_cpu_percent: f64,
    pub memory: MemoryMetrics,
    pub native_window: NativeWindowInfo,
    pub live_hit_test: Option<HitTestProbeReport>,
    pub budget_rss_under_40mb: bool,
    pub budget_idle_cpu_under_2pct: bool,
}

/// Runs the native transparent pet window event loop until closed (`Esc`, close request, or
/// `--exit-after-metrics`).
pub fn run_pet_window(config: PetWindowConfig) -> Result<(), WindowError> {
    let start_time = Instant::now();
    let frame = PremultipliedFrame::load_from_path(
        &config.sprite_path,
        config.scale,
        config.target_size,
    )?;
    let hit_mask = AlphaHitMask::from_rgba(
        &frame.straight_rgba,
        frame.width,
        frame.height,
        config.alpha_threshold,
    );
    let alpha_stats = frame.alpha_stats(config.alpha_threshold);
    let hit_mask_rect_count = hit_mask.to_rects().len();

    let event_loop = EventLoop::new().map_err(|e| WindowError::EventLoop(e.to_string()))?;
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = PetWindowApp {
        config,
        frame,
        hit_mask,
        alpha_stats,
        hit_mask_rect_count,
        interaction: InteractionStateMachine::new(InteractionConfig::default()),
        window: None,
        backend: None,
        window_origin: ScreenPoint { x: 100, y: 100 },
        last_client_cursor: ClientPoint { x: 0, y: 0 },
        has_cursor_moved: false,
        standby_click_through: false,
        process_start: start_time,
        window_ready_at: None,
        startup_ms: 0,
        settle_deadline: None,
        metrics_deadline: None,
        cpu_sampler: None,
        metrics_emitted: false,
        fatal_error: None,
    };
    app.interaction = InteractionStateMachine::new(InteractionConfig {
        drag_threshold_px: app.config.drag_threshold_px,
        ..InteractionConfig::default()
    });

    event_loop
        .run_app(&mut app)
        .map_err(|e| WindowError::EventLoop(e.to_string()))?;

    if let Some(err) = app.fatal_error {
        return Err(err);
    }
    Ok(())
}

struct PetWindowApp {
    config: PetWindowConfig,
    frame: PremultipliedFrame,
    hit_mask: AlphaHitMask,
    alpha_stats: AlphaStats,
    hit_mask_rect_count: usize,
    interaction: InteractionStateMachine,
    window: Option<Window>,
    backend: Option<Box<dyn PetRenderer>>,
    window_origin: ScreenPoint,
    last_client_cursor: ClientPoint,
    has_cursor_moved: bool,
    standby_click_through: bool,
    process_start: Instant,
    window_ready_at: Option<Instant>,
    startup_ms: u64,
    settle_deadline: Option<Instant>,
    metrics_deadline: Option<Instant>,
    cpu_sampler: Option<CpuSampler>,
    metrics_emitted: bool,
    fatal_error: Option<WindowError>,
}

impl PetWindowApp {
    fn resolve_initial_position(&self, event_loop: &ActiveEventLoop) -> (i32, i32) {
        if let Some(pos) = self.config.initial_position {
            return pos;
        }
        if let Some(monitor) = event_loop.primary_monitor() {
            let mon_pos = monitor.position();
            let mon_size = monitor.size();
            let margin = 48i32;
            let x = mon_pos.x + (mon_size.width as i32) - (self.frame.width as i32) - margin;
            let y = mon_pos.y + (mon_size.height as i32) - (self.frame.height as i32) - margin;
            return (x.max(mon_pos.x), y.max(mon_pos.y));
        }
        (120, 120)
    }

    fn current_screen_cursor(&self) -> ScreenPoint {
        if let Some(pt) = global_cursor_position() {
            return pt;
        }
        ScreenPoint {
            x: self.window_origin.x + self.last_client_cursor.x,
            y: self.window_origin.y + self.last_client_cursor.y,
        }
    }

    fn resolve_button_client_cursor(&mut self, screen: ScreenPoint) -> ClientPoint {
        let resolved = resolve_client_point(
            self.backend
                .as_ref()
                .and_then(|b| b.latest_pointer_client_pos()),
            self.has_cursor_moved.then_some(self.last_client_cursor),
            screen,
            self.window_origin,
        );
        self.last_client_cursor = resolved;
        resolved
    }

    fn handle_pet_events(&mut self, events: Vec<PetEvent>, event_loop: &ActiveEventLoop) {
        for event in events {
            match event {
                PetEvent::Click {
                    button,
                    client,
                    screen,
                    zone,
                } => {
                    eprintln!(
                        "[pet-window] click button={button:?} zone={} client=({}, {}) screen=({}, {})",
                        zone.as_str(),
                        client.x,
                        client.y,
                        screen.x,
                        screen.y
                    );
                }
                PetEvent::DoubleClick {
                    client,
                    screen,
                    zone,
                } => {
                    eprintln!(
                        "[pet-window] double_click zone={} client=({}, {}) screen=({}, {})",
                        zone.as_str(),
                        client.x,
                        client.y,
                        screen.x,
                        screen.y
                    );
                }
                PetEvent::RightClick {
                    client,
                    screen,
                    zone,
                } => {
                    eprintln!(
                        "[pet-window] right_click zone={} client=({}, {}) screen=({}, {})",
                        zone.as_str(),
                        client.x,
                        client.y,
                        screen.x,
                        screen.y
                    );
                    if self.config.right_click_quits {
                        eprintln!("[pet-window] exiting due to --right-click-quits");
                        event_loop.exit();
                    }
                }
                PetEvent::DragStart {
                    window_origin,
                    grab_screen,
                } => {
                    eprintln!(
                        "[pet-window] drag_start origin=({}, {}) grab=({}, {})",
                        window_origin.x, window_origin.y, grab_screen.x, grab_screen.y
                    );
                }
                PetEvent::DragMove { new_window_origin } => {
                    self.window_origin = new_window_origin;
                    if let Some(backend) = self.backend.as_mut() {
                        if let Err(err) = backend.set_position(new_window_origin.x, new_window_origin.y)
                        {
                            eprintln!("[pet-window] set_position error: {err}");
                        }
                    } else if let Some(win) = self.window.as_ref() {
                        win.set_outer_position(PhysicalPosition::new(
                            new_window_origin.x,
                            new_window_origin.y,
                        ));
                    }
                }
                PetEvent::DragEnd {
                    final_window_origin,
                } => {
                    self.window_origin = final_window_origin;
                    eprintln!(
                        "[pet-window] drag_end origin=({}, {})",
                        final_window_origin.x, final_window_origin.y
                    );
                }
            }
        }
    }

    fn check_metrics_schedule(&mut self, event_loop: &ActiveEventLoop) {
        if self.metrics_emitted {
            return;
        }
        let now = Instant::now();

        if self.cpu_sampler.is_none() {
            if let Some(settle) = self.settle_deadline {
                if now >= settle {
                    self.cpu_sampler = Some(CpuSampler::start());
                } else {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(settle));
                    return;
                }
            }
        }

        if let Some(deadline) = self.metrics_deadline {
            if now >= deadline {
                self.emit_metrics_report();
                self.metrics_emitted = true;
                if self.config.exit_after_metrics {
                    event_loop.exit();
                } else {
                    event_loop.set_control_flow(ControlFlow::Wait);
                }
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
        }
    }

    fn emit_metrics_report(&self) {
        let (idle_cpu_percent, cpu_sample_window_ms) = self
            .cpu_sampler
            .as_ref()
            .map(CpuSampler::sample_percent)
            .unwrap_or((0.0, 0));
        let memory = sample_memory();
        let native_window = self
            .backend
            .as_ref()
            .map(|b| b.inspect_native_state())
            .unwrap_or_default();
        let live_hit_test = self
            .backend
            .as_ref()
            .and_then(|b| b.probe_live_hit_test(&self.hit_mask));
        let settle_ms = match (self.window_ready_at, self.settle_deadline) {
            (Some(ready), Some(settle)) => settle.saturating_duration_since(ready).as_millis() as u64,
            _ => 0,
        };

        let report = Gate1MetricsReport {
            sprite_path: self.config.sprite_path.display().to_string(),
            alpha_threshold: self.config.alpha_threshold,
            alpha_stats: self.alpha_stats,
            hit_mask_rect_count: self.hit_mask_rect_count,
            startup_ms: self.startup_ms,
            settle_ms,
            cpu_sample_window_ms,
            idle_cpu_percent: (idle_cpu_percent * 1000.0).round() / 1000.0,
            memory: MemoryMetrics {
                working_set_mb: (memory.working_set_mb * 100.0).round() / 100.0,
                private_bytes_mb: (memory.private_bytes_mb * 100.0).round() / 100.0,
            },
            native_window,
            live_hit_test,
            budget_rss_under_40mb: memory.working_set_mb < 40.0,
            budget_idle_cpu_under_2pct: idle_cpu_percent < 2.0,
        };

        if let Ok(json) = serde_json::to_string_pretty(&report) {
            println!("{json}");
        }
    }
}

impl ApplicationHandler for PetWindowApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let initial_pos = self.resolve_initial_position(event_loop);
        self.window_origin = ScreenPoint {
            x: initial_pos.0,
            y: initial_pos.1,
        };

        let mut attrs = WindowAttributes::default()
            .with_title("MeaPet")
            .with_inner_size(PhysicalSize::new(self.frame.width, self.frame.height))
            .with_position(PhysicalPosition::new(initial_pos.0, initial_pos.1))
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_visible(false);

        // On Windows we drive per-pixel alpha via WS_EX_LAYERED + UpdateLayeredWindow rather than
        // DwmEnableBlurBehindWindow; on Linux we request an ARGB transparent visual from winit.
        #[cfg(not(target_os = "windows"))]
        {
            attrs = attrs.with_transparent(true);
        }

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_skip_taskbar(self.config.skip_taskbar);
        }

        let window = match event_loop.create_window(attrs) {
            Ok(w) => w,
            Err(err) => {
                self.fatal_error = Some(WindowError::EventLoop(err.to_string()));
                event_loop.exit();
                return;
            }
        };

        let attach_opts = BackendAttachOptions {
            initial_position: initial_pos,
            skip_taskbar: self.config.skip_taskbar,
            clip_visual_alpha: self.config.clip_visual_alpha,
        };

        let mut backend = match attach_backend(&window, self.hit_mask.clone(), attach_opts) {
            Ok(b) => b,
            Err(err) => {
                self.fatal_error = Some(err);
                event_loop.exit();
                return;
            }
        };

        if let Err(err) = backend.present(&self.frame, initial_pos) {
            self.fatal_error = Some(err);
            event_loop.exit();
            return;
        }

        // On Windows, Win32LayeredBackend::present reveals the window via ShowWindow(SW_SHOWNOACTIVATE)
        // after UpdateLayeredWindow so winit's set_visible cannot overwrite WS_EX_LAYERED.
        // On Wayland layer-shell, `meapet-layer-shell` owns the visible overlay surface directly,
        // so keeping the auxiliary winit window hidden avoids spawning a duplicate blank xdg_toplevel.
        #[cfg(not(target_os = "windows"))]
        if backend.backend_kind() != RenderBackendKind::LinuxWaylandLayer {
            window.set_visible(true);
        }

        // Release temporary uncompressed pixel buffers once presented for static sprites,
        // keeping resident memory footprint minimal while idle.
        self.frame.release_buffers();

        let ready_at = Instant::now();
        self.startup_ms = ready_at
            .saturating_duration_since(self.process_start)
            .as_millis() as u64;
        self.window_ready_at = Some(ready_at);

        let info = backend.inspect_native_state();
        eprintln!(
            "[pet-window] ready backend={} size={}x{} pos=({}, {}) hwnd=0x{:X} ex_style={} startup={}ms (Esc=quit, Space=toggle standby click-through)",
            info.backend,
            self.frame.width,
            self.frame.height,
            info.x,
            info.y,
            info.native_handle,
            info.ex_style_hex.as_deref().unwrap_or("n/a"),
            self.startup_ms
        );

        self.window = Some(window);
        self.backend = Some(backend);

        if let Some(total_ms) = self.config.metrics_after_ms {
            let settle_ms = (total_ms / 3).clamp(250, 1000).min(total_ms);
            let settle_at = ready_at + Duration::from_millis(settle_ms);
            let metrics_at = ready_at + Duration::from_millis(total_ms);
            self.settle_deadline = Some(settle_at);
            self.metrics_deadline = Some(metrics_at);
            event_loop.set_control_flow(ControlFlow::WaitUntil(settle_at));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::RedrawRequested => {
                if let Some(backend) = self.backend.as_mut() {
                    if let Err(err) = backend.redraw() {
                        eprintln!("[pet-window] redraw error: {err}");
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.last_client_cursor = ClientPoint {
                    x: position.x.round() as i32,
                    y: position.y.round() as i32,
                };
                self.has_cursor_moved = true;
                if self.interaction.is_left_active() {
                    let screen = self.current_screen_cursor();
                    let events = self.interaction.on_pointer_move(screen);
                    self.handle_pet_events(events, event_loop);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let ptr_button = match button {
                    MouseButton::Left => PointerButton::Left,
                    MouseButton::Right => PointerButton::Right,
                    MouseButton::Middle => PointerButton::Middle,
                    _ => return,
                };

                if let Some(win) = self.window.as_ref() {
                    if let Some(origin) = window_screen_origin(win) {
                        self.window_origin = origin;
                    }
                }
                let screen = self.current_screen_cursor();
                let client = self.resolve_button_client_cursor(screen);

                match state {
                    ElementState::Pressed => {
                        let is_opaque = self.hit_mask.is_opaque(client.x, client.y);
                        let zone = self.hit_mask.classify_zone(client.x, client.y);
                        let events = self.interaction.on_button_down(
                            ptr_button,
                            client,
                            screen,
                            self.window_origin,
                            is_opaque,
                            zone,
                        );
                        if ptr_button == PointerButton::Left && is_opaque {
                            if let Some(win) = self.window.as_ref() {
                                set_pointer_capture(win, true);
                            }
                        }
                        self.handle_pet_events(events, event_loop);
                    }
                    ElementState::Released => {
                        if ptr_button == PointerButton::Left {
                            if let Some(win) = self.window.as_ref() {
                                set_pointer_capture(win, false);
                            }
                        }
                        let events = self.interaction.on_button_up(
                            ptr_button,
                            client,
                            screen,
                            Instant::now(),
                        );
                        self.handle_pet_events(events, event_loop);
                    }
                }
            }
            WindowEvent::Focused(false) => {
                if self.interaction.is_left_active() {
                    if let Some(win) = self.window.as_ref() {
                        set_pointer_capture(win, false);
                    }
                    let events = self.interaction.on_capture_lost();
                    self.handle_pet_events(events, event_loop);
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        state: ElementState::Pressed,
                        repeat: false,
                        ..
                    },
                ..
            } => match logical_key {
                Key::Named(NamedKey::Escape) => {
                    eprintln!("[pet-window] Escape pressed; exiting");
                    event_loop.exit();
                }
                Key::Named(NamedKey::Space) => {
                    self.standby_click_through = !self.standby_click_through;
                    if let Some(backend) = self.backend.as_mut() {
                        let _ = backend.set_standby_click_through(self.standby_click_through);
                    }
                    eprintln!(
                        "[pet-window] standby_click_through={}",
                        self.standby_click_through
                    );
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.check_metrics_schedule(event_loop);
    }
}

/// Resolves the best client-space cursor position for a button event, ensuring clicks
/// arriving without a preceding `CursorMoved` event never fall back to a stale `(0, 0)`.
pub(crate) fn resolve_client_point(
    native_client: Option<ClientPoint>,
    last_moved_client: Option<ClientPoint>,
    screen: ScreenPoint,
    window_origin: ScreenPoint,
) -> ClientPoint {
    if let Some(pt) = native_client {
        return pt;
    }
    if let Some(pt) = last_moved_client {
        return pt;
    }
    ClientPoint {
        x: screen.x - window_origin.x,
        y: screen.y - window_origin.y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_client_point_prefers_native_then_moved_then_screen_delta() {
        let origin = ScreenPoint { x: 1000, y: 200 };
        let screen = ScreenPoint { x: 1150, y: 500 };

        // 1. Native button lParam wins even if CursorMoved never fired
        assert_eq!(
            resolve_client_point(Some(ClientPoint { x: 158, y: 313 }), None, screen, origin),
            ClientPoint { x: 158, y: 313 }
        );

        // 2. Falls back to last CursorMoved if native hook has no value
        assert_eq!(
            resolve_client_point(None, Some(ClientPoint { x: 42, y: 84 }), screen, origin),
            ClientPoint { x: 42, y: 84 }
        );

        // 3. Falls back to screen - window_origin if neither native nor CursorMoved fired
        assert_eq!(
            resolve_client_point(None, None, screen, origin),
            ClientPoint { x: 150, y: 300 }
        );
    }
}
