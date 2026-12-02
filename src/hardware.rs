//! The selected PCB determines both GPIO ownership and the installation target.

#[cfg(any(
    all(feature = "482-early", feature = "482-late"),
    all(feature = "485", any(feature = "482-early", feature = "482-late")),
    not(any(feature = "482-early", feature = "482-late", feature = "485"))
))]
compile_error!("select exactly one board: 482-early, 482-late or 485");

#[derive(Clone, Copy)]
pub enum BoardProfile {
    Early482,
    Late482,
    Gateway485,
}

impl BoardProfile {
    pub const fn field_ports(self) -> usize {
        match self {
            Self::Early482 | Self::Late482 => 5,
            Self::Gateway485 => 4,
        }
    }

    pub const fn has_test_button(self) -> bool {
        !matches!(self, Self::Gateway485)
    }

    pub const fn tx_pins(self) -> &'static [usize] {
        match self {
            Self::Early482 | Self::Late482 => &[28, 13, 22, 8, 29],
            Self::Gateway485 => &[28, 13, 22, 17],
        }
    }

    pub const fn panel_leds(self) -> &'static [u32] {
        match self {
            Self::Early482 | Self::Late482 => &[22, 21, 18, 23, 25, 16],
            Self::Gateway485 => &[22, 21, 18, 23],
        }
    }

    pub const fn has_reporting_dip(self) -> bool {
        matches!(self, Self::Late482)
    }

    pub const fn identity(self) -> (u16, u16) {
        match self {
            Self::Early482 => (482, 1),
            Self::Late482 => (482, 2),
            Self::Gateway485 => (485, 1),
        }
    }
}

pub const BOARD: BoardProfile = if cfg!(feature = "482-early") {
    BoardProfile::Early482
} else if cfg!(feature = "485") {
    BoardProfile::Gateway485
} else {
    BoardProfile::Late482
};
