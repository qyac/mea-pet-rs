#![cfg(all(feature = "cubism", target_os = "windows"))]

//! Real Win32 WGL offscreen FBO integration test for `meapet-live2d-sys`.
//!
//! Verifies end-to-end Cubism Native 5-r.5 FFI:
//! 1. `init` -> `gl_init` -> `load(<MEAPET_LIVE2D_MODEL_PATH>)`
//! 2. `canvas_pixels()` returns exact `(5000.0, 7000.0)`
//! 3. `resize`, `set_auto_blink`, `set_auto_breath`, `set_param`, `start_motion`, `update_and_draw`
//! 4. Transparent RGBA8 FBO readback confirms:
//!    - Transparent corners (`alpha == 0`)
//!    - Substantial opaque character pixels in center
//!    - Premultiplied alpha invariant (`r <= a && g <= a && b <= a`) across 100% of pixels
//!    - Parameter/motion change produces measurable pixel diff across frames

use std::ffi::{c_void, CString};
use std::path::Path;
use std::ptr;

use meapet_live2d_sys::{Live2dRuntime, MotionPriority};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC, HDC};
use windows_sys::Win32::Graphics::OpenGL::{
    glClear, glClearColor, glFinish, glGetError, glReadPixels, glViewport, wglCreateContext,
    wglDeleteContext, wglGetProcAddress, wglMakeCurrent, ChoosePixelFormat, SetPixelFormat,
    GL_COLOR_BUFFER_BIT, GL_DEPTH_BUFFER_BIT, GL_RGBA, GL_UNSIGNED_BYTE, HGLRC, PFD_DOUBLEBUFFER,
    PFD_DRAW_TO_WINDOW, PFD_MAIN_PLANE, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, UnregisterClassW, WNDCLASSW,
    WS_OVERLAPPEDWINDOW,
};

const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_LINEAR: i32 = 0x2601;

type GlGenFramebuffersFn = unsafe extern "system" fn(i32, *mut u32);
type GlDeleteFramebuffersFn = unsafe extern "system" fn(i32, *const u32);
type GlBindFramebufferFn = unsafe extern "system" fn(u32, u32);
type GlFramebufferTexture2dFn = unsafe extern "system" fn(u32, u32, u32, u32, i32);
type GlCheckFramebufferStatusFn = unsafe extern "system" fn(u32) -> u32;

extern "system" {
    fn glGenTextures(n: i32, textures: *mut u32);
    fn glDeleteTextures(n: i32, textures: *const u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glTexImage2D(
        target: u32,
        level: i32,
        internalformat: i32,
        width: i32,
        height: i32,
        border: i32,
        format: u32,
        ty: u32,
        pixels: *const c_void,
    );
    fn glTexParameteri(target: u32, pname: u32, param: i32);
}

unsafe extern "system" fn dummy_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn load_gl_proc(name: &str) -> *const c_void {
    let c = CString::new(name).unwrap();
    let p = unsafe { wglGetProcAddress(c.as_ptr().cast()) };
    let ptr = p.map(|f| f as *const c_void).unwrap_or(ptr::null());
    assert!(!ptr.is_null(), "wglGetProcAddress failed for {name}");
    ptr
}

struct OffscreenWglContext {
    class_name: Vec<u16>,
    hinstance: *mut c_void,
    hwnd: HWND,
    hdc: HDC,
    hglrc: HGLRC,
}

impl OffscreenWglContext {
    fn new(width: i32, height: i32) -> Self {
        let class_name: Vec<u16> = "MeapetLive2dTestWgl\0".encode_utf16().collect();
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(dummy_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        unsafe { RegisterClassW(&wc) };

        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                width,
                height,
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        assert!(!hwnd.is_null(), "CreateWindowExW failed");

        let hdc = unsafe { GetDC(hwnd) };
        assert!(!hdc.is_null(), "GetDC failed");

        let pfd = PIXELFORMATDESCRIPTOR {
            nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
            nVersion: 1,
            dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
            iPixelType: PFD_TYPE_RGBA,
            cColorBits: 32,
            cRedBits: 0,
            cRedShift: 0,
            cGreenBits: 0,
            cGreenShift: 0,
            cBlueBits: 0,
            cBlueShift: 0,
            cAlphaBits: 8,
            cAlphaShift: 0,
            cAccumBits: 0,
            cAccumRedBits: 0,
            cAccumGreenBits: 0,
            cAccumBlueBits: 0,
            cAccumAlphaBits: 0,
            cDepthBits: 24,
            cStencilBits: 8,
            cAuxBuffers: 0,
            iLayerType: PFD_MAIN_PLANE as u8,
            bReserved: 0,
            dwLayerMask: 0,
            dwVisibleMask: 0,
            dwDamageMask: 0,
        };
        let pf = unsafe { ChoosePixelFormat(hdc, &pfd) };
        assert!(pf != 0, "ChoosePixelFormat failed");
        let ok = unsafe { SetPixelFormat(hdc, pf, &pfd) };
        assert!(ok != 0, "SetPixelFormat failed");

        let hglrc = unsafe { wglCreateContext(hdc) };
        assert!(!hglrc.is_null(), "wglCreateContext failed");
        let made_current = unsafe { wglMakeCurrent(hdc, hglrc) };
        assert!(made_current != 0, "wglMakeCurrent failed");

        Self {
            class_name,
            hinstance,
            hwnd,
            hdc,
            hglrc,
        }
    }
}

impl Drop for OffscreenWglContext {
    fn drop(&mut self) {
        unsafe {
            wglMakeCurrent(ptr::null_mut(), ptr::null_mut());
            if !self.hglrc.is_null() {
                wglDeleteContext(self.hglrc);
            }
            if !self.hdc.is_null() {
                ReleaseDC(self.hwnd, self.hdc);
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            UnregisterClassW(self.class_name.as_ptr(), self.hinstance);
        }
    }
}

#[test]
fn offscreen_fbo_loads_mea_model_and_renders_valid_premultiplied_alpha() {
    let Ok(raw_model_path) = std::env::var("MEAPET_LIVE2D_MODEL_PATH") else {
        return;
    };
    let model_path = Path::new(&raw_model_path);
    assert!(
        model_path.exists(),
        "Expected local test model at {}",
        model_path.display()
    );

    const W: u32 = 500;
    const H: u32 = 700;
    let _gl_ctx = OffscreenWglContext::new(W as i32, H as i32);

    let gl_gen_framebuffers: GlGenFramebuffersFn =
        unsafe { std::mem::transmute(load_gl_proc("glGenFramebuffers")) };
    let gl_delete_framebuffers: GlDeleteFramebuffersFn =
        unsafe { std::mem::transmute(load_gl_proc("glDeleteFramebuffers")) };
    let gl_bind_framebuffer: GlBindFramebufferFn =
        unsafe { std::mem::transmute(load_gl_proc("glBindFramebuffer")) };
    let gl_framebuffer_texture_2d: GlFramebufferTexture2dFn =
        unsafe { std::mem::transmute(load_gl_proc("glFramebufferTexture2D")) };
    let gl_check_framebuffer_status: GlCheckFramebufferStatusFn =
        unsafe { std::mem::transmute(load_gl_proc("glCheckFramebufferStatus")) };

    let mut fbo = 0u32;
    let mut color_tex = 0u32;
    unsafe {
        glGenTextures(1, &mut color_tex);
        glBindTexture(GL_TEXTURE_2D, color_tex);
        glTexImage2D(
            GL_TEXTURE_2D,
            0,
            GL_RGBA as i32,
            W as i32,
            H as i32,
            0,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            ptr::null(),
        );
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);

        gl_gen_framebuffers(1, &mut fbo);
        gl_bind_framebuffer(GL_FRAMEBUFFER, fbo);
        gl_framebuffer_texture_2d(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, color_tex, 0);
        let status = gl_check_framebuffer_status(GL_FRAMEBUFFER);
        assert_eq!(status, GL_FRAMEBUFFER_COMPLETE, "FBO incomplete: 0x{status:x}");
    }

    let runtime = Live2dRuntime::init().expect("Live2dRuntime::init");
    runtime.gl_init().expect("Live2dRuntime::gl_init");

    // Verify nonexistent path returns a clean error rather than crashing.
    let bad = runtime.load_model(r"d:\mea-pet-rs\nonexistent\missing.model3.json");
    assert!(bad.is_err(), "missing model3.json must fail cleanly");

    {
        let mut model = runtime
            .load_model(model_path)
            .expect("load mea.model3.json");

        let (cw, ch) = model.canvas_pixels().expect("canvas_pixels");
        assert!(
            (cw - 5000.0).abs() < 0.5 && (ch - 7000.0).abs() < 0.5,
            "expected 5000x7000 canvas pixels, got ({cw}, {ch})"
        );

        model.resize(W, H).expect("resize");
        model.set_auto_blink(true).expect("set_auto_blink");
        model.set_auto_breath(true).expect("set_auto_breath");
        model
            .start_motion("Idle", Some(0), MotionPriority::Force)
            .expect("start_motion Idle");
        model
            .set_param("ParamAngleX", 20.0, 1.0)
            .expect("set_param ParamAngleX");
        model.set_dragging(0.4, 0.2).expect("set_dragging");

        // Render frame 1 into transparent RGBA8 FBO.
        let mut frame1 = vec![0u8; (W * H * 4) as usize];
        unsafe {
            gl_bind_framebuffer(GL_FRAMEBUFFER, fbo);
            glViewport(0, 0, W as i32, H as i32);
            glClearColor(0.0, 0.0, 0.0, 0.0);
            glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
        }
        model.update_and_draw(0.016).expect("update_and_draw frame1");
        unsafe {
            glFinish();
            glReadPixels(
                0,
                0,
                W as i32,
                H as i32,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                frame1.as_mut_ptr().cast(),
            );
            let gl_err = glGetError();
            assert_eq!(gl_err, 0, "OpenGL error after frame1: 0x{gl_err:x}");
        }

        // Verify corners are transparent (alpha == 0).
        let pixel_at = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
            let idx = ((y * W + x) * 4) as usize;
            [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
        };
        for (cx, cy) in [(0, 0), (W - 1, 0), (0, H - 1), (W - 1, H - 1)] {
            let px = pixel_at(&frame1, cx, cy);
            assert_eq!(
                px[3], 0,
                "expected transparent corner ({cx},{cy}), got RGBA={px:?}"
            );
        }

        // Verify opaque character content AND strict premultiplied alpha across all pixels.
        let mut opaque_count = 0usize;
        let mut center_opaque = 0usize;
        let mut pma_violations = 0usize;
        for y in 0..H {
            for x in 0..W {
                let [r, g, b, a] = pixel_at(&frame1, x, y);
                if r > a || g > a || b > a {
                    pma_violations += 1;
                }
                if a >= 200 {
                    opaque_count += 1;
                    if (W / 4..(3 * W) / 4).contains(&x) && (H / 4..(3 * H) / 4).contains(&y) {
                        center_opaque += 1;
                    }
                }
            }
        }
        assert_eq!(
            pma_violations, 0,
            "premultiplied alpha violation: {pma_violations} pixels had RGB > A"
        );
        assert!(
            opaque_count > 20_000,
            "expected substantial opaque character pixels, got only {opaque_count}"
        );
        assert!(
            center_opaque > 10_000,
            "expected opaque character in center region, got only {center_opaque}"
        );

        // Render frame 2 with distinct head angle & motion tick to verify animation updates pixels.
        model
            .set_param("ParamAngleX", -25.0, 1.0)
            .expect("set_param ParamAngleX -25");
        model.set_dragging(-0.6, -0.3).expect("set_dragging -0.6");

        let mut frame2 = vec![0u8; (W * H * 4) as usize];
        unsafe {
            gl_bind_framebuffer(GL_FRAMEBUFFER, fbo);
            glViewport(0, 0, W as i32, H as i32);
            glClearColor(0.0, 0.0, 0.0, 0.0);
            glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
        }
        model.update_and_draw(0.05).expect("update_and_draw frame2");
        unsafe {
            glFinish();
            glReadPixels(
                0,
                0,
                W as i32,
                H as i32,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                frame2.as_mut_ptr().cast(),
            );
        }

        let diff_pixels = frame1
            .chunks_exact(4)
            .zip(frame2.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            diff_pixels > 5_000,
            "expected parameter/motion update to change rendered pixels, got diff={diff_pixels}"
        );
        println!(
            "[meapet-live2d-sys] FBO self-test OK: canvas=({cw}x{ch}), fbo={W}x{H}, opaque={opaque_count}, center_opaque={center_opaque}, pma_violations={pma_violations}, frame_diff_pixels={diff_pixels}"
        );
    }

    drop(runtime);

    unsafe {
        gl_bind_framebuffer(GL_FRAMEBUFFER, 0);
        gl_delete_framebuffers(1, &fbo);
        glDeleteTextures(1, &color_tex);
    }
}
