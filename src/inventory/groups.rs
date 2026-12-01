//! Global demand groups are independent of port inventories and device addresses.
use super::{
    Answer,
    broadcast::{Broadcasts, Value},
};
use crate::trpc::{BridgeError, Call, Reply, method, service};

pub(super) const METHOD: u32 = method::SETPOINT_GROUP_ENABLE;
const ACTUAL_ENABLE: u8 = 1 << 4;
const COUNT: usize = 12;
const ACTIVE_SECONDS: u32 = 60;
pub(super) struct Groups {
    active: u16,
    dirty: u16,
    seen: [u32; COUNT],
}

impl Groups {
    pub(super) const EMPTY: Self = Self {
        active: 0,
        dirty: 0,
        seen: [0; COUNT],
    };

    fn index(group: u8) -> Option<usize> {
        group.checked_sub(1).map(usize::from).filter(|i| *i < COUNT)
    }
    pub(super) fn observe(&mut self, data: &[u8], now: u32, reporting: bool) {
        let [id, flags, ..] = data else { return };
        let Some(i) = Self::index(*id) else { return };
        let bit = 1 << i;
        if flags & ACTUAL_ENABLE != 0 {
            self.active |= bit;
            if let Some(seen) = self.seen.get_mut(i) {
                *seen = now;
            }
        } else {
            self.active &= !bit;
        }
        if reporting {
            self.dirty |= bit;
        }
    }
    fn value(&mut self, i: usize, now: u32) -> u8 {
        let Some(&seen) = self.seen.get(i) else {
            return 0;
        };
        let bit = 1 << i;
        if self.active & bit != 0 && now.wrapping_sub(seen) >= ACTIVE_SECONDS {
            self.active &= !bit;
            // Expiry is not a device confirming a stop.
            self.dirty &= !bit;
        }
        u8::from(self.active & bit != 0)
    }
    pub(super) fn handle(&mut self, call: &Call<'_>, now: u32, queue: &mut Broadcasts) -> Answer {
        match (call.service, call.body) {
            (service::REQUEST, [id] | [id, _]) => {
                let value =
                    Self::index(*id).map_or(super::codes::UNAVAILABLE, |i| self.value(i, now));
                Answer::Reply(call.ok(&[*id, value]))
            }
            (service::UPDATE, [id, value]) => {
                if Self::index(*id).is_none() || *value > 1 {
                    return Answer::Reply(call.ok(&[*id, super::codes::UNAVAILABLE]));
                }
                if !queue.push(Value::Group(*id, *value), now) {
                    return Answer::Reply(call.error(BridgeError::Busy));
                }
                // Do not publish a buffered pre-command observation as a new report.
                self.dirty &= !(1 << (*id - 1));
                Answer::Silent
            }
            _ => Answer::Silent,
        }
    }
    pub(super) fn clear_reports(&mut self) {
        self.dirty = 0;
    }
    pub(super) fn has_reports(&self) -> bool {
        self.dirty != 0
    }
    pub(super) fn next_report(&mut self, now: u32) -> Option<Reply> {
        while self.dirty != 0 {
            let i = self.dirty.trailing_zeros() as usize;
            let value = self.value(i, now);
            if self.dirty & (1 << i) != 0 {
                self.dirty &= !(1 << i);
                return Some(Reply::report(METHOD, &[i as u8 + 1, value]));
            }
        }
        None
    }
}
