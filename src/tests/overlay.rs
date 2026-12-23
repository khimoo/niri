use niri_config::recent_windows::{MruDirection, MruScope};
use niri_config::{Action, Config, WorkspaceReference};
use niri_ipc::state::{EventStreamState, EventStreamStatePart as _};
use niri_ipc::{ColumnDisplay, Event};
use smithay::backend::input::InputTime;
use smithay::reexports::wayland_protocols::xdg::shell::client::xdg_toplevel;
use smithay::utils::{Logical, Point};
use wayland_client::protocol::{wl_pointer, wl_surface};

use super::client::ClientId;
use super::Fixture;
use crate::niri::KeyboardFocus;
use crate::utils::with_toplevel_role;
use crate::window::mapped::MappedId;

const CONFIG: &str = r#"
    animations { off; }
    recent-windows {
        debounce-ms 0
    }
    workspace "explicit" {
        open-on-output "headless-1"
    }
    workspace "other" {
        open-on-output "headless-2"
    }
    window-rule {
        on-xdg-activate "focus"
    }
    window-rule {
        match app-id="^explicit-"
        open-on-workspace "explicit"
    }
    window-rule {
        match app-id="^missing-"
        open-on-workspace "missing"
    }
    window-rule {
        match app-id="^overlay-hub$"
        open-on-output "headless-2"
    }
"#;

fn setup() -> (Fixture, ClientId) {
    let mut fixture = Fixture::with_config(Config::parse_mem(CONFIG).unwrap());
    fixture.add_output(1, (800, 600));
    fixture.add_output(2, (800, 600));
    let client = fixture.add_client();
    (fixture, client)
}

fn act(fixture: &mut Fixture, action: Action) {
    let state = fixture.niri_state();
    state.do_action(action, false, InputTime::now());
    state.refresh_and_flush_clients();
    fixture.niri_complete_animations();
}

fn map(fixture: &mut Fixture, client: ClientId, app_id: &str) -> wl_surface::WlSurface {
    map_with_parent(fixture, client, app_id, None)
}

/// Maps a window in the overlay and leaves the overlay as open or closed as it was.
fn map_overlay(fixture: &mut Fixture, client: ClientId, app_id: &str) -> wl_surface::WlSurface {
    let was_open = fixture.niri().layout.is_overlay_open();
    act(fixture, Action::OpenOverlay);
    let surface = map(fixture, client, app_id);
    if !was_open {
        act(fixture, Action::CloseOverlay);
    }
    surface
}

fn map_with_parent(
    fixture: &mut Fixture,
    client: ClientId,
    app_id: &str,
    parent: Option<&wl_surface::WlSurface>,
) -> wl_surface::WlSurface {
    let parent = parent.map(|parent| fixture.client(client).window(parent).xdg_toplevel.clone());
    let window = fixture.client(client).create_window();
    let surface = window.surface.clone();
    window.set_parent(parent.as_ref());
    window.xdg_toplevel.set_app_id(app_id.to_owned());
    window.commit();
    fixture.double_roundtrip(client);
    let window = fixture.client(client).window(&surface);
    window.attach_new_buffer();
    window.set_size(280, 400);
    window.ack_last_and_commit();
    fixture.double_roundtrip(client);
    fixture.niri_complete_animations();
    surface
}

fn focused_app(fixture: &mut Fixture) -> Option<String> {
    let niri = fixture.niri();
    let mapped = niri.layout.focus()?;
    assert!(matches!(&niri.keyboard_focus,
        KeyboardFocus::Layout { surface: Some(surface) }
        if surface == mapped.toplevel().wl_surface()
    ));
    with_toplevel_role(mapped.toplevel(), |role| role.app_id.clone())
}

fn window_id(fixture: &mut Fixture, app_id: &str) -> MappedId {
    fixture
        .niri()
        .layout
        .windows()
        .find_map(|(_, mapped)| {
            with_toplevel_role(mapped.toplevel(), |role| {
                (role.app_id.as_deref() == Some(app_id)).then(|| mapped.id())
            })
        })
        .unwrap()
}

fn assert_overlay_window(fixture: &mut Fixture, app_id: &str, in_overlay: bool) {
    let id = window_id(fixture, app_id);
    let niri = fixture.niri();
    let window = niri.find_window_by_id(id).unwrap();
    assert_eq!(niri.layout.is_overlay_window(&window), in_overlay);
    niri.layout.with_windows(|mapped, _, ws_id, _| {
        if mapped.id() == id {
            assert_eq!(ws_id.is_none(), in_overlay);
        }
    });
}

#[test]
fn window_without_parent_opens_in_visible_layer() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "while-closed");
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_overlay_window(&mut fixture, "while-closed", false);

    act(&mut fixture, Action::OpenOverlay);
    map(&mut fixture, client, "while-open");
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("while-open"));
    assert_overlay_window(&mut fixture, "while-open", true);
}

#[test]
fn child_of_overlay_window_mapped_while_closed_preserves_focus() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "normal");
    let parent = map_overlay(&mut fixture, client, "overlay-hub");
    let output = fixture.niri().layout.active_output().unwrap().clone();

    map_with_parent(&mut fixture, client, "child", Some(&parent));
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(fixture.niri().layout.active_output(), Some(&output));
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal"));
    assert_overlay_window(&mut fixture, "child", true);
}

#[test]
fn child_of_normal_window_closes_overlay() {
    let (mut fixture, client) = setup();
    let parent = map(&mut fixture, client, "normal");
    act(&mut fixture, Action::OpenOverlay);

    map_with_parent(&mut fixture, client, "child", Some(&parent));
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("child"));
    assert_overlay_window(&mut fixture, "child", false);
}

#[test]
fn unresolvable_placement_falls_back_to_visible_layer() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "explicit-one");
    let unmapped = fixture.client(client).create_window().surface.clone();
    act(&mut fixture, Action::OpenOverlay);

    map(&mut fixture, client, "missing-one");
    map_with_parent(&mut fixture, client, "orphan", Some(&unmapped));
    assert!(fixture.niri().layout.is_overlay_open());
    assert_overlay_window(&mut fixture, "missing-one", true);
    assert_overlay_window(&mut fixture, "orphan", true);
}

#[test]
fn actions_toggle_every_monitor_and_restore_normal_focus() {
    let (mut fixture, client) = setup();
    fixture.niri_focus_output(2);
    map(&mut fixture, client, "normal-secondary");
    fixture.niri_focus_output(1);
    map(&mut fixture, client, "normal-primary");
    map_overlay(&mut fixture, client, "overlay-local");
    map_overlay(&mut fixture, client, "overlay-hub");
    let outputs = [fixture.niri_output(1), fixture.niri_output(2)];

    for action in [Action::ToggleOverlay, Action::OpenOverlay] {
        act(&mut fixture, action);
        assert_eq!(fixture.niri().layout.active_output(), Some(&outputs[0]));
        assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-local"));

        for output in &outputs {
            let origin = fixture
                .niri()
                .global_space
                .output_geometry(output)
                .unwrap()
                .loc
                .to_f64();
            assert!(
                fixture
                    .niri()
                    .contents_under(origin + Point::from((799., 599.)))
                    .overlay_backdrop
            );
        }

        act(&mut fixture, Action::CloseOverlay);
        assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-primary"));
        for output in &outputs {
            let origin = fixture
                .niri()
                .global_space
                .output_geometry(output)
                .unwrap()
                .loc
                .to_f64();
            assert!(
                !fixture
                    .niri()
                    .contents_under(origin + Point::from((799., 599.)))
                    .overlay_backdrop
            );
        }
    }
}

#[test]
fn active_overlay_window_is_activated_on_each_open() {
    let (mut fixture, client) = setup();
    let window = map_overlay(&mut fixture, client, "overlay-local");
    fixture.double_roundtrip(client);
    let _ = fixture.client(client).window(&window).recent_configures();

    for (action, activated) in [
        (Action::OpenOverlay, true),
        (Action::CloseOverlay, false),
        (Action::OpenOverlay, true),
    ] {
        act(&mut fixture, action);
        fixture.double_roundtrip(client);
        let configure = fixture
            .client(client)
            .window(&window)
            .recent_configures()
            .last()
            .expect("overlay visibility change should send a configure");
        assert_eq!(
            configure.states.contains(&xdg_toplevel::State::Activated),
            activated
        );
    }
}

#[test]
fn ipc_window_overlay_membership_tracks_toggles() {
    let (mut fixture, client) = setup();
    let (_, events) = fixture
        .niri()
        .ipc_server
        .as_ref()
        .unwrap()
        .subscribe_for_test();
    let expect_window = |app_id: &str, is_in_overlay| {
        let window = std::iter::from_fn(|| events.try_recv().ok())
            .find_map(|event| match event {
                Event::WindowOpenedOrChanged { window }
                    if window.app_id.as_deref() == Some(app_id) =>
                {
                    Some(window)
                }
                _ => None,
            })
            .expect("IPC should send a window change");
        assert_eq!(window.is_in_overlay, is_in_overlay);
        window.id
    };

    map_overlay(&mut fixture, client, "overlay-local");
    expect_window("overlay-local", true);
    map(&mut fixture, client, "normal");
    let id = expect_window("normal", false);

    act(&mut fixture, Action::ToggleWindowOverlay(true));
    assert_eq!(expect_window("normal", true), id);

    act(&mut fixture, Action::OpenOverlay);
    act(&mut fixture, Action::ToggleWindowOverlay(true));
    assert_eq!(expect_window("normal", false), id);
}

#[test]
fn ipc_overlay_events_track_implicit_close_and_initial_state() {
    let (mut fixture, client) = setup();
    map_overlay(&mut fixture, client, "overlay-hub");
    act(&mut fixture, Action::OpenOverlay);

    let (initial, events) = fixture
        .niri()
        .ipc_server
        .as_ref()
        .unwrap()
        .subscribe_for_test();
    let mut replica = EventStreamState::default();
    for event in initial {
        assert!(replica.apply(event).is_none());
    }
    assert!(replica.overlay.is_open);

    map(&mut fixture, client, "explicit-one");
    let closed = std::iter::from_fn(|| events.try_recv().ok())
        .find(|event| matches!(event, Event::OverlayOpenedOrClosed { is_open: false }))
        .expect("mapping a window on a normal workspace should send an overlay close event");
    assert!(replica.apply(closed).is_none());
    assert!(!replica.overlay.is_open);
}

/// Maps two normal and two overlay windows and leaves the overlay open with focus history
/// `normal-one`, `normal-two`, `overlay-hub` (on the second output), `overlay-local`.
fn setup_recent_windows() -> Fixture {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "normal-one");
    map(&mut fixture, client, "normal-two");
    map_overlay(&mut fixture, client, "overlay-local");
    map_overlay(&mut fixture, client, "overlay-hub");
    let hub = window_id(&mut fixture, "overlay-hub");
    act(&mut fixture, Action::FocusWindow(hub.get()));
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-hub"));
    let local = window_id(&mut fixture, "overlay-local");
    act(&mut fixture, Action::FocusWindow(local.get()));
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-local"));
    fixture
}

fn mru_next(fixture: &mut Fixture, scope: Option<MruScope>) -> MappedId {
    act(
        fixture,
        Action::MruAdvance {
            direction: MruDirection::Forward,
            scope,
            filter: None,
        },
    );
    fixture.niri().window_mru_ui.current_window_id().unwrap()
}

fn assert_mru_sequence(fixture: &mut Fixture, scope: Option<MruScope>, expected: &[&str]) {
    let expected: Vec<_> = expected.iter().map(|app| window_id(fixture, app)).collect();
    let actual: Vec<_> = expected.iter().map(|_| mru_next(fixture, scope)).collect();
    assert_eq!(actual, expected);
}

#[test]
fn alt_tab_with_overlay_open_selects_most_recent_normal_window_and_closes_overlay() {
    let mut fixture = setup_recent_windows();

    assert_mru_sequence(
        &mut fixture,
        None,
        &["normal-two", "normal-one", "normal-two"],
    );
    act(&mut fixture, Action::MruConfirm);

    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-two"));
}

#[test]
fn alt_tab_with_overlay_closed_cycles_only_normal_windows() {
    let mut fixture = setup_recent_windows();
    act(&mut fixture, Action::CloseOverlay);
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-two"));

    assert_mru_sequence(
        &mut fixture,
        Some(MruScope::All),
        &["normal-one", "normal-two", "normal-one"],
    );
    act(&mut fixture, Action::MruConfirm);

    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-one"));
}

#[test]
fn mod_tab_with_overlay_open_cycles_overlay_windows_across_outputs() {
    let mut fixture = setup_recent_windows();

    assert_mru_sequence(
        &mut fixture,
        Some(MruScope::Overlay),
        &["overlay-hub", "overlay-local", "overlay-hub"],
    );
    act(&mut fixture, Action::MruConfirm);

    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-hub"));
}

#[test]
fn mod_tab_with_overlay_closed_selects_most_recent_overlay_window_first() {
    let mut fixture = setup_recent_windows();
    act(&mut fixture, Action::CloseOverlay);

    assert_mru_sequence(
        &mut fixture,
        Some(MruScope::Overlay),
        &["overlay-local", "overlay-hub"],
    );
    act(&mut fixture, Action::MruConfirm);

    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-hub"));
}

#[test]
fn alt_tab_after_mod_tab_keeps_the_previous_normal_scope() {
    let mut fixture = setup_recent_windows();
    act(&mut fixture, Action::CloseOverlay);

    mru_next(&mut fixture, Some(MruScope::Workspace));
    act(&mut fixture, Action::MruCancel);
    mru_next(&mut fixture, Some(MruScope::Overlay));
    act(&mut fixture, Action::MruCancel);
    mru_next(&mut fixture, None);
    assert_eq!(fixture.niri().window_mru_ui.scope(), MruScope::Workspace);
    act(&mut fixture, Action::MruCancel);

    mru_next(&mut fixture, Some(MruScope::Overlay));
    act(&mut fixture, Action::MruConfirm);
    assert!(fixture.niri().layout.is_overlay_open());
    assert_mru_sequence(&mut fixture, None, &["normal-two", "normal-one"]);
}

#[test]
fn column_and_close_actions_follow_visible_workspace() {
    let (mut fixture, client) = setup();
    for layer in ["normal", "overlay"] {
        if layer == "overlay" {
            act(&mut fixture, Action::OpenOverlay);
        }
        map(&mut fixture, client, &format!("{layer}-one"));
        let second = map(&mut fixture, client, &format!("{layer}-two"));

        act(&mut fixture, Action::FocusColumnLeft);
        assert_eq!(focused_app(&mut fixture), Some(format!("{layer}-one")));
        act(&mut fixture, Action::FocusColumnRight);
        assert_eq!(focused_app(&mut fixture), Some(format!("{layer}-two")));

        act(&mut fixture, Action::MoveColumnToFirst(true));
        act(&mut fixture, Action::FocusColumnLast);
        assert_eq!(focused_app(&mut fixture), Some(format!("{layer}-one")));
        act(&mut fixture, Action::FocusColumnFirst);
        assert_eq!(focused_app(&mut fixture), Some(format!("{layer}-two")));

        act(&mut fixture, Action::CloseWindow);
        fixture.double_roundtrip(client);
        assert!(fixture.client(client).window(&second).close_requested);
    }
}

#[test]
fn explicit_workspace_mapping_closes_overlay_and_toggle_window_changes_placement() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "normal-one");
    map_overlay(&mut fixture, client, "overlay-local");
    act(&mut fixture, Action::OpenOverlay);

    map(&mut fixture, client, "explicit-one");
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("explicit-one"));
    assert_overlay_window(&mut fixture, "explicit-one", false);

    act(&mut fixture, Action::ToggleWindowOverlay(true));
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("explicit-one"));
    assert_overlay_window(&mut fixture, "explicit-one", true);
    act(&mut fixture, Action::ToggleWindowOverlay(true));
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("explicit-one"));
    assert_overlay_window(&mut fixture, "explicit-one", false);
}

#[test]
fn toggle_window_overlay_focus_follows_and_focus_false_keeps_view() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "normal-one");
    act(&mut fixture, Action::ToggleWindowOverlay(true));
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-one"));
    assert_overlay_window(&mut fixture, "normal-one", true);
    act(&mut fixture, Action::ToggleWindowOverlay(true));
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-one"));
    assert_overlay_window(&mut fixture, "normal-one", false);

    map(&mut fixture, client, "normal-two");
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-two"));
    act(&mut fixture, Action::ToggleWindowOverlay(false));
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-one"));
    assert_overlay_window(&mut fixture, "normal-two", true);
    act(&mut fixture, Action::OpenOverlay);
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal-two"));
    act(&mut fixture, Action::ToggleWindowOverlay(false));
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture), None);
    assert_overlay_window(&mut fixture, "normal-two", false);
}

#[test]
fn move_window_to_overlay_by_id_with_output_and_focus_false_keeps_overlay_closed() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "one");
    let id = window_id(&mut fixture, "one").get();
    act(
        &mut fixture,
        Action::MoveWindowToOverlayById {
            window_id: id,
            output: Some("headless-2".to_owned()),
            focus: false,
        },
    );
    assert!(!fixture.niri().layout.is_overlay_open());
    // The only window moved away; focus does not follow it into the overlay.
    assert_eq!(focused_app(&mut fixture), None);
    assert_eq!(output_name(&mut fixture, "one"), "headless-2");
    assert_overlay_window(&mut fixture, "one", true);
}

#[test]
fn move_window_to_overlay_focused_focus_true_opens_overlay() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "one");
    act(&mut fixture, Action::MoveWindowToOverlay(None, true));
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("one"));
    assert_overlay_window(&mut fixture, "one", true);
}

#[test]
fn move_window_to_workspace_by_id_from_overlay_focus_false_keeps_overlay_state() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "one");
    map(&mut fixture, client, "two");
    let id = window_id(&mut fixture, "one").get();
    // Put "one" in the overlay of headless-1 with focus: false (overlay stays closed).
    act(
        &mut fixture,
        Action::MoveWindowToOverlayById {
            window_id: id,
            output: None,
            focus: false,
        },
    );
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_overlay_window(&mut fixture, "one", true);
    // Move it to workspace index 1 on the same monitor.
    act(
        &mut fixture,
        Action::MoveWindowToWorkspaceById {
            window_id: id,
            reference: WorkspaceReference::Index(2),
            focus: false,
        },
    );
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(output_name(&mut fixture, "one"), "headless-1");
    assert_eq!(workspace_index(&mut fixture, "one"), 1);
    assert_overlay_window(&mut fixture, "one", false);
    // Put it back in the overlay, open the overlay, then move it to the other monitor.
    act(
        &mut fixture,
        Action::MoveWindowToOverlayById {
            window_id: id,
            output: None,
            focus: false,
        },
    );
    act(&mut fixture, Action::OpenOverlay);
    assert!(fixture.niri().layout.is_overlay_open());
    act(
        &mut fixture,
        Action::MoveWindowToWorkspaceById {
            window_id: id,
            reference: WorkspaceReference::Name("other".to_owned()),
            focus: false,
        },
    );
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(output_name(&mut fixture, "one"), "headless-2");
    assert_eq!(workspace_index(&mut fixture, "one"), 0);
    assert_overlay_window(&mut fixture, "one", false);
}

fn workspace_index(fixture: &mut Fixture, app_id: &str) -> usize {
    let id = window_id(fixture, app_id);
    let window = fixture.niri().find_window_by_id(id).unwrap();
    fixture
        .niri()
        .layout
        .workspaces()
        .find_map(|(_, idx, workspace)| workspace.has_window(&window).then_some(idx))
        .unwrap()
}

#[test]
fn move_window_to_workspace_focused_overlay_window_focus_true_closes_overlay() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "one");
    act(&mut fixture, Action::ToggleWindowOverlay(true));
    assert!(fixture.niri().layout.is_overlay_open());
    act(
        &mut fixture,
        Action::MoveWindowToWorkspace(WorkspaceReference::Index(2), true),
    );
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("one"));
    assert_overlay_window(&mut fixture, "one", false);
}

fn request_activation(fixture: &mut Fixture, id: ClientId, surface: &wl_surface::WlSurface) {
    let client = fixture.client(id);
    let activation = client.state.xdg_activation.clone().unwrap();
    activation.get_activation_token(&client.qh, ()).commit();
    fixture.double_roundtrip(id);
    let token = fixture.client(id).state.activation_token.take().unwrap();
    activation.activate(token, surface);
    fixture.double_roundtrip(id);
}

#[test]
fn xdg_activation_and_focus_window_switch_layers() {
    let (mut fixture, client) = setup();
    let normal = map(&mut fixture, client, "normal");
    let overlay = map_overlay(&mut fixture, client, "overlay-local");
    let normal_id = window_id(&mut fixture, "normal");
    let overlay_id = window_id(&mut fixture, "overlay-local");

    request_activation(&mut fixture, client, &overlay);
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-local"));
    request_activation(&mut fixture, client, &normal);
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal"));

    act(&mut fixture, Action::FocusWindow(overlay_id.get()));
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-local"));
    act(&mut fixture, Action::FocusWindow(normal_id.get()));
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal"));
}

fn pointer_location(fixture: &mut Fixture) -> Point<f64, Logical> {
    fixture
        .niri()
        .seat
        .get_pointer()
        .unwrap()
        .current_location()
}

fn pointer_move(fixture: &mut Fixture, client: ClientId, point: Point<f64, Logical>) {
    let delta = point - pointer_location(fixture);
    let pointer = fixture.client(client).state.virtual_pointer();
    pointer.motion(0, delta.x, delta.y);
    pointer.frame();
    fixture.double_roundtrip(client);
    assert_eq!(pointer_location(fixture), point);
}

fn pointer_button(fixture: &mut Fixture, client: ClientId, state: wl_pointer::ButtonState) {
    let pointer = fixture.client(client).state.virtual_pointer();
    pointer.button(0, 0x110, state);
    pointer.frame();
    fixture.double_roundtrip(client);
}

fn hit_point(fixture: &mut Fixture, output_idx: u8, app_id: &str) -> Point<f64, Logical> {
    let id = window_id(fixture, app_id);
    let output = fixture.niri_output(output_idx);
    let niri = fixture.niri();
    let window = niri.find_window_by_id(id).unwrap();
    let geometry = niri.global_space.output_geometry(&output).unwrap();
    for y in (0..geometry.size.h).step_by(20) {
        for x in (0..geometry.size.w).step_by(20) {
            let point = (geometry.loc + Point::from((x, y))).to_f64();
            if niri
                .contents_under(point)
                .window
                .is_some_and(|(candidate, _)| candidate == window)
            {
                return point;
            }
        }
    }
    panic!("could not hit {app_id} on {output_idx}");
}

#[test]
fn backdrop_click_drag_and_cross_output_click() {
    use wl_pointer::ButtonState::{Pressed, Released};

    let (mut fixture, client) = setup();
    map_overlay(&mut fixture, client, "overlay-hub");
    map_overlay(&mut fixture, client, "overlay-local-one");
    map_overlay(&mut fixture, client, "overlay-local-two");
    let hub = window_id(&mut fixture, "overlay-hub");
    act(&mut fixture, Action::FocusWindow(hub.get()));
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-hub"));

    let window = hit_point(&mut fixture, 1, "overlay-local-one");
    pointer_move(&mut fixture, client, window);
    pointer_button(&mut fixture, client, Pressed);
    pointer_button(&mut fixture, client, Released);
    let primary = fixture.niri_output(1);
    assert_eq!(fixture.niri().layout.active_output(), Some(&primary));
    assert_eq!(
        focused_app(&mut fixture).as_deref(),
        Some("overlay-local-one")
    );
    assert_eq!(pointer_location(&mut fixture), window);

    let backdrop = Point::from((790., 590.));
    assert!(fixture.niri().contents_under(backdrop).overlay_backdrop);
    pointer_move(&mut fixture, client, backdrop);
    pointer_button(&mut fixture, client, Pressed);
    pointer_move(&mut fixture, client, backdrop - Point::from((60., 0.)));
    pointer_move(&mut fixture, client, backdrop);
    pointer_button(&mut fixture, client, Released);
    assert!(fixture.niri().layout.is_overlay_open());

    pointer_button(&mut fixture, client, Pressed);
    pointer_button(&mut fixture, client, Released);
    assert!(!fixture.niri().layout.is_overlay_open());
}

#[test]
fn overlay_windows_survive_output_removal_and_reconnection() {
    let (mut fixture, client) = setup();
    map_overlay(&mut fixture, client, "overlay-hub");
    map_overlay(&mut fixture, client, "overlay-local");
    let fullscreen = window_id(&mut fixture, "overlay-hub").get();
    let floating = window_id(&mut fixture, "overlay-local").get();
    act(&mut fixture, Action::FullscreenWindowById(fullscreen));
    act(&mut fixture, Action::ToggleWindowFloatingById(floating));

    let removed = fixture.niri_output(2);
    let primary = fixture.niri_output(1);
    fixture.niri().remove_output(&removed);

    let ids = [
        window_id(&mut fixture, "overlay-hub"),
        window_id(&mut fixture, "overlay-local"),
    ];
    for (monitor, mapped) in fixture.niri().layout.windows() {
        assert!(ids.contains(&mapped.id()));
        assert_eq!(monitor.unwrap().output(), &primary);
    }

    fixture.niri().remove_output(&primary);
    for name in ["overlay-hub", "overlay-local"] {
        assert_overlay_window(&mut fixture, name, true);
    }

    fixture.add_output(3, (800, 600));
    let restored = fixture.niri_output(1);
    assert_eq!(
        fixture.niri().layout.windows_for_output(&restored).count(),
        ids.len()
    );
    act(&mut fixture, Action::OpenOverlay);
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-local"));
}

#[test]
fn clicking_overlay_window_under_top_layer_focuses_it() {
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor;
    use wl_pointer::ButtonState::{Pressed, Released};

    use super::client::LayerConfigureProps;

    let (mut fixture, client) = setup();
    let layer = fixture.client(client).create_layer(None, Layer::Top, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top | Anchor::Bottom),
        ..Default::default()
    });
    layer.commit();
    fixture.roundtrip(client);
    let layer = fixture.client(client).layer(&surface);
    layer.attach_new_buffer();
    layer.set_size(800, 600);
    layer.ack_last_and_commit();
    fixture.double_roundtrip(client);

    map_overlay(&mut fixture, client, "overlay-local-one");
    map_overlay(&mut fixture, client, "overlay-local-two");
    act(&mut fixture, Action::OpenOverlay);
    assert_eq!(
        focused_app(&mut fixture).as_deref(),
        Some("overlay-local-two")
    );

    let window = hit_point(&mut fixture, 1, "overlay-local-one");
    pointer_move(&mut fixture, client, window);
    pointer_button(&mut fixture, client, Pressed);
    pointer_button(&mut fixture, client, Released);
    assert_eq!(
        focused_app(&mut fixture).as_deref(),
        Some("overlay-local-one")
    );
}

fn ipc_window(replica: &EventStreamState, app_id: &str) -> niri_ipc::Window {
    replica
        .windows
        .windows
        .values()
        .find(|window| window.app_id.as_deref() == Some(app_id))
        .cloned()
        .unwrap()
}

fn apply_events(
    replica: &mut EventStreamState,
    events: &async_channel::Receiver<Event>,
) -> Vec<Event> {
    let events: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    for event in &events {
        replica.apply(event.clone());
    }
    events
}

#[test]
fn ipc_window_layout_reports_column_display() {
    let (mut fixture, client) = setup();
    let (initial, events) = fixture
        .niri()
        .ipc_server
        .as_ref()
        .unwrap()
        .subscribe_for_test();
    let mut replica = EventStreamState::default();
    for event in initial {
        replica.apply(event);
    }

    map(&mut fixture, client, "normal");
    apply_events(&mut replica, &events);
    let window = ipc_window(&replica, "normal");
    assert_eq!(window.layout.column_display, Some(ColumnDisplay::Normal));

    act(
        &mut fixture,
        Action::SetColumnDisplay(ColumnDisplay::Tabbed),
    );
    let sent = apply_events(&mut replica, &events);
    assert!(sent.iter().any(|event| matches!(
        event,
        Event::WindowLayoutsChanged { changes }
            if changes.iter().any(|(id, layout)| {
                *id == window.id && layout.column_display == Some(ColumnDisplay::Tabbed)
            })
    )));

    act(&mut fixture, Action::ToggleColumnTabbedDisplay);
    apply_events(&mut replica, &events);
    let layout = ipc_window(&replica, "normal").layout;
    assert_eq!(layout.column_display, Some(ColumnDisplay::Normal));

    act(&mut fixture, Action::MoveWindowToFloating);
    apply_events(&mut replica, &events);
    let window = ipc_window(&replica, "normal");
    assert!(window.is_floating);
    assert_eq!(window.layout.column_display, None);
}

#[test]
fn ipc_window_reports_overlay_output() {
    let (mut fixture, client) = setup();
    let (initial, events) = fixture
        .niri()
        .ipc_server
        .as_ref()
        .unwrap()
        .subscribe_for_test();
    let mut replica = EventStreamState::default();
    for event in initial {
        replica.apply(event);
    }

    map(&mut fixture, client, "normal");
    map_overlay(&mut fixture, client, "overlay-hub");
    apply_events(&mut replica, &events);
    assert_eq!(ipc_window(&replica, "normal").overlay_output, None);
    let hub = ipc_window(&replica, "overlay-hub");
    assert!(hub.is_in_overlay);
    assert_eq!(hub.overlay_output.as_deref(), Some("headless-2"));

    act(
        &mut fixture,
        Action::MoveWindowToMonitorById {
            id: hub.id,
            output: String::from("headless-1"),
        },
    );
    let sent = apply_events(&mut replica, &events);
    assert!(sent.iter().any(|event| matches!(
        event,
        Event::WindowOpenedOrChanged { window }
            if window.id == hub.id && window.overlay_output.as_deref() == Some("headless-1")
    )));
    let hub = ipc_window(&replica, "overlay-hub");
    assert!(hub.is_in_overlay);
    assert_eq!(hub.overlay_output.as_deref(), Some("headless-1"));

    act(&mut fixture, Action::FocusWindow(hub.id));
    act(&mut fixture, Action::ToggleWindowOverlay(true));
    apply_events(&mut replica, &events);
    let hub = ipc_window(&replica, "overlay-hub");
    assert!(!hub.is_in_overlay);
    assert_eq!(hub.overlay_output, None);
}

fn output_name(fixture: &mut Fixture, app_id: &str) -> String {
    let id = window_id(fixture, app_id);
    let niri = fixture.niri();
    let window = niri.find_window_by_id(id).unwrap();
    niri.layout
        .windows()
        .find(|(_, mapped)| mapped.window == window)
        .and_then(|(monitor, _)| monitor.map(|monitor| monitor.output().name()))
        .unwrap()
}

#[test]
fn moving_normal_window_to_monitor_keeps_it_on_a_workspace() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "by-id");
    map(&mut fixture, client, "focused");
    let id = window_id(&mut fixture, "by-id").get();
    let output = String::from("headless-2");
    act(
        &mut fixture,
        Action::MoveWindowToMonitorById {
            id,
            output: output.clone(),
        },
    );
    act(&mut fixture, Action::MoveWindowToMonitor(output));
    for app_id in ["by-id", "focused"] {
        assert_overlay_window(&mut fixture, app_id, false);
        assert_eq!(output_name(&mut fixture, app_id), "headless-2");
    }
    assert!(!fixture.niri().layout.is_overlay_open());
}

#[test]
fn moving_overlay_window_to_monitor_while_closed_keeps_overlay_closed() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "normal");
    map_overlay(&mut fixture, client, "overlay-local");
    let id = window_id(&mut fixture, "overlay-local").get();
    act(
        &mut fixture,
        Action::MoveWindowToMonitorById {
            id,
            output: String::from("headless-2"),
        },
    );
    assert!(!fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("normal"));
    assert_overlay_window(&mut fixture, "overlay-local", true);
    assert_eq!(output_name(&mut fixture, "overlay-local"), "headless-2");
}

#[test]
fn move_window_to_workspace_with_empty_overlay_open_moves_nothing() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "normal");
    act(&mut fixture, Action::OpenOverlay);
    act(
        &mut fixture,
        Action::MoveWindowToWorkspace(WorkspaceReference::Name("other".to_owned()), true),
    );
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(output_name(&mut fixture, "normal"), "headless-1");
}

#[test]
fn moving_unfocused_normal_window_under_open_overlay_keeps_focus() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "normal");
    map_overlay(&mut fixture, client, "overlay-local");
    act(&mut fixture, Action::OpenOverlay);
    let id = window_id(&mut fixture, "normal").get();
    act(
        &mut fixture,
        Action::MoveWindowToWorkspaceById {
            window_id: id,
            reference: WorkspaceReference::Name("other".to_owned()),
            focus: true,
        },
    );
    assert_eq!(output_name(&mut fixture, "normal"), "headless-2");
    assert!(fixture.niri().layout.is_overlay_open());
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("overlay-local"));
}

#[test]
fn only_a_referenced_workspace_moves_under_open_overlay() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "normal");
    let index = workspace_index(&mut fixture, "normal");
    act(&mut fixture, Action::OpenOverlay);

    act(&mut fixture, Action::MoveWorkspaceToIndex(1));
    assert_eq!(workspace_index(&mut fixture, "normal"), index);

    let id = window_id(&mut fixture, "normal");
    let mut reference = None;
    fixture.niri().layout.with_windows(|mapped, _, ws_id, _| {
        if mapped.id() == id {
            reference = ws_id.map(|id| WorkspaceReference::Id(id.get()));
        }
    });
    act(
        &mut fixture,
        Action::MoveWorkspaceToIndexByRef {
            new_idx: 1,
            reference: reference.unwrap(),
        },
    );
    assert_eq!(workspace_index(&mut fixture, "normal"), 0);
    assert!(fixture.niri().layout.is_overlay_open());
}

#[test]
fn moving_to_workspace_or_monitor_with_empty_overlay_open_moves_nothing() {
    for action in [
        Action::MoveWindowToWorkspace(WorkspaceReference::Index(2), true),
        Action::MoveWindowToMonitor("headless-2".to_owned()),
    ] {
        let (mut fixture, client) = setup();
        map(&mut fixture, client, "normal");
        let workspace = workspace_index(&mut fixture, "normal");
        act(&mut fixture, Action::OpenOverlay);
        act(&mut fixture, action);
        assert!(fixture.niri().layout.is_overlay_open());
        assert_eq!(output_name(&mut fixture, "normal"), "headless-1");
        assert_eq!(workspace_index(&mut fixture, "normal"), workspace);
    }
}

#[test]
fn move_window_to_overlay_with_unknown_target_moves_nothing() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "one");
    let id = window_id(&mut fixture, "one").get();
    for (window_id, output) in [(id, Some("unknown".to_owned())), (u64::MAX, None)] {
        act(
            &mut fixture,
            Action::MoveWindowToOverlayById {
                window_id,
                output,
                focus: true,
            },
        );
        assert!(!fixture.niri().layout.is_overlay_open());
        assert_overlay_window(&mut fixture, "one", false);
    }
}

#[test]
fn move_focused_window_to_overlay_on_other_output_focuses_that_output() {
    let (mut fixture, client) = setup();
    map(&mut fixture, client, "one");
    act(
        &mut fixture,
        Action::MoveWindowToOverlay(Some("headless-2".to_owned()), true),
    );
    let target = fixture.niri_output(2);
    assert_eq!(fixture.niri().layout.active_output(), Some(&target));
    assert_eq!(focused_app(&mut fixture).as_deref(), Some("one"));
    assert_overlay_window(&mut fixture, "one", true);
}
