//! Block 5 preset and name tables.
//!
//! The table layout is device data: a profile names the bases, slot counts
//! and default label prefixes.  The server builds the state records from the
//! profile, so a new model adds a table here instead of a server branch.
//!
//! A slot is a 32-byte buffer carried in eight records:
//! `property = base + 0x100 * chunk + slot`.  The first bytes are the name;
//! the bytes after the terminator are opaque server state.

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
