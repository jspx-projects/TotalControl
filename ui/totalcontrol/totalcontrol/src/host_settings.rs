//! Controller configuration types. The one implementation lives in
//! core (`totalcontrol_core::controllers::settings`); this re-export
//! keeps the historical crate path.

pub use totalcontrol_core::controllers::settings::{
    ControllerSettings, ControllerValue, DeviceChoice, SlotChoice, is_device_key,
};
