//! Normal-mode broadcasts share one ordered queue, with one copy per line.
use crate::tn4::{message, tx::Request};

pub(super) const THA_CLOCK_BYTES: usize = 7;
const CLOCK_YEAR_BASE: u16 = 2000;
const HOUR_SHIFT: u8 = 3;

#[derive(Clone, Copy)]
pub(super) enum Value {
    Group(u8, u8),
    Outdoor(u16),
    RequestedOutdoor(u16),
    Clock([u8; 5]),
}

impl Value {
    pub(super) fn clock(body: &[u8]) -> Option<Self> {
        let &[
            lo,
            hi,
            month @ 1..=12,
            day @ 1..=31,
            weekday @ 1..=7,
            hour @ 0..=23,
            minute @ 0..=59,
        ] = body
        else {
            return None;
        };
        let year = u8::try_from(u16::from_le_bytes([lo, hi]).checked_sub(CLOCK_YEAR_BASE)?).ok()?;
        Some(Self::Clock([
            minute,
            weekday | hour << HOUR_SHIFT,
            month - 1,
            day - 1,
            year,
        ]))
    }

    fn replaces(self, old: Self) -> bool {
        match (self, old) {
            (Self::Group(a, _), Self::Group(b, _)) => a == b,
            (
                Self::Outdoor(_) | Self::RequestedOutdoor(_),
                Self::Outdoor(_) | Self::RequestedOutdoor(_),
            ) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Broadcast {
    value: Value,
    since: u32,
}

impl Broadcast {
    pub fn frame(self, port: u8) -> Option<Request> {
        match self.value {
            Value::Group(id, value) => {
                Request::gateway(port, message::SETPOINT_ENABLE_UPDATE, &[id, value])
            }
            Value::Clock([minute, time, month, day, year]) => Request::gateway(
                port,
                message::REAL_TIME_CLOCK_REPORT,
                &[minute, time, month, day, year],
            ),
            Value::Outdoor(word) | Value::RequestedOutdoor(word) => {
                let [lo, hi] = word.to_le_bytes();
                Request::gateway(port, message::OUTDOOR_TEMPERATURE_REPORT, &[lo, hi, lo, hi])
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Queued {
    send: Broadcast,
    ports: u8,
}

const CAPACITY: usize = 14; // twelve demand groups, outdoor temperature and one queued clock
const TTL: u32 = 10;

pub(super) struct Broadcasts {
    queue: [Queued; CAPACITY],
    len: usize,
}

impl Broadcasts {
    pub(super) const EMPTY: Self = Self {
        queue: [Queued {
            send: Broadcast {
                value: Value::Group(0, 0),
                since: 0,
            },
            ports: 0,
        }; CAPACITY],
        len: 0,
    };
    pub(super) fn push(&mut self, value: Value, now: u32) -> bool {
        if let Some(i) = self
            .queue
            .get(..self.len)
            .unwrap_or(&self.queue)
            .iter()
            .position(|q| value.replaces(q.send.value))
        {
            self.remove(i);
        }
        let Some(slot) = self.queue.get_mut(self.len) else {
            return false;
        };
        *slot = Queued {
            send: Broadcast { value, since: now },
            ports: (1 << super::PORTS) - 1,
        };
        self.len += 1;
        true
    }
    pub(super) fn is_empty(&self) -> bool {
        self.len == 0
    }
    fn remove(&mut self, i: usize) {
        if i >= self.len {
            return;
        }
        self.len -= 1;
        for j in i..self.len {
            let Some(next) = self.queue.get(j + 1).copied() else {
                break;
            };
            if let Some(slot) = self.queue.get_mut(j) {
                *slot = next;
            }
        }
    }
    pub(super) fn pending(&self, port: usize) -> bool {
        self.queue
            .get(..self.len)
            .unwrap_or(&self.queue)
            .iter()
            .any(|q| q.ports & (1 << port) != 0)
    }
    pub(super) fn stale(&self, port: usize, tx: Broadcast, now: u32) -> bool {
        now.wrapping_sub(tx.since) >= TTL
            || self
                .queue
                .get(..self.len)
                .unwrap_or(&self.queue)
                .iter()
                .any(|q| q.send.value.replaces(tx.value) && q.ports & (1 << port) != 0)
    }
    pub(super) fn take(&mut self, port: usize, now: u32) -> Option<Broadcast> {
        let mut i = 0;
        while i < self.len {
            let q = *self.queue.get(i)?;
            if now.wrapping_sub(q.send.since) >= TTL {
                self.remove(i);
            } else if q.ports & (1 << port) != 0 {
                let slot = self.queue.get_mut(i)?;
                slot.ports &= !(1 << port);
                if slot.ports == 0 {
                    self.remove(i);
                }
                return Some(q.send);
            } else {
                i += 1;
            }
        }
        None
    }

    pub(super) fn stale_outdoor(tx: Broadcast, source: &super::outdoor::Outdoor) -> bool {
        matches!(tx.value, Value::Outdoor(word) if !source.supplies(word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_queue_rejects_a_new_broadcast_without_losing_existing_work() {
        let mut queue = Broadcasts::EMPTY;
        for i in 0..CAPACITY {
            assert!(queue.push(Value::Clock([i as u8; 5]), 0));
        }
        assert!(!queue.push(Value::Clock([u8::MAX; 5]), 0));
        assert_eq!(queue.len, CAPACITY);
        for i in 0..CAPACITY {
            assert_eq!(
                queue.take(0, 0).unwrap().frame(0),
                Request::gateway(0, message::REAL_TIME_CLOCK_REPORT, &[i as u8; 5]),
            );
        }
    }
}
