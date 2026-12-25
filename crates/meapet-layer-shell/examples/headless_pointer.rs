//! Gives scripts/wayland-smoke.sh a pointer-capable seat on headless Sway.
//! Only runs in the isolated compositor created by the smoke test.
#[cfg(target_os = "linux")]
fn main() {
    use wayland_client::{
        delegate_noop,
        globals::{registry_queue_init, GlobalListContents},
        protocol::wl_registry,
        Connection, Dispatch, QueueHandle,
    };
    use wayland_protocols_wlr::virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    };
    struct Seat;
    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Seat {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    delegate_noop!(Seat: ignore ZwlrVirtualPointerManagerV1);
    delegate_noop!(Seat: ignore ZwlrVirtualPointerV1);

    assert_eq!(std::env::var("WLR_BACKENDS").as_deref(), Ok("headless"));
    let runtime = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
    assert!(runtime.join("meapet-private-test").is_file());
    assert!(std::env::var_os("WAYLAND_SOCKET").is_none());
    let display = std::env::var("WAYLAND_DISPLAY").unwrap();
    assert!(display.starts_with("wayland-") && display[8..].parse::<u32>().is_ok());
    let connection = Connection::connect_to_env().unwrap();
    let (globals, mut queue) = registry_queue_init::<Seat>(&connection).unwrap();
    let qh = queue.handle();
    let manager: ZwlrVirtualPointerManagerV1 = globals.bind(&qh, 1..=2, ()).unwrap();
    let device = manager.create_virtual_pointer(None, &qh, ());
    queue.roundtrip(&mut Seat).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(150));
    use wayland_client::protocol::wl_pointer::ButtonState::{Pressed, Released};
    // Sway cursor warps do not send motion during a grab. Drive the input device instead.
    let mut time = 0;
    let mut frame = |action: &dyn Fn(u32)| {
        time += 85;
        action(time);
        device.frame();
        queue.roundtrip(&mut Seat).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(85));
    };
    frame(&|t| device.motion_absolute(t, 122, 122, 1280, 800));
    frame(&|t| device.button(t, 0x111, Pressed));
    frame(&|t| device.button(t, 0x111, Released));
    frame(&|t| device.motion_absolute(t, 152, 152, 1280, 800));
    frame(&|t| device.button(t, 0x110, Pressed));
    frame(&|t| device.motion_absolute(t, 212, 202, 1280, 800));
    frame(&|t| device.button(t, 0x110, Released));
    frame(&|t| device.button(t, 0x111, Pressed));
    frame(&|t| device.button(t, 0x111, Released));
}

#[cfg(not(target_os = "linux"))]
fn main() {}
