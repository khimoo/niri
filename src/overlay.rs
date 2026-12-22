use smithay::backend::input::ButtonState;
use smithay::utils::{Logical, Point};

use crate::input::POINTER_DRAG_THRESHOLD_SQUARED;
use crate::layout::ActivateWindow;
use crate::niri::{Niri, State};
use crate::window::mapped::MappedId;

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

    pub(crate) fn toggle_focused_window_overlay(&mut self, focus: bool) {
        let focused = self.niri.layout.focus().map(|mapped| mapped.id());
        self.niri
            .layout
            .toggle_window_overlay(activate_if_focused(focus));
        if let Some(id) = focused {
            self.remove_overlay_window_from_mru(id);
        }
        self.niri.queue_redraw_all();
    }

    pub(crate) fn move_window_to_overlay(
        &mut self,
        window_id: Option<u64>,
        output: Option<String>,
        focus: bool,
    ) {
        let output = match output {
            Some(name) => match self.niri.output_by_name_match(&name) {
                Some(output) => Some(output.clone()),
                None => return,
            },
            None => None,
        };
        let Some(id) = window_id
            .map(MappedId::specific)
            .or_else(|| self.niri.layout.focus().map(|mapped| mapped.id()))
        else {
            return;
        };
        let Some(window) = self.niri.find_window_by_id(id) else {
            return;
        };

        let previous_output = self.niri.layout.active_output().cloned();
        self.niri.layout.move_window_to_overlay(
            Some(&window),
            output.as_ref(),
            activate_if_focused(focus),
        );
        self.remove_overlay_window_from_mru(id);

        let active_output = self.niri.layout.active_output().cloned();
        if let Some(output) =
            active_output.filter(|output| previous_output.as_ref() != Some(output))
        {
            if !self.maybe_warp_cursor_to_focus_centered() {
                self.move_cursor_to_output(&output);
            }
        }
        self.niri.queue_redraw_all();
    }

    fn remove_overlay_window_from_mru(&mut self, id: MappedId) {
        let window = self.niri.find_window_by_id(id);
        if window.is_some_and(|window| self.niri.layout.is_overlay_window(&window)) {
            self.niri.window_mru_ui.remove_window(id);
        }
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

fn activate_if_focused(focus: bool) -> ActivateWindow {
    if focus {
        ActivateWindow::Smart
    } else {
        ActivateWindow::No
    }
}
