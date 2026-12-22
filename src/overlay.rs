use smithay::backend::input::ButtonState;
use smithay::utils::{Logical, Point};

use crate::input::POINTER_DRAG_THRESHOLD_SQUARED;
use crate::niri::{Niri, State};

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
