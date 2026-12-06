use smithay::backend::input::ButtonState;
use smithay::utils::{Logical, Point};

use crate::input::POINTER_DRAG_THRESHOLD_SQUARED;
use crate::niri::{Niri, State};
use crate::utils::with_toplevel_role;

pub(crate) struct BackdropPress {
    start: Point<f64, Logical>,
    dragged: bool,
}

impl State {
    pub(crate) fn set_overlay_visible(&mut self, open: bool) {
        if !self.niri.layout.set_overlay_open(open) {
            return;
        }
        if open {
            self.niri.layer_shell_on_demand_focus = None;
            if let Some(window) = self.niri.default_overlay_focus() {
                let old_output = self.niri.layout.active_output().cloned();
                self.niri.layout.activate_window(&window);
                let output = self.niri.layout.active_output().cloned();
                if let Some(output) = output.filter(|output| Some(output) != old_output.as_ref()) {
                    if !self.maybe_warp_cursor_to_focus_centered() {
                        self.move_cursor_to_output(&output);
                    }
                }
            }
        }
        self.niri.queue_redraw_all();
    }

    pub(crate) fn toggle_focused_window_overlay(&mut self) {
        let focused = self
            .niri
            .layout
            .focus()
            .map(|mapped| (mapped.id(), mapped.window.clone()));
        self.niri.layout.toggle_window_overlay();
        if let Some((id, window)) = focused {
            if self.niri.layout.is_overlay_window(&window) {
                self.niri.window_mru_ui.remove_window(id);
            }
        }
        self.niri.queue_redraw_all();
    }

    pub(crate) fn overlay_backdrop_button(&mut self, state: ButtonState) -> bool {
        let pointer = self.niri.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        if state == ButtonState::Pressed {
            if pointer.is_grabbed() || !self.niri.contents_under(location).overlay_backdrop {
                return false;
            }
            self.niri.overlay_backdrop_press = Some(BackdropPress {
                start: location,
                dragged: false,
            });
        } else {
            self.niri.update_backdrop_press(location);
            let Some(press) = self.niri.overlay_backdrop_press.take() else {
                return false;
            };
            if !press.dragged
                && self.niri.config.borrow().overlay.close_on_backdrop_click
                && self.niri.contents_under(location).overlay_backdrop
            {
                self.set_overlay_visible(false);
            }
        }
        true
    }
}

impl Niri {
    fn default_overlay_focus(&self) -> Option<smithay::desktop::Window> {
        let config = self.config.borrow();
        let app_id = config.overlay.default_focus_app_id.as_deref()?;
        self.layout.windows().find_map(|(_, mapped)| {
            let matches = with_toplevel_role(mapped.toplevel(), |role| {
                role.app_id.as_deref() == Some(app_id)
            });
            (matches && self.layout.is_overlay_window(&mapped.window))
                .then(|| mapped.window.clone())
        })
    }

    pub(crate) fn update_backdrop_press(&mut self, location: Point<f64, Logical>) {
        if let Some(press) = &mut self.overlay_backdrop_press {
            let delta = location - press.start;
            press.dragged |=
                delta.x * delta.x + delta.y * delta.y >= POINTER_DRAG_THRESHOLD_SQUARED;
        }
    }
}

pub(crate) fn overlay_event(
    state: &mut niri_ipc::state::OverlayState,
    is_open: bool,
) -> Option<niri_ipc::Event> {
    use niri_ipc::state::EventStreamStatePart as _;

    if state.is_open == is_open {
        return None;
    }
    let event = niri_ipc::Event::OverlayOpenedOrClosed { is_open };
    state.apply(event.clone());
    Some(event)
}
