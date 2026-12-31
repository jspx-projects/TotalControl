//! The single owner of the device in the server.
//!
//! `CoreBackend` holds the device only through this gate. Writes leave
//! the gate in exactly two ways: [`DeviceGate::submit`] executes a whole
//! [`WritePlan`] in order, and [`DeviceGate::submit_now`] executes one
//! operation immediately, preserving the call site's position in the
//! action's write order. Reads go through `Deref<Target = D>`.
//!
//! There is deliberately no `DerefMut`: every mutable device method the
//! server needs is either a gate submission or one of the passthroughs
//! below (device-model accessors and lifecycle drains). The
//! direct-write ratchet in `write_plan.rs` tests counts what remains
//! outside the gate.

use std::ops::Deref;

use totalcontrol_core::{Error, InputChannel, OutputChannel, PlaybackChannel, RmeDevice};

use crate::mixer_model::WriteOutcome;
use crate::write_plan::{WriteOp, WritePlan};

/// The device, behind the gate every server write must pass.
pub struct DeviceGate<D: RmeDevice + Send> {
    device: D,
}

impl<D: RmeDevice + Send> DeviceGate<D> {
    pub fn new(device: D) -> Self {
        Self { device }
    }

    /// The wrapped device for read-only helpers generic over `RmeDevice`.
    /// Generic `&D` parameters do not deref-coerce, so read call sites
    /// pass this instead of the gate. It returns a shared reference:
    /// no write can be made through it.
    pub fn as_device(&self) -> &D {
        &self.device
    }

    /// The wrapped device, mutably. Only for the backend's `device_mut`
    /// accessor, which tests and the offline mismatch comparison use to
    /// seed a mock model. Production writes use `submit`/`submit_now`.
    pub fn as_device_mut(&mut self) -> &mut D {
        &mut self.device
    }

    /// Execute one collected plan in order, stopping at the first step
    /// that does not reach its postcondition.
    pub fn submit(&mut self, plan: &WritePlan) -> (WriteOutcome, Option<usize>) {
        plan.execute_with_progress(&mut self.device)
    }

    /// Execute one operation now, at this point in the action's order.
    ///
    /// For operations whose device call returns a `Result` and whose
    /// caller handles that result directly. Plan-collected operations
    /// use [`DeviceGate::submit`] instead.
    pub fn submit_now(&mut self, op: WriteOp) -> Result<(), Error> {
        op.execute_raw(&mut self.device)
    }

    /// Start the pre-connect state capture on the wrapped device.
    /// Lifecycle, not a mixer write; the gate owns it so callers do not
    /// reach through to the device.
    pub fn begin_connect_capture(&mut self) -> Result<bool, Error> {
        self.device.begin_connect_capture()
    }

    /// Drain queued control writes on the wrapped device. Lifecycle,
    /// not a mixer write; see `begin_connect_capture`.
    pub fn flush_control_writes(&self) -> Result<(), Error> {
        self.device.flush_control_writes()
    }

    /// Hand Main/MainB output-fader coupling to the shared mixer backend
    /// (or back to the device) without turning it into a mixer write.
    pub fn set_output_fader_coupling_suppressed(&mut self, suppressed: bool) {
        self.device
            .set_output_fader_coupling_suppressed(suppressed);
    }

    /// Reset the scalar strip defaults of every channel over a field
    /// range, through the server's reset-defaults table. Model mutation
    /// plus the device syncs that table performs; the gate owns the
    /// mutable borrow.
    pub fn reset_channel_defaults(&mut self, start: u16, end: u16) {
        crate::reset_defaults::reset_channel_defaults(&mut self.device, start, end);
    }

    /// Drain pending device events. Lifecycle, not a mixer write.
    pub fn poll_events(&mut self) -> Result<(), Error> {
        self.device.poll_events()
    }

    /// Install the stored ARC assignments. Lifecycle configuration of
    /// the shared executor, not a mixer write; the gate owns the
    /// mutable borrow.
    pub fn set_program_keys(&mut self, config: &totalcontrol_core::program_keys::ProgramKeysConfig) {
        self.device.set_program_keys(config);
    }

    /// Request and collect the pre-connect capture on the wrapped
    /// device, in full and with no deadline of its own. Lifecycle,
    /// not a mixer write; see `begin_connect_capture`.
    pub fn capture_connect_state(
        &mut self,
    ) -> Result<Option<std::collections::HashMap<u16, u16>>, Error> {
        self.device.capture_connect_state()
    }

    /// Re-read the device-settings group. Lifecycle read, not a
    /// mixer write; see `begin_connect_capture`.
    pub fn readable_device_settings(
        &mut self,
    ) -> Result<Option<totalcontrol_core::fireface::device::ReadableState>, Error> {
        self.device.readable_device_settings()
    }

    /// The mutable input model. Passthrough: the typed model is mutated
    /// through the device model in the load/reset paths, and the wire
    /// syncs that follow go through gate submissions.
    pub fn inputs_mut(&mut self) -> &mut [InputChannel] {
        self.device.inputs_mut()
    }

    /// The mutable playback model. See `inputs_mut`.
    pub fn playbacks_mut(&mut self) -> &mut [PlaybackChannel] {
        self.device.playbacks_mut()
    }

    /// The mutable output model. See `inputs_mut`.
    pub fn outputs_mut(&mut self) -> &mut [OutputChannel] {
        self.device.outputs_mut()
    }

    /// The mutable device settings model. See `inputs_mut`.
    pub fn settings_mut(&mut self) -> &mut totalcontrol_core::DeviceSettings {
        self.device.settings_mut()
    }
}

impl<D: RmeDevice + Send> Deref for DeviceGate<D> {
    type Target = D;

    fn deref(&self) -> &D {
        &self.device
    }
}


