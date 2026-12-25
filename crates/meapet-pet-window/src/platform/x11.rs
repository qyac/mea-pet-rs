//! Linux X11 transparent input-region backend using the X Shape Extension (`ShapeInput`).
//!
//! Uses runtime `dlopen` (`libX11.so.6` + `libXext.so.6`) so Linux builds do not require
//! `libxext-dev` headers at compile time while enforcing true per-pixel click-through
//! via `XShapeCombineRectangles(display, window, ShapeInput, 0, 0, rects, n, ShapeSet, YXBanded)`.

#![cfg(target_os = "linux")]

use std::ffi::CString;
use std::os::raw::{c_int, c_short, c_uint, c_ulong, c_ushort, c_void};
use std::ptr;

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use winit::dpi::PhysicalPosition;
use winit::window::Window;

use crate::hit_mask::{AlphaHitMask, HitRect};
use crate::image_surface::PremultipliedFrame;
use crate::platform::BackendAttachOptions;
use crate::renderer::{
    HitTestProbeReport, NativeWindowInfo, PetRenderer, RenderBackendKind, WindowError,
};

const SHAPE_SET: c_int = 0;
const SHAPE_INPUT: c_int = 2;
const YX_BANDED: c_int = 3;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct XRectangle {
    x: c_short,
    y: c_short,
    width: c_ushort,
    height: c_ushort,
}

type XShapeCombineRectanglesFn = unsafe extern "C" fn(
    display: *mut c_void,
    dest: c_ulong,
    dest_kind: c_int,
    x_off: c_int,
    y_off: c_int,
    rectangles: *const XRectangle,
    n_rects: c_int,
    op: c_int,
    ordering: c_int,
);
type XFlushFn = unsafe extern "C" fn(display: *mut c_void) -> c_int;

struct X11ShapeApi {
    _lib_x11: *mut c_void,
    _lib_xext: *mut c_void,
    combine_rectangles: XShapeCombineRectanglesFn,
    flush: XFlushFn,
}

impl X11ShapeApi {
    fn load() -> Result<Self, WindowError> {
        unsafe {
            let x11_name = CString::new("libX11.so.6").unwrap();
            let xext_name = CString::new("libXext.so.6").unwrap();
            let lib_x11 = libc::dlopen(x11_name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if lib_x11.is_null() {
                return Err(WindowError::Platform(
                    "failed to dlopen libX11.so.6".to_string(),
                ));
            }
            let lib_xext = libc::dlopen(xext_name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if lib_xext.is_null() {
                libc::dlclose(lib_x11);
                return Err(WindowError::Platform(
                    "failed to dlopen libXext.so.6".to_string(),
                ));
            }

            let sym_combine = CString::new("XShapeCombineRectangles").unwrap();
            let sym_flush = CString::new("XFlush").unwrap();
            let p_combine = libc::dlsym(lib_xext, sym_combine.as_ptr());
            let p_flush = libc::dlsym(lib_x11, sym_flush.as_ptr());
            if p_combine.is_null() || p_flush.is_null() {
                libc::dlclose(lib_xext);
                libc::dlclose(lib_x11);
                return Err(WindowError::Platform(
                    "XShapeCombineRectangles or XFlush missing".to_string(),
                ));
            }

            Ok(Self {
                _lib_x11: lib_x11,
                _lib_xext: lib_xext,
                combine_rectangles: std::mem::transmute(p_combine),
                flush: std::mem::transmute(p_flush),
            })
        }
    }
}

impl Drop for X11ShapeApi {
    fn drop(&mut self) {
        unsafe {
            if !self._lib_xext.is_null() {
                libc::dlclose(self._lib_xext);
            }
            if !self._lib_x11.is_null() {
                libc::dlclose(self._lib_x11);
            }
        }
    }
}

/// X11 transparent click-through backend driven by `XShapeCombineRectangles(ShapeInput)`.
pub struct X11ShapeBackend {
    display: *mut c_void,
    xwindow: c_ulong,
    api: X11ShapeApi,
    mask: AlphaHitMask,
    standby_click_through: bool,
    position: (i32, i32),
    size: (u32, u32),
}

impl X11ShapeBackend {
    pub fn attach(
        window: &Window,
        initial_mask: AlphaHitMask,
        options: BackendAttachOptions,
    ) -> Result<Self, WindowError> {
        let display_handle = window
            .display_handle()
            .map_err(|e| WindowError::Platform(format!("failed to get X11 display handle: {e}")))?;
        let window_handle = window
            .window_handle()
            .map_err(|e| WindowError::Platform(format!("failed to get X11 window handle: {e}")))?;

        let display = match display_handle.as_raw() {
            RawDisplayHandle::Xlib(h) => h.display.map(|p| p.as_ptr()).unwrap_or(ptr::null_mut()),
            other => {
                return Err(WindowError::Platform(format!(
                    "X11ShapeBackend requires Xlib display handle, got {other:?}"
                )))
            }
        };
        let xwindow = match window_handle.as_raw() {
            RawWindowHandle::Xlib(h) => h.window as c_ulong,
            RawWindowHandle::Xcb(h) => h.window.get() as c_ulong,
            other => {
                return Err(WindowError::Platform(format!(
                    "X11ShapeBackend requires X11 window handle, got {other:?}"
                )))
            }
        };
        if display.is_null() || xwindow == 0 {
            return Err(WindowError::Platform(
                "null X11 display or zero window id".to_string(),
            ));
        }

        window.set_outer_position(PhysicalPosition::new(
            options.initial_position.0,
            options.initial_position.1,
        ));

        let api = X11ShapeApi::load()?;
        let size = (initial_mask.width(), initial_mask.height());
        let mut backend = Self {
            display,
            xwindow,
            api,
            mask: initial_mask,
            standby_click_through: false,
            position: options.initial_position,
            size,
        };
        backend.apply_input_shape();
        Ok(backend)
    }

    fn apply_input_shape(&self) {
        if self.standby_click_through {
            unsafe {
                (self.api.combine_rectangles)(
                    self.display,
                    self.xwindow,
                    SHAPE_INPUT,
                    0,
                    0,
                    ptr::null(),
                    0,
                    SHAPE_SET,
                    YX_BANDED,
                );
                (self.api.flush)(self.display);
            }
            return;
        }

        let xrects: Vec<XRectangle> = self
            .mask
            .to_rects()
            .into_iter()
            .map(to_xrectangle)
            .collect();
        unsafe {
            (self.api.combine_rectangles)(
                self.display,
                self.xwindow,
                SHAPE_INPUT,
                0,
                0,
                if xrects.is_empty() {
                    ptr::null()
                } else {
                    xrects.as_ptr()
                },
                xrects.len() as c_int,
                SHAPE_SET,
                YX_BANDED,
            );
            (self.api.flush)(self.display);
        }
    }
}

fn to_xrectangle(r: HitRect) -> XRectangle {
    XRectangle {
        x: r.x.clamp(i16::MIN as i32, i16::MAX as i32) as c_short,
        y: r.y.clamp(i16::MIN as i32, i16::MAX as i32) as c_short,
        width: r.width.min(u16::MAX as u32) as c_ushort,
        height: r.height.min(u16::MAX as u32) as c_ushort,
    }
}

impl PetRenderer for X11ShapeBackend {
    fn backend_kind(&self) -> RenderBackendKind {
        RenderBackendKind::LinuxX11Shape
    }

    fn present(
        &mut self,
        frame: &PremultipliedFrame,
        position: (i32, i32),
    ) -> Result<(), WindowError> {
        self.position = position;
        self.size = (frame.width, frame.height);
        self.apply_input_shape();
        Ok(())
    }

    fn set_position(&mut self, x: i32, y: i32) -> Result<(), WindowError> {
        self.position = (x, y);
        Ok(())
    }

    fn update_hit_mask(&mut self, mask: AlphaHitMask) -> Result<(), WindowError> {
        self.mask = mask;
        self.apply_input_shape();
        Ok(())
    }

    fn set_standby_click_through(&mut self, enabled: bool) -> Result<(), WindowError> {
        self.standby_click_through = enabled;
        self.apply_input_shape();
        Ok(())
    }

    fn inspect_native_state(&self) -> NativeWindowInfo {
        NativeWindowInfo {
            backend: "linux_x11_shape".to_string(),
            native_handle: self.xwindow as u64,
            x: self.position.0,
            y: self.position.1,
            width: self.size.0,
            height: self.size.1,
            ..NativeWindowInfo::default()
        }
    }

    fn probe_live_hit_test(&self, _mask: &AlphaHitMask) -> Option<HitTestProbeReport> {
        None
    }
}
