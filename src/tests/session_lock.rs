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

fn has_screen_transition(f: &mut Fixture) -> bool {
    let output = f.niri_output(1);
    let state = f.niri_state();
    state
        .backend
        .with_primary_renderer(|renderer| {
            [
                RenderTarget::Output,
                RenderTarget::Screencast,
                RenderTarget::ScreenCapture,
            ]
            .into_iter()
            .any(|target| {
                let ctx = RenderCtx {
                    renderer,
                    target,
                    xray: None,
                };
                state
                    .niri
                    .render_to_vec(ctx, &output, false)
                    .iter()
                    .any(|elem| matches!(elem, OutputRenderElements::Texture(_)))
            })
        })
        .unwrap()
}

#[test]
fn egl_screen_transition_does_not_render_while_locked() {
    let mut config = niri_config::Config::default();
    config.hotkey_overlay.skip_at_startup = true;
    let mut f = Fixture::with_config(config);
    f.niri_state().backend.headless().add_renderer().unwrap();
    f.add_output(1, (1280, 720));

    assert!(!has_screen_transition(&mut f));

    // Start a screen transition before locking.
    let state = f.niri_state();
    state
        .backend
        .with_primary_renderer(|renderer| {
            state.niri.do_screen_transition(renderer, Some(1000));
        })
        .unwrap();
    assert!(has_screen_transition(&mut f));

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
    let surface = client.state.create_surface();
    let viewport = client
        .state
        .viewporter
        .as_ref()
        .unwrap()
        .get_viewport(&surface, &qh, ());
    let spbm = client.state.spbm.clone().unwrap();
    let configure = Configure::default();
    let lock_surface = lock.get_lock_surface(&surface, &output, &qh, configure.clone());

    f.double_roundtrip(id);
    let (serial, width, height) = *configure.lock().unwrap();
    lock_surface.ack_configure(serial);
    let buffer = spbm.create_u32_rgba_buffer(0, 0, 0, u32::MAX, &qh, ());
    viewport.set_destination(width, height);
    surface.attach(Some(&buffer), 0, 0);
    surface.commit();
    f.double_roundtrip(id);

    assert!(locked.load(Ordering::Relaxed));
    assert!(!has_screen_transition(&mut f));

    // Starting a screen transition while locked must also be ignored.
    let state = f.niri_state();
    state
        .backend
        .with_primary_renderer(|renderer| {
            state.niri.do_screen_transition(renderer, Some(1000));
        })
        .unwrap();
    assert!(!has_screen_transition(&mut f));

    lock.unlock_and_destroy();
    f.double_roundtrip(id);
    assert!(!has_screen_transition(&mut f));
}
