//! Platform-adaptive transparent Ink-Sakura Night speech bubble (`ADR 0001` Decision 3):
//! - **Windows**: Native borderless `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`
//!   transparent floating window using premultiplied 32-bit DIB + `UpdateLayeredWindow` + Unicode GDI text.
//! - **Linux Wayland**: Offscreen premultiplied RGBA8 double-ring bubble surface anchored via
//!   `meapet-layer-shell` (`zwlr_layer_shell_v1`) compositor margins.
//! - **Headless / X11 fallback**: Pure state + premultiplied rasterizer with zero UI crash risk.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Mood accent RGB color matching `docs/design-system/REDESIGN.md` §3.1.
pub fn mood_border_rgb(mood: &str) -> (u8, u8, u8) {
    match mood.trim().to_ascii_lowercase().as_str() {
        "happy" | "excited" => (0xFF, 0xC4, 0x8F),    // Apricot #FFC48F
        "curious" => (0xB7, 0xA6, 0xFF),              // Wisteria #B7A6FF
        "surprised" => (0xFF, 0xD3, 0x7A),            // Warm Amber #FFD37A
        "annoyed" | "angry" => (0xFF, 0x8F, 0xA0),    // Crimson Rose #FF8FA0
        "sad" | "melancholy" | "teary" => (0x8F, 0xA8, 0xDE), // Mist Blue #8FA8DE
        _ => (0xFF, 0x9D, 0xBE),                      // Sakura Pink #FF9DBE
    }
}

/// Anchored pet window geometry in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PetAnchor {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Default for PetAnchor {
    fn default() -> Self {
        Self {
            x: 100,
            y: 100,
            width: 280,
            height: 480,
        }
    }
}

/// Computes floating bubble screen origin `(x, y)` anchored cleanly above the pet window.
pub fn compute_bubble_origin(anchor: PetAnchor, bubble_w: u32, bubble_h: u32) -> (i32, i32) {
    let center_x = anchor.x + (anchor.width as i32) / 2;
    let x = (center_x - (bubble_w as i32) / 2).max(12);
    let y = (anchor.y - (bubble_h as i32) - 8).max(12);
    (x, y)
}

/// Computes appropriate bubble dimensions for `text` (body-only, no titlebar, per `MASTER.md`).
pub fn measure_bubble_size(text: &str) -> (u32, u32) {
    let char_count = text.chars().count().max(1);
    let max_chars_per_line = 22usize;
    let explicit_lines: Vec<&str> = text.lines().collect();
    let mut wrapped_lines = 0usize;
    for line in &explicit_lines {
        let len = line.chars().count().max(1);
        wrapped_lines += len.div_ceil(max_chars_per_line);
    }
    let lines = wrapped_lines.clamp(1, 8);
    let width = if lines == 1 {
        ((char_count as u32) * 16 + 52).clamp(160, 380)
    } else {
        380
    };
    let height = (lines as u32) * 24 + 44; // includes 10px directional tail
    (width, height)
}

/// Rasterizes the Ink-Sakura Night double-ring rounded speech bubble background into a
/// premultiplied BGRA (or RGBA when `bgra = false`) pixel buffer (`width * height * 4`).
///
/// Guarantees strict premultiplied invariant (`rgb <= alpha`) for zero black/white fringe.
pub fn rasterize_bubble_chrome(
    width: u32,
    height: u32,
    mood: &str,
    bgra: bool,
) -> Vec<u8> {
    let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
    let (mr, mg, mb) = mood_border_rgb(mood);
    let tail_h = 10i32;
    let body_h = (height as i32 - tail_h).max(24);
    let w = width as i32;
    let radius = 18.0f32;
    let outer_ring_w = 2.5f32;
    let mood_ring_w = 2.0f32;
    let pad = 3i32;

    let left = pad as f32;
    let top = pad as f32;
    let right = (w - pad) as f32;
    let bottom = (body_h - pad) as f32;
    let tail_cx = (w as f32) * 0.5;

    for y in 0..(height as i32) {
        let fy = y as f32 + 0.5;
        for x in 0..w {
            let fx = x as f32 + 0.5;

            // Signed distance to rounded rectangle body
            let cx = fx.clamp(left + radius, right - radius);
            let cy = fy.clamp(top + radius, bottom - radius);
            let dx = fx - cx;
            let dy = fy - cy;
            let mut dist = (dx * dx + dy * dy).sqrt() - radius;

            // Union with directional bottom tail triangle
            if fy >= bottom - 2.0 && fy <= (height as f32) - 2.0 {
                let t = (fy - (bottom - 2.0)) / (tail_h as f32);
                let half_w = ((1.0 - t) * 9.0).max(0.0);
                let tail_dist = (fx - tail_cx).abs() - half_w;
                if tail_dist < dist {
                    dist = tail_dist;
                }
            }

            // Outer boundary = outer_ring_w outside rounded box
            let outer_edge = outer_ring_w;
            if dist > outer_edge + 1.0 {
                continue;
            }

            // Anti-aliased outer coverage
            let cov = (outer_edge + 0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.001 {
                continue;
            }

            let (r, g, b, a_f) = if dist > 0.0 {
                // Outer Ink Ring (#0B0713)
                (0x0B, 0x07, 0x13, 0.94 * cov)
            } else if dist > -mood_ring_w {
                // Inner Mood Border (#FF9DBE / mood tint)
                (mr, mg, mb, 0.98 * cov)
            } else {
                // Vertical gradient body (#2E2440 -> #1A1426)
                let gy = ((fy - top) / (bottom - top).max(1.0)).clamp(0.0, 1.0);
                let br = (0x2E as f32 + (0x1A as f32 - 0x2E as f32) * gy) as u8;
                let bg = (0x24 as f32 + (0x14 as f32 - 0x24 as f32) * gy) as u8;
                let bb = (0x40 as f32 + (0x26 as f32 - 0x40 as f32) * gy) as u8;
                (br, bg, bb, 0.94 * cov)
            };

            let a = (a_f * 255.0).round().clamp(0.0, 255.0) as u8;
            let pr = ((u16::from(r) * u16::from(a) + 127) / 255) as u8;
            let pg = ((u16::from(g) * u16::from(a) + 127) / 255) as u8;
            let pb = ((u16::from(b) * u16::from(a) + 127) / 255) as u8;

            let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
            if bgra {
                buf[idx] = pb;
                buf[idx + 1] = pg;
                buf[idx + 2] = pr;
                buf[idx + 3] = a;
            } else {
                buf[idx] = pr;
                buf[idx + 1] = pg;
                buf[idx + 2] = pb;
                buf[idx + 3] = a;
            }
        }
    }
    buf
}

#[derive(Clone, Debug)]
pub struct BubbleState {
    pub visible: bool,
    pub text: String,
    pub mood: String,
    pub anchor: PetAnchor,
    pub hide_at: Option<Instant>,
}

/// Platform-adaptive speech bubble controller.
pub struct SpeechBubbleHost {
    state: Arc<Mutex<BubbleState>>,
    #[cfg(target_os = "windows")]
    win32: Option<win32_bubble::Win32BubbleHandle>,
    #[cfg(target_os = "linux")]
    wayland: Option<Mutex<wayland_bubble::WaylandBubbleHandle>>,
}

impl SpeechBubbleHost {
    /// Creates a bubble controller (spawning the native transparent layered window on Windows
    /// or `meapet-layer-shell` Wayland overlay surface on Linux when `gui_enabled = true`).
    pub fn new(gui_enabled: bool) -> Self {
        let state = Arc::new(Mutex::new(BubbleState {
            visible: false,
            text: String::new(),
            mood: "neutral".to_string(),
            anchor: PetAnchor::default(),
            hide_at: None,
        }));

        #[cfg(target_os = "windows")]
        let win32 = if gui_enabled {
            win32_bubble::Win32BubbleHandle::spawn().ok()
        } else {
            None
        };
        #[cfg(target_os = "linux")]
        let wayland = if gui_enabled {
            wayland_bubble::WaylandBubbleHandle::init().ok().map(Mutex::new)
        } else {
            None
        };
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        let _ = gui_enabled;

        Self {
            state,
            #[cfg(target_os = "windows")]
            win32,
            #[cfg(target_os = "linux")]
            wayland,
        }
    }

    pub fn set_anchor(&self, anchor: PetAnchor) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.anchor = anchor;
        let visible = guard.visible;
        let text = guard.text.clone();
        let mood = guard.mood.clone();
        drop(guard);

        #[cfg(target_os = "windows")]
        if visible {
            if let Some(ref w) = self.win32 {
                w.show(text, mood, anchor, None);
            }
        }
        #[cfg(target_os = "linux")]
        if visible {
            if let Some(ref wl) = self.wayland {
                wl.lock().unwrap_or_else(|e| e.into_inner()).show(&text, &mood, anchor);
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        let _ = (visible, text, mood);
    }

    pub fn show(&self, text: impl Into<String>, mood: impl Into<String>, duration_ms: Option<u64>) {
        let text = text.into();
        let mood = mood.into();
        let hide_at = duration_ms
            .filter(|&ms| ms > 0)
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        let anchor = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.visible = true;
            guard.text = text.clone();
            guard.mood = mood.clone();
            guard.hide_at = hide_at;
            guard.anchor
        };

        #[cfg(target_os = "windows")]
        if let Some(ref w) = self.win32 {
            w.show(text, mood, anchor, duration_ms);
        }
        #[cfg(target_os = "linux")]
        if let Some(ref wl) = self.wayland {
            wl.lock().unwrap_or_else(|e| e.into_inner()).show(&text, &mood, anchor);
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        let _ = anchor;
    }

    pub fn hide(&self) {
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.visible = false;
            guard.hide_at = None;
        }
        #[cfg(target_os = "windows")]
        if let Some(ref w) = self.win32 {
            w.hide();
        }
        #[cfg(target_os = "linux")]
        if let Some(ref wl) = self.wayland {
            wl.lock().unwrap_or_else(|e| e.into_inner()).hide();
        }
    }

    pub fn snapshot(&self) -> BubbleState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[cfg(target_os = "windows")]
mod win32_bubble {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};

    use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
        SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, DT_LEFT, DT_NOPREFIX,
        DT_WORDBREAK, FW_NORMAL, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
        PostMessageW, PostQuitMessage, RegisterClassW, SetTimer, ShowWindow, TranslateMessage,
        UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, MSG, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA,
        WM_DESTROY, WM_LBUTTONDOWN, WM_TIMER, WM_USER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    use super::{compute_bubble_origin, measure_bubble_size, rasterize_bubble_chrome, PetAnchor};

    const WM_BUBBLE_CMD: u32 = WM_USER + 101;
    const HIDE_TIMER_ID: usize = 1;

    enum BubbleCmd {
        Show {
            text: String,
            mood: String,
            anchor: PetAnchor,
            duration_ms: Option<u64>,
        },
        Hide,
        Quit,
    }

    pub struct Win32BubbleHandle {
        hwnd: isize,
        tx: mpsc::Sender<BubbleCmd>,
        join: Option<JoinHandle<()>>,
    }

    impl Win32BubbleHandle {
        pub fn spawn() -> Result<Self, String> {
            let (tx, rx) = mpsc::channel::<BubbleCmd>();
            let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();

            let join = thread::Builder::new()
                .name("meapet-win32-bubble".to_string())
                .spawn(move || run_bubble_thread(rx, ready_tx))
                .map_err(|e| format!("spawn bubble thread failed: {e}"))?;

            let hwnd = ready_rx
                .recv()
                .map_err(|_| "bubble thread exited before init".to_string())??;

            Ok(Self {
                hwnd,
                tx,
                join: Some(join),
            })
        }

        pub fn show(
            &self,
            text: String,
            mood: String,
            anchor: PetAnchor,
            duration_ms: Option<u64>,
        ) {
            if self
                .tx
                .send(BubbleCmd::Show {
                    text,
                    mood,
                    anchor,
                    duration_ms,
                })
                .is_ok()
            {
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_BUBBLE_CMD, 0, 0);
                }
            }
        }

        pub fn hide(&self) {
            if self.tx.send(BubbleCmd::Hide).is_ok() {
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_BUBBLE_CMD, 0, 0);
                }
            }
        }
    }

    impl Drop for Win32BubbleHandle {
        fn drop(&mut self) {
            let _ = self.tx.send(BubbleCmd::Quit);
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_BUBBLE_CMD, 0, 0);
            }
            if let Some(jh) = self.join.take() {
                let _ = jh.join();
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    unsafe extern "system" fn bubble_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_LBUTTONDOWN => {
                KillTimer(hwnd, HIDE_TIMER_ID);
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            WM_TIMER if wparam == HIDE_TIMER_ID => {
                KillTimer(hwnd, HIDE_TIMER_ID);
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn run_bubble_thread(
        rx: mpsc::Receiver<BubbleCmd>,
        ready_tx: mpsc::Sender<Result<isize, String>>,
    ) {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(ptr::null());
            let class_name = to_wide("MeaPetSpeechBubbleClass");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(bubble_wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: ptr::null_mut(),
                hCursor: ptr::null_mut(),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name.as_ptr(),
                to_wide("MeaPet Bubble").as_ptr(),
                WS_POPUP,
                100,
                100,
                260,
                72,
                ptr::null_mut(),
                ptr::null_mut(),
                hinst,
                ptr::null(),
            );
            if hwnd.is_null() {
                let _ = ready_tx.send(Err("CreateWindowExW failed for speech bubble".to_string()));
                return;
            }
            let _ = ready_tx.send(Ok(hwnd as isize));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                if msg.message == WM_BUBBLE_CMD {
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            BubbleCmd::Show {
                                text,
                                mood,
                                anchor,
                                duration_ms,
                            } => {
                                render_layered_bubble(hwnd, &text, &mood, anchor);
                                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                                KillTimer(hwnd, HIDE_TIMER_ID);
                                if let Some(ms) = duration_ms.filter(|&d| d > 0) {
                                    SetTimer(hwnd, HIDE_TIMER_ID, ms.min(u32::MAX as u64) as u32, None);
                                }
                            }
                            BubbleCmd::Hide => {
                                KillTimer(hwnd, HIDE_TIMER_ID);
                                ShowWindow(hwnd, SW_HIDE);
                            }
                            BubbleCmd::Quit => {
                                DestroyWindow(hwnd);
                                return;
                            }
                        }
                    }
                    continue;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe fn render_layered_bubble(hwnd: HWND, text: &str, mood: &str, anchor: PetAnchor) {
        let (w, h) = measure_bubble_size(text);
        let (x, y) = compute_bubble_origin(anchor, w, h);
        let chrome = rasterize_bubble_chrome(w, h, mood, true);

        let mem_dc = CreateCompatibleDC(ptr::null_mut());
        if mem_dc.is_null() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed()],
        };
        let mut bits: *mut std::ffi::c_void = ptr::null_mut();
        let hbm = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        if hbm.is_null() || bits.is_null() {
            if !hbm.is_null() {
                DeleteObject(hbm);
            }
            DeleteDC(mem_dc);
            return;
        }

        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w as usize) * (h as usize) * 4);
        dst.copy_from_slice(&chrome);

        let old_bm = SelectObject(mem_dc, hbm);
        let font_face = to_wide("Microsoft YaHei UI");
        let hfont = CreateFontW(
            -16,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            1,
            0,
            0,
            4,
            0,
            font_face.as_ptr(),
        );
        let old_font = if !hfont.is_null() {
            SelectObject(mem_dc, hfont)
        } else {
            ptr::null_mut()
        };

        SetBkMode(mem_dc, TRANSPARENT as i32);
        // #FAF6FB in COLORREF (0x00BBGGRR)
        SetTextColor(mem_dc, 0x00FB_F6FA as COLORREF);

        let mut text_rect = RECT {
            left: 16,
            top: 12,
            right: (w as i32) - 16,
            bottom: (h as i32) - 18,
        };
        let wide_text = to_wide(text);
        DrawTextW(
            mem_dc,
            wide_text.as_ptr(),
            (wide_text.len() - 1) as i32,
            &mut text_rect,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
        );

        // Fix GDI text alpha channel (GDI sets alpha=0 on drawn glyphs; lift alpha while keeping premul invariant)
        for px in dst.chunks_exact_mut(4) {
            let max_rgb = px[0].max(px[1]).max(px[2]);
            if px[3] < max_rgb {
                px[3] = 250;
            }
        }

        let pt_dst = POINT { x, y };
        let sz = SIZE {
            cx: w as i32,
            cy: h as i32,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        UpdateLayeredWindow(
            hwnd,
            ptr::null_mut(),
            &pt_dst,
            &sz,
            mem_dc,
            &pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );

        if !old_font.is_null() {
            SelectObject(mem_dc, old_font);
        }
        if !hfont.is_null() {
            DeleteObject(hfont);
        }
        SelectObject(mem_dc, old_bm);
        DeleteObject(hbm);
        DeleteDC(mem_dc);
    }
}

#[cfg(target_os = "linux")]
mod wayland_bubble {
    use meapet_layer_shell::{LayerShell, LayerSurfaceHandle};

    use super::{compute_bubble_origin, measure_bubble_size, rasterize_bubble_chrome, PetAnchor};

    pub struct WaylandBubbleHandle {
        surface: Option<LayerSurfaceHandle>,
    }

    impl WaylandBubbleHandle {
        pub fn init() -> Result<Self, String> {
            if std::env::var_os("WAYLAND_DISPLAY").is_none() {
                return Err("WAYLAND_DISPLAY not set".to_string());
            }
            LayerShell::init().map_err(|e| e.to_string())?;
            Ok(Self { surface: None })
        }

        pub fn show(&mut self, text: &str, mood: &str, anchor: PetAnchor) {
            let (w, h) = measure_bubble_size(text);
            let (x, y) = compute_bubble_origin(anchor, w, h);
            let rgba = rasterize_bubble_chrome(w, h, mood, false);
            if let Some(old) = self.surface.take() {
                let _ = LayerShell::destroy_surface(old);
            }
            if let Ok(handle) = LayerShell::create_surface(w, h, x, y) {
                let _ = LayerShell::set_click_through(handle, true);
                let _ = LayerShell::update_pixels(handle, &rgba, w, h);
                self.surface = Some(handle);
            }
        }

        pub fn hide(&mut self) {
            if let Some(old) = self.surface.take() {
                let _ = LayerShell::destroy_surface(old);
            }
        }
    }

    impl Drop for WaylandBubbleHandle {
        fn drop(&mut self) {
            self.hide();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_rasterizer_preserves_premultiplied_alpha_invariant_with_zero_fringe() {
        let (w, h) = measure_bubble_size("你好呀，主人！今天也要开心哦～");
        let buf = rasterize_bubble_chrome(w, h, "happy", true);
        assert_eq!(buf.len(), (w as usize) * (h as usize) * 4);
        let mut opaque_pixels = 0usize;
        for px in buf.chunks_exact(4) {
            let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
            assert!(r <= a && g <= a && b <= a, "premul violation: ({r},{g},{b},{a})");
            if a > 200 {
                opaque_pixels += 1;
            }
        }
        assert!(opaque_pixels > 1000);
    }

    #[test]
    fn bubble_anchor_positions_cleanly_above_pet_window() {
        let anchor = PetAnchor {
            x: 800,
            y: 400,
            width: 240,
            height: 480,
        };
        let (x, y) = compute_bubble_origin(anchor, 300, 80);
        assert_eq!(x, 770);
        assert_eq!(y, 312);
    }
}
