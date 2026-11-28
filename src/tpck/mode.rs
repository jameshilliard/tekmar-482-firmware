//! A selection takes effect on the bus immediately; UART framing changes
//! only after the acknowledgement has left the transmitter.
use super::{Header, raw};
use crate::trpc::BridgeError;

const NORMAL_MODE: u8 = 0;
const RAW_MODE: u8 = 1;
const NO_OPTIONS: u8 = 0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Normal,
    BaseRaw,
    ExtendedRaw,
}

impl Profile {
    pub fn parse(body: &[u8]) -> Option<Self> {
        match body {
            [NORMAL_MODE, NO_OPTIONS] => Some(Self::Normal),
            [RAW_MODE, NO_OPTIONS] => Some(Self::BaseRaw),
            [RAW_MODE, raw::EXTENSIONS] => Some(Self::ExtendedRaw),
            _ => None,
        }
    }
}

pub struct Selection {
    profile: Profile,
    awaiting_ack: bool,
}

impl Selection {
    pub const NORMAL: Self = Self {
        profile: Profile::Normal,
        awaiting_ack: false,
    };

    pub fn raw(&self) -> bool {
        self.profile != Profile::Normal
    }

    pub fn extended(&self) -> bool {
        self.profile == Profile::ExtendedRaw
    }

    pub fn transitioning(&self) -> bool {
        self.awaiting_ack
    }

    /// Return whether the Normal inventory lifetime changed.
    pub fn select(&mut self, body: &[u8], busy: bool) -> Result<bool, BridgeError> {
        let next = Profile::parse(body).ok_or(BridgeError::InvalidRequest)?;
        if self.awaiting_ack || busy {
            return Err(BridgeError::Busy);
        }
        let reset = self.raw() != (next != Profile::Normal);
        self.profile = next;
        self.awaiting_ack = true;
        Ok(reset)
    }

    pub fn acknowledged(&mut self) -> Header {
        self.awaiting_ack = false;
        if self.raw() {
            Header::Literal
        } else {
            Header::Escaped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_is_atomic_and_framing_follows_the_ack() {
        let mut mode = Selection::NORMAL;
        assert!(matches!(
            mode.select(&[0, 1], false),
            Err(BridgeError::InvalidRequest)
        ));
        assert!(matches!(mode.select(&[1, 1], true), Err(BridgeError::Busy)));
        assert!(!mode.raw() && !mode.transitioning());
        assert!(mode.select(&[1, 1], false).unwrap());
        assert!(mode.extended() && mode.transitioning());
        assert!(matches!(
            mode.select(&[0, 0], false),
            Err(BridgeError::Busy)
        ));
        assert!(matches!(mode.acknowledged(), Header::Literal));
        assert!(!mode.select(&[1, 0], false).unwrap());
        assert!(!mode.extended());
        assert!(matches!(mode.acknowledged(), Header::Literal));
        assert!(mode.select(&[0, 0], false).unwrap());
        assert!(matches!(mode.acknowledged(), Header::Escaped));
    }
}
