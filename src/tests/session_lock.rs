use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use smithay::reexports::wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle};

use super::client::State;
use super::Fixture;
use crate::niri::OutputRenderElements;
use crate::render_helpers::{RenderCtx, RenderTarget};

wayland_client::delegate_noop!(State: ignore ExtSessionLockManagerV1);

type Configure = Arc<Mutex<(u32, i32, i32)>>;

impl Dispatch<ExtSessionLockSurfaceV1, Configure> for State {
    fn event(
        _: &mut Self,
        _: &ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        data: &Configure,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        else {
            unreachable!()
        };
        *data.lock().unwrap() = (serial, width as i32, height as i32);
    }
}

impl Dispatch<ExtSessionLockV1, Arc<AtomicBool>> for State {
    fn event(
        _: &mut Self,
        _: &ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        data: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        data.store(
            matches!(event, ext_session_lock_v1::Event::Locked),
            Ordering::Relaxed,
        );
    }
}

fn has_rendered_lock_surface(f: &mut Fixture) -> bool {
    let output = f.niri_output(1);
    let state = f.niri_state();
    state
        .backend
        .with_primary_renderer(|renderer| {
            let ctx = RenderCtx {
                renderer,
                target: RenderTarget::Output,
                xray: None,
            };
            state
                .niri
                .render_to_vec(ctx, &output, false)
                .iter()
                .any(|elem| matches!(elem, OutputRenderElements::Wayland(_)))
        })
        .unwrap()
}

#[test]
fn egl_destroyed_lock_surface_stops_rendering() {
    let mut f = Fixture::new();
    f.niri_state().backend.headless().add_renderer().unwrap();
    f.add_output(1, (1280, 720));

    let id = f.add_client();
    f.double_roundtrip(id);

    let client = f.client(id);
    let output = client.output("headless-1");
    let qh = client.qh.clone();
    let name = client
        .state
        .globals
        .iter()
        .find(|g| g.interface == ExtSessionLockManagerV1::interface().name)
        .unwrap()
        .name;
    let registry = client.display.get_registry(&qh, ());
    let manager = registry.bind::<ExtSessionLockManagerV1, _, _>(name, 1, &qh, ());

    let locked = Arc::new(AtomicBool::new(false));
    let lock = manager.lock(&qh, locked.clone());
    let spbm = client.state.spbm.clone().unwrap();

    // Case 1: destroy ext_session_lock_surface_v1 while keeping wl_surface alive.
    let surface1 = client.state.create_surface();
    let viewport1 = client
        .state
        .viewporter
        .as_ref()
        .unwrap()
        .get_viewport(&surface1, &qh, ());
    let configure1 = Configure::default();
    let lock_surface1 = lock.get_lock_surface(&surface1, &output, &qh, configure1.clone());

    f.double_roundtrip(id);
    let (serial, width, height) = *configure1.lock().unwrap();
    lock_surface1.ack_configure(serial);
    let buffer1 = spbm.create_u32_rgba_buffer(u32::MAX, 0, 0, u32::MAX, &qh, ());
    viewport1.set_destination(width, height);
    surface1.attach(Some(&buffer1), 0, 0);
    surface1.commit();
    f.double_roundtrip(id);

    assert!(locked.load(Ordering::Relaxed));
    assert!(has_rendered_lock_surface(&mut f));
    assert!(f.niri().lock_surface_focus().is_some());

    lock_surface1.destroy();
    f.double_roundtrip(id);
    assert!(!has_rendered_lock_surface(&mut f));
    assert!(f.niri().lock_surface_focus().is_none());

    // Case 2: recreate lock surface on the output, then destroy wl_surface directly.
    let client = f.client(id);
    let surface2 = client.state.create_surface();
    let viewport2 = client
        .state
        .viewporter
        .as_ref()
        .unwrap()
        .get_viewport(&surface2, &qh, ());
    let configure2 = Configure::default();
    let lock_surface2 = lock.get_lock_surface(&surface2, &output, &qh, configure2.clone());

    f.double_roundtrip(id);
    let (serial, width, height) = *configure2.lock().unwrap();
    lock_surface2.ack_configure(serial);
    let buffer2 = spbm.create_u32_rgba_buffer(0, u32::MAX, 0, u32::MAX, &qh, ());
    viewport2.set_destination(width, height);
    surface2.attach(Some(&buffer2), 0, 0);
    surface2.commit();
    f.double_roundtrip(id);

    assert!(has_rendered_lock_surface(&mut f));

    surface2.destroy();
    f.double_roundtrip(id);
    assert!(!has_rendered_lock_surface(&mut f));
    assert!(f.niri().lock_surface_focus().is_none());

    lock_surface2.destroy();
    surface1.destroy();
    lock.unlock_and_destroy();
    f.double_roundtrip(id);
}
