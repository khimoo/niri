use std::{iter, mem};

use niri_config::PresetSize;
use niri_ipc::SizeChange;
use smithay::backend::renderer::element::Kind;
use smithay::output::Output;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point};

use super::monitor::MonitorAddWindowTarget;
use super::workspace::{Workspace, WorkspaceAddWindowTarget};
use super::{
    ActivateWindow, AddWindowTarget, Layout, LayoutElement, Monitor, MonitorSet, RemovedTile,
};
use crate::niri::OutputRenderElements;
use crate::render_helpers::renderer::NiriRenderer;
use crate::render_helpers::solid_color::SolidColorRenderElement;
use crate::render_helpers::xray::XrayPos;
use crate::render_helpers::RenderCtx;
use crate::utils::output_size;
use crate::utils::transaction::Transaction;

impl<W: LayoutElement> Layout<W> {
    pub fn is_overlay_open(&self) -> bool {
        self.overlay_open
    }

    pub fn set_overlay_open(&mut self, open: bool) -> bool {
        if self.overlay_open == open {
            return false;
        }
        if open {
            self.close_overview();
        }
        for monitor in self.monitors_mut() {
            monitor.overlay.dnd_scroll_gesture_end();
        }
        self.overlay_open = open;
        self.sync_overlay_mirrors();
        true
    }

    pub(super) fn sync_overlay_mirrors(&mut self) {
        let open = self.overlay_open;
        for monitor in self.monitors_mut() {
            monitor.overlay_open = open;
        }
    }

    pub fn is_overlay_window(&self, id: &W::Id) -> bool {
        match &self.monitor_set {
            MonitorSet::Normal { monitors, .. } => monitors
                .iter()
                .any(|monitor| monitor.overlay.has_window(id)),
            MonitorSet::NoOutputs { overlay, .. } => overlay.has_window(id),
        }
    }

    pub fn overlay_windows(&self) -> impl Iterator<Item = &W> + '_ {
        self.monitors()
            .flat_map(|monitor| monitor.overlay.windows())
    }

    pub(super) fn all_workspaces(
        &self,
    ) -> impl Iterator<Item = (Option<&Monitor<W>>, bool, &Workspace<W>)> + '_ {
        let overlays = match &self.monitor_set {
            MonitorSet::Normal { .. } => None,
            MonitorSet::NoOutputs { overlay, .. } => Some(overlay.as_ref()),
        };
        self.workspaces()
            .map(|(monitor, _, workspace)| (monitor, false, workspace))
            .chain(
                self.monitors()
                    .map(|monitor| (Some(monitor), true, &monitor.overlay)),
            )
            .chain(
                overlays
                    .into_iter()
                    .map(|workspace| (None, true, workspace)),
            )
    }

    pub(crate) fn all_workspaces_mut(&mut self) -> impl Iterator<Item = &mut Workspace<W>> + '_ {
        let (monitors, detached) = match &mut self.monitor_set {
            MonitorSet::Normal { monitors, .. } => (Some(monitors), None),
            MonitorSet::NoOutputs {
                workspaces,
                overlay,
            } => (None, Some(workspaces.iter_mut().chain([overlay.as_mut()]))),
        };
        monitors
            .into_iter()
            .flatten()
            .flat_map(Monitor::all_workspaces_mut)
            .chain(detached.into_iter().flatten())
    }

    pub(super) fn advance_overlay_dnd(
        &mut self,
        scroll: Option<&(Output, Point<f64, Logical>, bool)>,
    ) {
        if !self.overlay_open || self.dnd.is_none() {
            return;
        }
        if let Some((output, pos, true)) = scroll {
            if let Some(monitor) = self.monitor_for_output_mut(output) {
                monitor.overlay.dnd_scroll_gesture_scroll(*pos, 1.);
            }
        }
    }

    pub fn active_normal_workspace(&self) -> Option<&Workspace<W>> {
        self.active_monitor_ref().map(Monitor::active_workspace_ref)
    }

    pub fn overlay_for_initial_configure<'a>(
        &'a self,
        monitor: Option<&'a Monitor<W>>,
        parent: Option<&WlSurface>,
        has_explicit_workspace: bool,
    ) -> Option<&'a Workspace<W>> {
        let (workspaces, overlay) = match &self.monitor_set {
            MonitorSet::Normal { .. } => {
                let monitor = monitor?;
                (&monitor.workspaces, &monitor.overlay)
            }
            MonitorSet::NoOutputs {
                workspaces,
                overlay,
            } => (workspaces, overlay.as_ref()),
        };
        let has_parent = |workspace: &Workspace<W>| {
            parent.is_some_and(|parent| workspace.find_wl_surface(parent).is_some())
        };
        let opens_in_visible_layer = !has_explicit_workspace && !workspaces.iter().any(has_parent);
        (has_parent(overlay) || (self.overlay_open && opens_in_visible_layer)).then_some(overlay)
    }

    pub(super) fn take_monitor_set(&mut self) -> MonitorSet<W> {
        mem::replace(
            &mut self.monitor_set,
            MonitorSet::Normal {
                monitors: Vec::new(),
                primary_idx: 0,
                active_monitor_idx: 0,
            },
        )
    }

    pub(super) fn overlay_target(&self, target: &AddWindowTarget<W>) -> Option<(usize, bool)> {
        match &self.monitor_set {
            MonitorSet::Normal {
                monitors,
                active_monitor_idx,
                ..
            } => match target {
                AddWindowTarget::NextTo(parent) => monitors
                    .iter()
                    .position(|monitor| monitor.overlay.has_window(parent))
                    .map(|idx| (idx, true)),
                AddWindowTarget::Workspace(_) => None,
                AddWindowTarget::Output(output) => self.overlay_open.then(|| {
                    let idx = monitors
                        .iter()
                        .position(|monitor| &monitor.output == *output)
                        .unwrap_or(*active_monitor_idx);
                    (idx, false)
                }),
                AddWindowTarget::Auto => self.overlay_open.then_some((*active_monitor_idx, false)),
            },
            MonitorSet::NoOutputs { overlay, .. } => match target {
                AddWindowTarget::NextTo(parent) if overlay.has_window(parent) => Some((0, true)),
                AddWindowTarget::NextTo(_) | AddWindowTarget::Workspace(_) => None,
                _ => self.overlay_open.then_some((0, false)),
            },
        }
    }

    pub(super) fn add_overlay_window(
        &mut self,
        window: W,
        target: AddWindowTarget<W>,
        (monitor_idx, next_to_parent): (usize, bool),
        (width, height): (Option<PresetSize>, Option<PresetSize>),
        full_width: bool,
        floating: bool,
        activate: ActivateWindow,
    ) -> Option<&Output> {
        let target = match target {
            AddWindowTarget::NextTo(parent) if next_to_parent => {
                WorkspaceAddWindowTarget::NextTo(parent)
            }
            _ => WorkspaceAddWindowTarget::Auto,
        };
        let (workspace, output) = match &mut self.monitor_set {
            MonitorSet::Normal {
                monitors,
                active_monitor_idx,
                ..
            } => {
                let monitor = &mut monitors[monitor_idx];
                if self.overlay_open && activate.map_smart(|| false) {
                    *active_monitor_idx = monitor_idx;
                }
                (&mut monitor.overlay, Some(&monitor.output))
            }
            MonitorSet::NoOutputs { overlay, .. } => (overlay.as_mut(), None),
        };
        let width = workspace.resolve_scrolling_width(&window, width);
        let id = window.id().clone();
        let tile = workspace.make_tile(window);
        workspace.add_tile(tile, target, activate, width, full_width, floating, None);
        if let Some(height) = height.filter(|_| !floating) {
            workspace.set_window_height(Some(&id), SizeChange::from(height));
        }
        output
    }

    pub(super) fn activate_overlay_window(&mut self, id: &W::Id, raise: bool) -> bool {
        let activate = |workspace: &mut Workspace<W>| {
            if raise {
                workspace.activate_window(id)
            } else {
                workspace.activate_window_without_raising(id)
            }
        };
        let activated = match &mut self.monitor_set {
            MonitorSet::Normal {
                monitors,
                active_monitor_idx,
                ..
            } => {
                if let Some(idx) = monitors
                    .iter_mut()
                    .position(|monitor| activate(&mut monitor.overlay))
                {
                    *active_monitor_idx = idx;
                    true
                } else {
                    false
                }
            }
            MonitorSet::NoOutputs { overlay, .. } => activate(overlay),
        };
        if !activated {
            return false;
        }
        self.set_overlay_open(true);
        true
    }

    pub fn toggle_window_overlay(&mut self, activate: ActivateWindow) {
        if self.interactive_move_is_moving() {
            return;
        }
        if !self.overlay_open {
            self.move_window_to_overlay(None, None, activate);
        } else if let Some(monitor) = self.active_monitor_ref() {
            let workspace_idx = monitor.active_workspace_idx();
            self.move_overlay_window(None, None, Some(workspace_idx), activate);
        }
    }

    /// Moves a window, by default the focused one, to the overlay of `output`, by default the
    /// monitor it is on.
    pub fn move_window_to_overlay(
        &mut self,
        window: Option<&W::Id>,
        output: Option<&Output>,
        activate: ActivateWindow,
    ) {
        let Some((id, output, follow)) = self.resolve_layer_move(window, output, activate) else {
            return;
        };
        let is_already_there = |monitor: &Monitor<W>| monitor.overlay.has_window(&id);
        if self
            .monitor_for_output(&output)
            .is_none_or(is_already_there)
        {
            return;
        }

        let Some(removed) = self.remove_window(&id, Transaction::new()) else {
            return;
        };
        let monitor = self.monitor_for_output_mut(&output).unwrap();
        add_moved_tile(&mut monitor.overlay, removed, activate_if(follow));
        if follow {
            self.set_overlay_open(true);
            self.focus_output(&output);
        }
    }

    /// Moves an overlay window, by default the focused one, to a workspace of `output`, or to its
    /// overlay when `workspace_idx` is `None`.
    ///
    /// Returns `false` if the move is not about the overlay. An open overlay without windows still
    /// counts, so that nothing hidden behind it moves.
    pub(super) fn move_overlay_window(
        &mut self,
        window: Option<&W::Id>,
        output: Option<&Output>,
        workspace_idx: Option<usize>,
        activate: ActivateWindow,
    ) -> bool {
        if !window.map_or(self.overlay_open, |id| self.is_overlay_window(id)) {
            return false;
        }
        let Some(workspace_idx) = workspace_idx else {
            self.move_window_to_overlay(window, output, activate);
            return true;
        };
        let Some((id, output, follow)) = self.resolve_layer_move(window, output, activate) else {
            return true;
        };
        let Some(monitor) = self.monitor_for_output(&output) else {
            return true;
        };
        let workspace_idx = workspace_idx.min(monitor.workspaces.len() - 1);
        let target = MonitorAddWindowTarget::Workspace {
            id: monitor.workspaces[workspace_idx].id(),
            column_idx: None,
        };

        let Some(mut removed) = self.remove_window(&id, Transaction::new()) else {
            return true;
        };
        removed.tile.stop_move_animations();
        self.monitor_for_output_mut(&output).unwrap().add_tile(
            removed.tile,
            target,
            activate_if(follow),
            true,
            removed.width,
            removed.is_full_width,
            removed.is_floating,
            None,
        );
        if follow {
            self.set_overlay_open(false);
            self.focus_output(&output);
        }
        true
    }

    /// Resolves the window to move, the target output, and whether the focus follows the window.
    fn resolve_layer_move(
        &self,
        window: Option<&W::Id>,
        output: Option<&Output>,
        activate: ActivateWindow,
    ) -> Option<(W::Id, Output, bool)> {
        let focused = self.focus().map(|window| window.id());
        let id = window.or(focused)?;
        // A window being dragged is on no monitor and must stay with the pointer.
        let source = self.monitors().find(|monitor| monitor.has_window(id))?;
        let output = output.unwrap_or(&source.output);
        let follow = activate.map_smart(|| focused == Some(id));
        Some((id.clone(), output.clone(), follow))
    }

    pub(super) fn move_overlay_column_to_output(
        &mut self,
        output: &Output,
        activate: bool,
    ) -> bool {
        if !self.overlay_open {
            return false;
        }
        let Some(source) = self.active_monitor() else {
            return true;
        };
        if &source.output == output {
            return true;
        }
        if source.overlay.floating_is_active() {
            self.move_window_to_overlay(None, Some(output), activate_if(activate));
        } else if let Some(column) = source.overlay.remove_active_column() {
            self.monitor_for_output_mut(output)
                .unwrap()
                .overlay
                .add_column(column, activate, None);
            if activate {
                self.focus_output(output);
            }
        }
        true
    }
}

impl<W: LayoutElement> Monitor<W> {
    pub(super) fn all_workspaces(&self) -> impl Iterator<Item = &Workspace<W>> {
        self.workspaces.iter().chain(iter::once(&self.overlay))
    }

    pub(super) fn all_workspaces_mut(&mut self) -> impl Iterator<Item = &mut Workspace<W>> {
        self.workspaces
            .iter_mut()
            .chain(iter::once(&mut self.overlay))
    }

    pub(super) fn refresh_overlay(&mut self, is_active: bool, dnd: Option<bool>) {
        let is_active = is_active && self.overlay_open;
        self.overlay.refresh(is_active, is_active);
        if self.overlay_open && dnd == Some(true) {
            self.overlay.dnd_scroll_gesture_begin();
        } else {
            self.overlay.dnd_scroll_gesture_end();
        }
    }

    pub(super) fn update_overlay_backdrop(&mut self) {
        self.overlay_backdrop.update(
            output_size(&self.output),
            self.options.overlay.backdrop_color.to_array_premul(),
        );
    }

    pub fn render_overlay<R: NiriRenderer>(
        &self,
        mut ctx: RenderCtx<R>,
        push: &mut dyn FnMut(OutputRenderElements<R>),
    ) {
        if !self.overlay_open {
            return;
        }
        let mut push_workspace = |element| push(OutputRenderElements::OverlayWorkspace(element));
        self.overlay.render_floating(
            ctx.r(),
            XrayPos::default(),
            true,
            super::RenderLayer::Normal,
            &mut push_workspace,
        );
        self.overlay.render_scrolling(
            ctx,
            XrayPos::default(),
            true,
            super::RenderLayer::Normal,
            &mut push_workspace,
        );
        push(
            SolidColorRenderElement::from_buffer(
                &self.overlay_backdrop,
                (0., 0.),
                1.,
                Kind::Unspecified,
            )
            .into(),
        );
    }

    pub(super) fn take_overlay(&mut self) -> Workspace<W> {
        mem::replace(
            &mut self.overlay,
            Workspace::new_no_outputs(self.clock.clone(), self.options.clone()),
        )
    }

    pub(super) fn restore_overlay(&mut self, mut overlay: Workspace<W>) {
        overlay.set_output(Some(self.output.clone()));
        overlay.update_overlay_output_size();
        overlay.update_config(self.options.clone());
        self.overlay = overlay;
    }

    pub(super) fn merge_overlay(&mut self, mut source: Workspace<W>) {
        let transaction = Transaction::new();
        let windows: Vec<_> = source.windows().map(|window| window.id().clone()).collect();
        for id in windows {
            let removed = source.remove_tile(&id, transaction.clone());
            let activate = if self.overlay.has_windows() {
                ActivateWindow::No
            } else {
                ActivateWindow::Yes
            };
            add_moved_tile(&mut self.overlay, removed, activate);
        }
    }
}

fn activate_if(activate: bool) -> ActivateWindow {
    if activate {
        ActivateWindow::Yes
    } else {
        ActivateWindow::No
    }
}

fn add_moved_tile<W: LayoutElement>(
    workspace: &mut Workspace<W>,
    mut removed: RemovedTile<W>,
    activate: ActivateWindow,
) {
    removed.tile.stop_move_animations();
    workspace.add_tile(
        removed.tile,
        WorkspaceAddWindowTarget::Auto,
        activate,
        removed.width,
        removed.is_full_width,
        removed.is_floating,
        None,
    );
}
