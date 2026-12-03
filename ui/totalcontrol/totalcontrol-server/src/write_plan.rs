//! Ordered device writes for one semantic action.
//!
//! The action layer builds a plan from semantic values.  Each step names the
//! device channel and the driver-map row that encodes the write.  The
//! implemented actions are the model-owned input booleans (mute and phase):
//! they prove the path from the model transition through the device write and
//! the read-back reconciliation.
//!
//! The existing coalescing control-I/O journal stays downstream of this
//! layer.  A plan expresses semantic order, guards and barriers; the journal
//! coalesces plain state writes and preserves the barriers.

use totalcontrol_core::{ChannelId, RmeDevice};

use crate::driver_map::DriverRow;
use crate::mixer_model::{Family, FieldId, Value, WriteOutcome};

/// One ordered device write.
#[derive(Clone, Debug)]
pub struct WriteStep {
    pub family: Family,
    pub field: FieldId,
    pub channel: ChannelId,
    pub value: Value,
    pub row: DriverRow,
}

/// The device writes one action needs.
#[derive(Clone, Debug, Default)]
pub struct WritePlan {
    steps: Vec<WriteStep>,
}

impl WritePlan {
    /// A plan with one channel-field write.
    pub fn set_channel(
        family: Family,
        field: FieldId,
        channel: ChannelId,
        value: Value,
        row: DriverRow,
    ) -> Self {
        Self {
            steps: vec![WriteStep {
                family,
                field,
                channel,
                value,
                row,
            }],
        }
    }

    /// Execute the plan in order.
    ///
    /// The first step that does not succeed stops the plan; a later step is
    /// not attempted after a failed barrier.  The caller reconciles the
    /// result from the device read-back.
    pub fn execute<D: RmeDevice>(&self, device: &mut D) -> WriteOutcome {
        let mut outcome = WriteOutcome::Acked;
        for step in &self.steps {
            outcome = step.execute(device);
            if outcome != WriteOutcome::Acked {
                return outcome;
            }
        }
        outcome
    }
}

impl WriteStep {
    fn execute<D: RmeDevice>(&self, device: &mut D) -> WriteOutcome {
        self.row.execute(device, self.channel, self.value.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_map::{DeviceWrite, Readback};
    use totalcontrol_core::mock::MockDevice;

    fn mute_row(write: DeviceWrite) -> DriverRow {
        DriverRow {
            family: Family::Input,
            field: FieldId::Mute,
            write,
            readback: Readback::Device,
            note: "test",
        }
    }

    #[test]
    fn an_input_mute_step_reaches_the_device() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        assert!(!device.inputs()[0].mute);
        let plan = WritePlan::set_channel(
            Family::Input,
            FieldId::Mute,
            ChannelId::Input(0),
            Value::Bool(true),
            mute_row(DeviceWrite::UcxChannel { offset: 0 }),
        );
        assert_eq!(plan.execute(&mut device), WriteOutcome::Acked);
        assert!(device.inputs()[0].mute);
    }

    #[test]
    fn an_input_phase_step_reaches_the_device() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        assert!(!device.inputs()[0].phase);
        let plan = WritePlan::set_channel(
            Family::Input,
            FieldId::Phase,
            ChannelId::Input(0),
            Value::Bool(true),
            DriverRow {
                family: Family::Input,
                field: FieldId::Phase,
                write: DeviceWrite::UcxChannel { offset: 0x06 },
                readback: Readback::Device,
                note: "test",
            },
        );
        assert_eq!(plan.execute(&mut device), WriteOutcome::Acked);
        assert!(device.inputs()[0].phase);
    }

    #[test]
    fn an_unsupported_path_is_rejected() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let plan = WritePlan::set_channel(
            Family::Input,
            FieldId::Mute,
            ChannelId::Input(0),
            Value::Bool(true),
            mute_row(DeviceWrite::Unsupported),
        );
        assert_eq!(plan.execute(&mut device), WriteOutcome::Rejected);
        assert!(!device.inputs()[0].mute);
    }

    #[test]
    fn a_device_error_is_not_acknowledged() {
        let mut device = MockDevice::open_ucx().expect("mock opens");
        let plan = WritePlan::set_channel(
            Family::Input,
            FieldId::Mute,
            ChannelId::Input(99),
            Value::Bool(true),
            mute_row(DeviceWrite::UcxChannel { offset: 0 }),
        );
        assert_eq!(plan.execute(&mut device), WriteOutcome::TimedOut);
    }
}
