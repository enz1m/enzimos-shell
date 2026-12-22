mod core;
mod desktops;
mod policy;
pub use core::{OutputChange, announce_capture, restart_for_new_output, screen_reader_state};
pub use policy::fitted_toasts;
mod assistant;
mod popups;
pub use assistant::{
    BUTTON_WIDTH, Dock, FRAME_BUTTON, ISLAND_BUTTON, PanelLayout, Spot, Surroundings, TriggerLayout,
    button_radius, panel_layout, trigger_layout,
};
mod sidebar;
#[cfg(test)]
mod tests;
mod types;

pub(crate) use policy::popup_layout;
pub use types::{
    Compositor, ControlContent, ControlGeometry, Keyboard, MAX_TOAST_OVERSHOOT, PopupPlacement,
    Snapshot, ToastPlacement,
};
