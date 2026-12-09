//! The single owner of the device in the server.
//!
//! `CoreBackend` holds the device only through this gate. Writes leave
//! the gate in exactly two ways: [`DeviceGate::submit`] executes a whole
//! [`WritePlan`] in order, and [`DeviceGate::submit_now`] executes one
//! operation immediately, preserving the call site's position in the
//! action's write order. Reads go through `Deref<Target = D>`.
//!
//! `DerefMut` is transitional: it keeps not-yet-migrated direct calls
//! compiling while the bypass clusters move behind `submit_now` one at a
//! time. Removing it is the exit gate of the funnel migration
//! (`docs/work/PROTOCOL-STORAGE-MIGRATION.md`); the direct-write ratchet
//! in `write_plan.rs` tests counts what remains.

use std::ops::{Deref, DerefMut};

use totalcontrol_core::{Error, RmeDevice};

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

    /// The wrapped device, mutably. Transitional: only for helpers that
    /// take `&mut D` and have not moved behind the gate yet (reset
    /// defaults, the backend's own `device_mut` accessor). New callers
    /// must use `submit`/`submit_now`.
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
}

impl<D: RmeDevice + Send> Deref for DeviceGate<D> {
    type Target = D;

    fn deref(&self) -> &D {
        &self.device
    }
}

impl<D: RmeDevice + Send> DerefMut for DeviceGate<D> {
    fn deref_mut(&mut self) -> &mut D {
        &mut self.device
    }
}
