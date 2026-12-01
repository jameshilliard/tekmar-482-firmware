//! Metadata specific to the Normal-mode trace.
pub const TX: u8 = 1;
pub const SETTING: u8 = 0;
pub const BROADCAST: u8 = 1;
pub const DISCOVERY: u8 = 2;
pub const PROBE: u8 = 3;
pub const STAGE_COMMAND: u8 = 4;
pub const SERVICE_FRAME: u8 = 5;
pub const UNKNOWN_ORIGIN: u8 = u8::MAX;
