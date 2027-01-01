//! Block 5 preset and name tables.
//!
//! The table layout is device data: a profile names the bases, slot counts
//! and default label prefixes.  The server builds the state records from the
//! profile, so a new model adds a table here instead of a server branch.
//!
//! A slot is a 32-byte buffer carried in eight records:
//! `property = base + 0x100 * chunk + slot`.  The first bytes are the name;
//! the bytes after the terminator are opaque server state.

use crate::channel::{Echo, Reverb};

/// One block 5 table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block5Table {
    /// First property of chunk 0.
    pub base: u16,
    /// Number of slots in the table.
    pub slots: u16,
    /// Default label before the one-based slot number.
    pub prefix: &'static str,
    /// Whether the label carries a one-based slot number.
    pub numbered: bool,
}

impl Block5Table {
    /// The default label of one zero-based slot.
    pub fn label(&self, slot: u16) -> String {
        if self.numbered {
            format!("{} {}", self.prefix, slot + 1)
        } else {
            self.prefix.to_string()
        }
    }
}

/// The block 5 tables of the Fireface UC, UCX, UCX II and UFX III.
///
/// The labels are the TotalMix FX format strings (`Mix %i`, `EQ Preset %i`,
/// `Dynamics Preset %i`, `Reverb Preset %i`, `Echo Preset %i`,
/// `Room EQ Preset %i`, `Layout %i`) and `<Empty>`.
pub const DEFAULT_BLOCK5_TABLES: &[Block5Table] = &[
    Block5Table {
        base: 0x0014,
        slots: 8,
        prefix: "Mix",
        numbered: true,
    },
    Block5Table {
        base: 0x0080,
        slots: 16,
        prefix: "EQ Preset",
        numbered: true,
    },
    Block5Table {
        base: 0x0090,
        slots: 16,
        prefix: "Dynamics Preset",
        numbered: true,
    },
    Block5Table {
        base: 0x00a0,
        slots: 16,
        prefix: "Reverb Preset",
        numbered: true,
    },
    Block5Table {
        base: 0x00b0,
        slots: 16,
        prefix: "Echo Preset",
        numbered: true,
    },
    Block5Table {
        base: 0x00c0,
        slots: 30,
        prefix: "<Empty>",
        numbered: false,
    },
    Block5Table {
        base: 0x00e0,
        slots: 16,
        prefix: "Room EQ Preset",
        numbered: true,
    },
    Block5Table {
        base: 0x2014,
        slots: 6,
        prefix: "Layout",
        numbered: true,
    },
];
/// One preset family: its properties and the factory slot values.
#[derive(Debug, Clone, Copy)]
pub struct PresetFamily {
    pub family: u8,
    pub properties: &'static [u16],
    /// Factory value per property, indexed by zero-based factory slot.
    pub factory: &'static [[f32; 16]],
    /// Number of factory presets in the family table. A one-based
    /// factory index above this count names no preset and is refused.
    /// The counts are the host factory-table sizes: EQ 14, Dynamics 15,
    /// Reverb 10, Echo 3. Room EQ has no factory list (its table rows
    /// are the reset defaults), so its count stays the full table.
    pub factory_count: usize,
}

/// The preset families of the Fireface UCX.
pub const PRESET_FAMILIES: &[PresetFamily] = &[
    PresetFamily {
        family: 0,
        properties: &[0x0017, 0x0018, 0x0019, 0x001a, 0x001b, 0x001c, 0x001d, 0x001e, 0x001f, 0x0020, 0x0021, 0x0022, 0x0023],
        factory_count: 14,
        factory: &[
            [1.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 1.0f32],
            [20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 500.0f32, 20.0f32, 20.0f32, 500.0f32, 20.0f32, 80.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32],
            [50.0f32, 100.0f32, 200.0f32, 77.0f32, 77.0f32, 60.0f32, 730.0f32, 110.0f32, 80.0f32, 119.0f32, 300.0f32, 120.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32],
            [1.0f32, 1.2000000476837158f32, 0.699999988079071f32, 0.8999999761581421f32, 0.8999999761581421f32, 0.699999988079071f32, 1.2000000476837158f32, 1.0f32, 0.699999988079071f32, 0.699999988079071f32, 0.699999988079071f32, 0.699999988079071f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32],
            [0.0f32, 5.0f32, 5.0f32, 13.0f32, 0.0f32, 10.0f32, -20.0f32, 20.0f32, 12.0f32, -18.0f32, -20.0f32, 3.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [1000.0f32, 1000.0f32, 1000.0f32, 3000.0f32, 3000.0f32, 260.0f32, 4500.0f32, 700.0f32, 540.0f32, 1010.0f32, 470.0f32, 6000.0f32, 1000.0f32, 1000.0f32, 1000.0f32, 1000.0f32],
            [1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.7000000476837158f32, 0.699999988079071f32, 0.699999988079071f32, 0.699999988079071f32, 1.399999976158142f32, 1.0f32, 5.0f32, 5.0f32, 1.0f32, 1.0f32],
            [0.0f32, 0.0f32, 0.0f32, -4.0f32, 0.0f32, -4.0f32, 15.5f32, -20.0f32, -8.0f32, -18.0f32, 20.0f32, 3.0f32, 20.0f32, -20.0f32, 0.0f32, 0.0f32],
            [10000.0f32, 5000.0f32, 2500.0f32, 10000.0f32, 14000.0f32, 5000.0f32, 5500.0f32, 1160.0f32, 4000.0f32, 10000.0f32, 4000.0f32, 13800.0f32, 10000.0f32, 10000.0f32, 14000.0f32, 10000.0f32],
            [1.0f32, 1.2000000476837158f32, 0.699999988079071f32, 0.699999988079071f32, 0.699999988079071f32, 1.2000000476837158f32, 1.399999976158142f32, 0.699999988079071f32, 1.2000000476837158f32, 0.699999988079071f32, 1.0f32, 1.899999976158142f32, 1.0f32, 1.0f32, 1.600000023841858f32, 1.0f32],
            [0.0f32, 5.0f32, 5.0f32, 7.0f32, 5.5f32, 0.0f32, -20.0f32, -20.0f32, 16.0f32, 12.0f32, -20.0f32, -10.5f32, 0.0f32, 0.0f32, -20.0f32, 0.0f32],
            [1.0f32, 1.0f32, 1.0f32, 0.0f32, 0.0f32, 0.0f32, 1.0f32, 1.0f32, 0.0f32, 0.0f32, 1.0f32, 0.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32],
            [1.0f32, 1.0f32, 1.0f32, 0.0f32, 0.0f32, 1.0f32, 1.0f32, 1.0f32, 0.0f32, 0.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32],
        ],
    },
    PresetFamily {
        family: 1,
        properties: &[0x0026, 0x0027, 0x0028, 0x0029, 0x002a, 0x002b, 0x002c, 0x002d, 0x002e, 0x002f],
        factory_count: 15,
        factory: &[
            [6.0f32, 9.0f32, 12.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 6.0f32],
            [6.0f32, 3.0f32, 6.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 6.0f32],
            [5.0f32, 0.10000000149011612f32, 5.0f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 0.10000000149011612f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 19.0f32, 20.0f32, 0.0f32, 3.0f32, 9.0f32, 0.0f32, 0.0f32, 20.0f32, 0.0f32, 0.0f32, 0.0f32, 3.5f32, 20.0f32],
            [10.0f32, 0.0f32, 0.0f32, 10.0f32, 10.0f32, 10.0f32, 30.0f32, 30.0f32, 100.0f32, 0.0f32, 10.0f32, 100.0f32, 0.0f32, 100.0f32, 20.0f32, 10.0f32],
            [300.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 999.0f32, 100.0f32, 500.0f32, 300.0f32, 100.0f32, 100.0f32, 300.0f32, 100.0f32, 500.0f32, 200.0f32, 100.0f32],
            [-30.0f32, 0.0f32, 0.0f32, -53.5f32, -53.5f32, 0.0f32, -30.0f32, -30.0f32, 0.0f32, -3.0f32, -53.5f32, 0.0f32, 0.0f32, 0.0f32, -30.0f32, -53.5f32],
            [1.0f32, 1.0f32, 1.0f32, 1.7000000476837158f32, 1.7000000476837158f32, 1.0f32, 2.0f32, 1.7999999523162842f32, 1.0f32, 10.0f32, 1.7000000476837158f32, 1.0f32, 1.0f32, 1.0f32, 3.0f32, 1.7000000476837158f32],
            [-60.0f32, -99.0f32, -99.0f32, -99.0f32, -99.0f32, -30.0f32, -50.0f32, -60.0f32, -60.0f32, -80.0f32, -60.0f32, -30.0f32, -99.0f32, -60.0f32, -45.0f32, -60.0f32],
            [1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 5.0f32, 5.0f32, 1.0f32, 2.0f32, 2.0f32, 1.0f32, 1.2999999523162842f32, 1.0f32, 2.0f32, 5.0f32, 1.0f32],
        ],
    },
    PresetFamily {
        family: 2,
        properties: &[0x002d, 0x002e, 0x002f, 0x0030, 0x0031, 0x0032, 0x0033, 0x0034, 0x0035, 0x0036, 0x0037, 0x0038, 0x0039],
        factory_count: 10,
        factory: &[
            [2.0f32, 2.0f32, 5.0f32, 4.0f32, 4.0f32, 4.0f32, 3.0f32, 0.0f32, 6.0f32, 5.0f32, 5.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32],
            [35.0f32, 100.0f32, 50.0f32, 300.0f32, 499.0f32, 499.0f32, 60.0f32, 60.0f32, 40.0f32, 50.0f32, 11.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32],
            [80.0f32, 100.0f32, 100.0f32, 50.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 20.0f32, 100.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32],
            [18000.0f32, 20000.0f32, 20000.0f32, 20000.0f32, 20000.0f32, 20000.0f32, 20000.0f32, 20000.0f32, 20000.0f32, 18000.0f32, 16000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32],
            [100.0f32, 100.0f32, 100.0f32, 100.0f32, 20.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32],
            [80.0f32, 80.0f32, 150.0f32, 100.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 158.0f32, 5.0f32, 80.0f32, 80.0f32, 80.0f32, 80.0f32, 80.0f32],
            [200.0f32, 200.0f32, 70.0f32, 50.0f32, 5.0f32, 492.0f32, 492.0f32, 492.0f32, 492.0f32, 40.0f32, 5.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32],
            [1.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 1.0f32, 1.0f32, 1.0f32, 0.5f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32],
            [3.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 3.0f32, 3.0f32, 1.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32, 2.0f32],
            [18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 15900.0f32, 15900.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32, 18000.0f32],
            [100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 49.0f32, 80.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32],
            [-3.0f32, -3.0f32, -9.0f32, -13.0f32, -8.0f32, -12.0f32, -10.0f32, -12.0f32, -6.0f32, -10.0f32, -12.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32],
            [0.800000011920929f32, 0.8999999761581421f32, 0.5f32, 0.7699999809265137f32, 0.7699999809265137f32, 0.7699999809265137f32, 1.0f32, 0.699999988079071f32, 1.0f32, 0.4000000059604645f32, 1.0f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32],
        ],
    },
    PresetFamily {
        family: 3,
        properties: &[0x003b, 0x003c, 0x003d, 0x003e, 0x003f, 0x0040],
        factory_count: 3,
        factory: &[
            [0.0f32, 2.0f32, 2.0f32, 1.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [1.0f32, 1.0f32, 0.28999999165534973f32, 0.10000000149011612f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32, 1.0f32],
            [20.0f32, 15.0f32, 25.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32, 20.0f32],
            [0.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32, 3.0f32],
            [-3.0f32, -15.0f32, -9.0f32, -9.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32, -3.0f32],
            [0.6000000238418579f32, 0.75f32, 0.699999988079071f32, 0.5f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32, 0.6000000238418579f32],
        ],
    },
    PresetFamily {
        family: 4,
        properties: &[0x0036, 0x0005, 0x0037, 0x0038, 0x0039, 0x003a, 0x003b, 0x003c, 0x003d, 0x003e, 0x003f, 0x0040, 0x0041, 0x0042, 0x0043, 0x0044, 0x0045, 0x0046, 0x0047, 0x0048, 0x0049, 0x004a, 0x004b, 0x004c, 0x004d, 0x004e, 0x004f, 0x0050, 0x0051, 0x0052, 0x0053, 0x0054],
        factory_count: 16,
        factory: &[
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32, 50.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32, 100.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32, 150.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32, 200.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32, 250.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32, 300.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32, 400.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32, 600.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32, 800.0f32],
            [5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32, 5.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
            [0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32],
        ],
    },
];

/// The TMFX product id of a device model name, for the reverb
/// generation law below. Resolved through the profile registry
/// (`ProfileId::tmfx_product`), never by model-name pattern, so
/// every profiled model carries its decoded id (UFX 4, 802 10)
/// and unprofiled names return 0 ("any other product").
pub fn reverb_product_id(model_name: &str) -> u32 {
    crate::profiles::by_model_name(model_name)
        .map(|profile| profile.id.tmfx_product())
        .unwrap_or(0)
}

/// Whether the unit speaks the current (15-name) reverb
/// generation: the 15-entry picker table and the leaf↔wire
/// permutation. Decoded from the TMFX/TM Remote patch function
/// (host `1400d8b30`, client `14008b690`; `fx_kind_law.c`):
/// the flag is set per (product, version word) — product 4
/// (UFX) at version ≥ 160, product 6 (UCX) at ≥ 25, product 7
/// (HDSPe MADI FX) at ≥ 24, product 8 (MADIface XT) at ≥ 36,
/// product 10 (FF802) at ≥ 8, every other product always.
/// Below the threshold the unit speaks the legacy 7-name
/// generation and leaf and wire indices coincide.
/// The version word defaults to 1000 before any device-info
/// reply arrives (the TMFX host constructor preset), which
/// selects the current generation on every product.
/// The admitted EQ band Q range for one generation key.
/// TMFX host `14005bc90` classifies the (product, version)
/// pair; class >= 2 widens the panel range to 0.4..=9.9.
/// The >= 2 arms are listed products at or above their
/// version thresholds; every other product (and any product
/// below its threshold) admits 0.7..=5.0. The device write
/// path encodes Q x 10 with no range test, so values the
/// panel admits reach the wire verbatim. Callers clamp
/// through this law so the range lands in one place.
pub fn eq_q_range(key: crate::device::GenerationKey) -> (f32, f32) {
    let wide = match key.product {
        7 => key.version >= 0x20,
        8 => key.version >= 0x35,
        10 | 0x25 => key.version >= 0x1c,
        0x1c => key.version >= 0x37,
        0x1f => key.version >= 0x17,
        0x28 => key.version >= 0x12,
        0x2b => true,
        _ => false,
    };
    if wide { (0.4, 9.9) } else { (0.7, 5.0) }
}

pub fn reverb_fifteen_name_generation(product: u32, version: u16) -> bool {
    match product {
        4 => version >= 160,
        6 => version >= 25,
        7 => version >= 24,
        8 => version >= 36,
        10 => version >= 8,
        _ => true,
    }
}

/// The initial per-algorithm room-scale table for one (product,
/// version word) pair: the legacy-generation variant on a unit
/// below its fifteen-name threshold, the current-generation
/// variant otherwise. The variant gate is the exact complement of
/// [`reverb_fifteen_name_generation`].
pub fn room_scale_init(product: u32, version: u16) -> [f32; 15] {
    if reverb_fifteen_name_generation(product, version) {
        crate::channel::ROOM_SCALE_BY_KIND_INIT
    } else {
        crate::channel::ROOM_SCALE_BY_KIND_INIT_LEGACY
    }
}

/// Reverb algorithm, model leaf to device-wire index, for one
/// generation. Current generation: leaf and wire orderings
/// differ above index 3 — leaf 4..6 (Envelope, Gated, Space)
/// are wire 12..14, and leaf 7..14 are wire 4..11; indices
/// 0..3 coincide. Legacy generation: identity.
pub fn algorithm_leaf_to_wire_gen(leaf: u8, fifteen_name: bool) -> u8 {
    if !fifteen_name {
        return leaf;
    }
    match leaf {
        4..=6 => leaf + 8,
        7..=14 => leaf - 3,
        other => other,
    }
}

/// Reverb algorithm, device-wire index to model leaf, for one
/// generation. Inverse of [`algorithm_leaf_to_wire_gen`].
pub fn algorithm_wire_to_leaf_gen(wire: u8, fifteen_name: bool) -> u8 {
    if !fifteen_name {
        return wire;
    }
    match wire {
        4..=11 => wire + 3,
        12..=14 => wire - 8,
        other => other,
    }
}

/// [`algorithm_leaf_to_wire_gen`] for the current generation.
pub fn algorithm_leaf_to_wire(leaf: u8) -> u8 {
    algorithm_leaf_to_wire_gen(leaf, true)
}

/// [`algorithm_wire_to_leaf_gen`] for the current generation.
pub fn algorithm_wire_to_leaf(wire: u8) -> u8 {
    algorithm_wire_to_leaf_gen(wire, true)
}

/// Read one block-3 Reverb property in state units.
///
/// The state units are the ones in the block-3 table: milliseconds, hertz,
/// seconds, decibels and a 0..1 width.  The typed `Reverb` field stores the
/// width as 0..100 and the reverb time as 0.1 s units.
pub fn reverb_property(reverb: &Reverb, property: u16) -> Option<f32> {
    Some(match property {
        0x2c => if reverb.on { 1.0 } else { 0.0 },
        0x2d => reverb.kind as f32,
        0x2e => reverb.pre_delay_ms as f32,
        0x2f => reverb.low_cut_hz as f32,
        0x30 => reverb.high_cut_hz as f32,
        0x31 => reverb.attack_ms as f32,
        0x32 => reverb.hold_ms as f32,
        0x33 => reverb.release_ms as f32,
        0x34 => reverb.room_scale,
        0x35 => reverb.reverb_time_ds as f32 / 10.0,
        0x36 => reverb.high_damp_hz as f32,
        0x37 => reverb.smoothness as f32,
        0x38 => reverb.volume_db,
        0x39 => reverb.width / 100.0,
        _ => return None,
    })
}

/// Write one block-3 Reverb property from a state value.
///
/// Selecting an algorithm (0x2d) restores the remembered room scale
/// and high cut for that algorithm. Writing room scale (0x34) or
/// high cut (0x30) updates the remembered value for the current
/// algorithm.
pub fn set_reverb_property(reverb: &mut Reverb, property: u16, value: f32) -> bool {
    match property {
        0x2c => reverb.on = value >= 0.5,
        0x2d => {
            reverb.kind = value.round().clamp(0.0, 14.0) as u8;
            let idx = reverb.kind as usize;
            reverb.room_scale = reverb.room_scale_by_kind[idx];
            reverb.high_cut_hz = reverb.high_cut_by_kind[idx].round().clamp(2000.0, 20000.0) as u16;
        }
        0x2e => reverb.pre_delay_ms = value.round().clamp(0.0, 999.0) as u16,
        0x2f => reverb.low_cut_hz = value.round().clamp(20.0, 500.0) as u16,
        0x30 => {
            reverb.high_cut_hz = value.round().clamp(2000.0, 20000.0) as u16;
            reverb.high_cut_by_kind[reverb.kind as usize] = reverb.high_cut_hz as f32;
        }
        0x31 => reverb.attack_ms = value.round().clamp(5.0, 400.0) as u16,
        0x32 => reverb.hold_ms = value.round().clamp(5.0, 400.0) as u16,
        0x33 => reverb.release_ms = value.round().clamp(5.0, 500.0) as u16,
        0x34 => {
            reverb.room_scale = value.clamp(0.5, 3.0);
            reverb.room_scale_by_kind[reverb.kind as usize] = reverb.room_scale;
        }
        0x35 => reverb.reverb_time_ds = (value * 10.0).round().clamp(1.0, 50.0) as u16,
        0x36 => reverb.high_damp_hz = value.round().clamp(2000.0, 20000.0) as u16,
        0x37 => reverb.smoothness = value.round().clamp(0.0, 100.0) as u8,
        0x38 => reverb.volume_db = value.clamp(-65.0, 6.0),
        0x39 => reverb.width = value.clamp(0.0, 1.0) * 100.0,
        _ => return false,
    }
    true
}

/// Read one block-3 Echo property in state units.
pub fn echo_property(echo: &Echo, property: u16) -> Option<f32> {
    Some(match property {
        0x3a => if echo.on { 1.0 } else { 0.0 },
        0x3b => echo.kind as f32,
        0x3c => echo.delay_ms as f32 / 1000.0,
        0x3d => echo.feedback as f32,
        0x3e => echo.high_cut as f32,
        0x3f => echo.volume_db,
        0x40 => echo.width / 100.0,
        _ => return None,
    })
}

/// Write one block-3 Echo property from a state value.
pub fn set_echo_property(echo: &mut Echo, property: u16, value: f32) -> bool {
    match property {
        0x3a => echo.on = value >= 0.5,
        0x3b => echo.kind = value.round().clamp(0.0, 2.0) as u8,
        0x3c => echo.delay_ms = (value * 1000.0).round().clamp(100.0, 2000.0) as u16,
        0x3d => echo.feedback = value.round().clamp(0.0, 100.0) as u8,
        0x3e => echo.high_cut = value.round().clamp(0.0, 5.0) as u8,
        0x3f => echo.volume_db = value.clamp(-65.0, 6.0),
        0x40 => echo.width = value.clamp(0.0, 1.0) * 100.0,
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fx_widths_clamp_to_the_0_to_1_scale() {
        // The block-3 width scale is 0..1 (0 mono, 1 full stereo) in
        // both directions, matching the descriptor template, the
        // device register (0..100) and the TotalMix Remote knob.
        let mut reverb = Reverb::default();
        assert!(set_reverb_property(&mut reverb, 0x39, 0.6));
        assert!((reverb.width - 60.0).abs() < 1e-4);
        assert!(reverb_property(&reverb, 0x39).unwrap() - 0.6 < 1e-6);
        assert!(set_reverb_property(&mut reverb, 0x39, -0.5));
        assert_eq!(reverb.width, 0.0);
        assert!(set_reverb_property(&mut reverb, 0x39, 1.5));
        assert_eq!(reverb.width, 100.0);

        let mut echo = Echo::default();
        assert!(set_echo_property(&mut echo, 0x40, 0.25));
        assert!((echo.width - 25.0).abs() < 1e-4);
        assert!(echo_property(&echo, 0x40).unwrap() - 0.25 < 1e-6);
        assert!(set_echo_property(&mut echo, 0x40, -1.0));
        assert_eq!(echo.width, 0.0);
        assert!(set_echo_property(&mut echo, 0x40, 2.0));
        assert_eq!(echo.width, 100.0);
    }

    #[test]
    fn algorithm_leaf_and_wire_orders_are_inverse() {
        // Leaf 4..6 (Envelope, Gated, Space) are wire 12..14.
        assert_eq!(algorithm_leaf_to_wire(4), 12);
        assert_eq!(algorithm_leaf_to_wire(5), 13);
        assert_eq!(algorithm_leaf_to_wire(6), 14);
        assert_eq!(algorithm_leaf_to_wire(7), 4);
        assert_eq!(algorithm_leaf_to_wire(14), 11);
        assert_eq!(algorithm_leaf_to_wire(3), 3);
        for leaf in 0..=14u8 {
            assert_eq!(algorithm_wire_to_leaf(algorithm_leaf_to_wire(leaf)), leaf);
        }
    }

    #[test]
    fn reverb_generation_thresholds_match_the_patch_function() {
        // UCX (product 6): DSP 24 legacy, DSP 25 current.
        assert!(!reverb_fifteen_name_generation(6, 24));
        assert!(reverb_fifteen_name_generation(6, 25));
        assert!(reverb_fifteen_name_generation(6, 26));
        // UFX (4), MADI FX (7), MADIface XT (8), FF802 (10).
        assert!(!reverb_fifteen_name_generation(4, 159));
        assert!(reverb_fifteen_name_generation(4, 160));
        assert!(!reverb_fifteen_name_generation(7, 23));
        assert!(reverb_fifteen_name_generation(7, 24));
        assert!(!reverb_fifteen_name_generation(8, 35));
        assert!(reverb_fifteen_name_generation(8, 36));
        assert!(!reverb_fifteen_name_generation(10, 7));
        assert!(reverb_fifteen_name_generation(10, 8));
        // Any other product (UC=3, Babyface=5, unknown) is always current.
        assert!(reverb_fifteen_name_generation(3, 0));
        assert!(reverb_fifteen_name_generation(5, 0));
        assert!(reverb_fifteen_name_generation(0, 0));
        // The pre-info default word (1000) selects current everywhere.
        assert!(reverb_fifteen_name_generation(6, 1000));
        // The EQ Q range widens only on the TMFX classifier's
        // listed >= 2 arms; unlisted products (6, 0, 4) never
        // widen at any version, listed products widen only at
        // or above their threshold.
        for key in [
            crate::device::GenerationKey { product: 6, version: 25 },
            crate::device::GenerationKey { product: 6, version: 1000 },
            crate::device::GenerationKey { product: 0, version: 1000 },
            crate::device::GenerationKey { product: 4, version: 1000 },
            crate::device::GenerationKey { product: 7, version: 0x1f },
            crate::device::GenerationKey { product: 8, version: 0x34 },
            crate::device::GenerationKey { product: 10, version: 0x1b },
            crate::device::GenerationKey { product: 0x1c, version: 0x36 },
            crate::device::GenerationKey { product: 0x1f, version: 0x16 },
            crate::device::GenerationKey { product: 0x28, version: 0x11 },
        ] {
            assert_eq!(eq_q_range(key), (0.7, 5.0), "{key:?}");
        }
        for key in [
            crate::device::GenerationKey { product: 7, version: 0x20 },
            crate::device::GenerationKey { product: 8, version: 0x35 },
            crate::device::GenerationKey { product: 10, version: 0x1c },
            crate::device::GenerationKey { product: 0x25, version: 0x1c },
            crate::device::GenerationKey { product: 0x1c, version: 0x37 },
            crate::device::GenerationKey { product: 0x1f, version: 0x17 },
            crate::device::GenerationKey { product: 0x28, version: 0x12 },
            crate::device::GenerationKey { product: 0x2b, version: 0 },
        ] {
            assert_eq!(eq_q_range(key), (0.4, 9.9), "{key:?}");
        }
    }

    #[test]
    fn room_scale_init_selects_the_generation_variant() {
        // Legacy generation (below each fifteen-name threshold) and
        // current generation differ at indices 1, 2, 7, 11 and 12.
        let legacy = room_scale_init(6, 24);
        assert_eq!(legacy[1], 2.5);
        assert_eq!(legacy[2], 3.0);
        assert_eq!(legacy[7], 3.0);
        assert_eq!(legacy[11], 3.0);
        assert_eq!(legacy[12], 3.0);
        for (product, version) in [(6, 25), (4, 160), (5, 0), (6, 1000)] {
            let current = room_scale_init(product, version);
            assert_eq!(current[1], 2.0, "product {product} version {version}");
            assert_eq!(current[2], 2.0);
            assert_eq!(current[7], 2.0);
            assert_eq!(current[11], 2.0);
            assert_eq!(current[12], 2.0);
        }
        // The remaining entries agree in both variants.
        assert_eq!(legacy[0], room_scale_init(6, 25)[0]);
        assert_eq!(legacy[13], room_scale_init(6, 25)[13]);
        assert_eq!(legacy[14], room_scale_init(6, 25)[14]);
    }

    #[test]
    fn legacy_generation_permutation_is_identity() {
        for leaf in 0..=14u8 {
            assert_eq!(algorithm_leaf_to_wire_gen(leaf, false), leaf);
            assert_eq!(algorithm_wire_to_leaf_gen(leaf, false), leaf);
        }
        for leaf in 0..=14u8 {
            assert_eq!(
                algorithm_wire_to_leaf_gen(algorithm_leaf_to_wire_gen(leaf, true), true),
                leaf
            );
        }
    }

    #[test]
    fn reverb_product_ids_match_tmfx_catalog() {
        assert_eq!(reverb_product_id("Fireface UCX"), 6);
        assert_eq!(reverb_product_id("Fireface UC"), 3);
        assert_eq!(reverb_product_id("Babyface-classic"), 5);
        assert_eq!(reverb_product_id("Fireface UFX"), 4);
        assert_eq!(reverb_product_id("Fireface 802"), 10);
        assert_eq!(reverb_product_id("Babyface Pro"), 0x1b);
        assert_eq!(reverb_product_id(""), 0);
    }

    #[test]
    fn selecting_an_algorithm_restores_its_room_scale_and_high_cut() {
        let mut reverb = Reverb::default();
        // Customize the values under algorithm 0.
        assert!(set_reverb_property(&mut reverb, 0x34, 2.5));
        assert!(set_reverb_property(&mut reverb, 0x30, 9000.0));
        // Envelope (leaf 4) restores its seeded values.
        assert!(set_reverb_property(&mut reverb, 0x2d, 4.0));
        assert_eq!(reverb.kind, 4);
        assert!((reverb.room_scale - 2.0).abs() < 1e-6);
        assert_eq!(reverb.high_cut_hz, 10_000);
        // Customize under Envelope, then switch away and back.
        assert!(set_reverb_property(&mut reverb, 0x34, 1.2));
        assert!(set_reverb_property(&mut reverb, 0x2d, 0.0));
        assert!((reverb.room_scale - 2.5).abs() < 1e-6);
        assert_eq!(reverb.high_cut_hz, 9000);
        assert!(set_reverb_property(&mut reverb, 0x2d, 4.0));
        assert!((reverb.room_scale - 1.2).abs() < 1e-6);
    }
}
