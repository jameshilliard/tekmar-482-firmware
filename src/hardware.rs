//! The selected PCB determines both GPIO ownership and the installation target.

#[cfg(any(
    all(feature = "482-early", feature = "482-late"),
    all(
        feature = "485-uart-trial",
        any(feature = "482-early", feature = "482-late")
    ),
    not(any(
        feature = "482-early",
        feature = "482-late",
        feature = "485-uart-trial"
    ))
))]
compile_error!("select exactly one board: 482-early, 482-late or the SRAM-only 485-uart-trial");

#[derive(Clone, Copy)]
pub enum BoardProfile {
    Early482,
    Late482,
    Uart485,
}

impl BoardProfile {
    pub const fn has_reporting_dip(self) -> bool {
        matches!(self, Self::Late482)
    }

    pub const fn identity(self) -> (u16, u16) {
        match self {
            Self::Early482 => (482, 1),
            Self::Late482 => (482, 2),
            Self::Uart485 => (485, 1),
        }
    }
}

pub const BOARD: BoardProfile = if cfg!(feature = "482-early") {
    BoardProfile::Early482
} else if cfg!(feature = "485-uart-trial") {
    BoardProfile::Uart485
} else {
    BoardProfile::Late482
};
