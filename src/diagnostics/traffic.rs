//! Boot-lifetime tN4 link traffic. Reporting and serial queues never gate accounting.
use super::pack;
use crate::tn4::{self, HEADER_BYTES, LAST_PORT, NODE_MASK, PORT_COUNT, message, tx::Outcome};
use crate::trpc::{BridgeError, Call, Reply};

const CAPACITY: usize = 256;
const _: () = assert!(CAPACITY == u8::MAX as usize + 1);
const COUNT_BYTES: usize = 4 * size_of::<u64>();
type Path = [u8; 3];

#[derive(Clone, Copy, Default)]
struct Counts {
    rx: u64,
    ack: u64,
    no_ack: u64,
    failed: u64,
}

impl Counts {
    const ZERO: Self = Self {
        rx: 0,
        ack: 0,
        no_ack: 0,
        failed: 0,
    };
    fn tx(&mut self, outcome: Outcome) {
        let n = match outcome {
            Outcome::Ack => &mut self.ack,
            Outcome::NoAck => &mut self.no_ack,
            _ => &mut self.failed,
        };
        *n = n.saturating_add(1);
    }
    fn wire(self) -> [u8; COUNT_BYTES] {
        pack(&[[self.rx, self.ack, self.no_ack, self.failed]
            .map(u64::to_le_bytes)
            .as_flattened()])
    }
}

#[derive(Clone, Copy)]
struct Port {
    counts: Counts,
    invalid: u64,
    rx_untracked: u64,
    tx_unattributed: u64,
}

pub struct Traffic {
    ports: [Port; PORT_COUNT],
    // No deletions: compact open addressing and a stable enumeration order.
    paths: [[u8; 2]; CAPACITY],
    order: [u8; CAPACITY],
    counts: [Counts; CAPACITY],
    used: u16,
}

impl Traffic {
    pub const EMPTY: Self = Self {
        ports: [Port {
            counts: Counts::ZERO,
            invalid: 0,
            rx_untracked: 0,
            tx_unattributed: 0,
        }; PORT_COUNT],
        paths: [[0; 2]; CAPACITY],
        order: [0; CAPACITY],
        counts: [Counts::ZERO; CAPACITY],
        used: 0,
    };

    fn bucket([port, subnet, node]: Path) -> usize {
        usize::from(port.wrapping_mul(97) ^ subnet.rotate_left(3) ^ node.wrapping_mul(17))
    }
    fn key([p, s, n]: Path) -> [u8; 2] {
        [(p + 1) << 5 | n, s]
    }
    fn locate(&self, path: Path) -> Option<usize> {
        let mut i = Self::bucket(path);
        let key = Self::key(path);
        for _ in 0..CAPACITY {
            let old = self.paths.get(i)?;
            if old[0] == 0 || *old == key {
                return Some(i);
            }
            i = (i + 1) % CAPACITY;
        }
        None
    }
    fn index(&self, path: Path) -> Option<usize> {
        self.locate(path)
            .filter(|&i| self.paths.get(i) == Some(&Self::key(path)))
    }
    fn entry(&mut self, path: Path) -> Option<&mut Counts> {
        let i = self.locate(path)?;
        let slot = self.paths.get_mut(i)?;
        if slot[0] == 0 {
            *self.order.get_mut(usize::from(self.used))? = i as u8;
            *slot = Self::key(path);
            self.used += 1;
        }
        self.counts.get_mut(i)
    }
    pub fn received(&mut self, port: usize, body: &[u8]) {
        let Some(slot) = self.ports.get_mut(port) else {
            return;
        };
        let counts = &mut slot.counts;
        counts.rx = counts.rx.saturating_add(1);
        let path = header(body).map(|h| {
            [
                port as u8,
                (h >> tn4::SUBNET_SHIFT) as u8,
                (h >> tn4::NODE_SHIFT) as u8 & NODE_MASK,
            ]
        });
        if let Some(counts) = path.and_then(|p| self.entry(p)) {
            counts.rx = counts.rx.saturating_add(1);
        } else if let Some(slot) = self.ports.get_mut(port) {
            slot.rx_untracked = slot.rx_untracked.saturating_add(1);
        }
    }
    pub fn invalid(&mut self, port: usize) {
        if let Some(slot) = self.ports.get_mut(port) {
            slot.invalid = slot.invalid.saturating_add(1);
        }
    }
    pub fn transmitted(&mut self, port: usize, body: &[u8], outcome: Outcome) {
        let Some(slot) = self.ports.get_mut(port) else {
            return;
        };
        slot.counts.tx(outcome);
        if let Some(counts) = destination(body).and_then(|[s, n]| self.entry([port as u8, s, n])) {
            counts.tx(outcome);
        } else if let Some(slot) = self.ports.get_mut(port) {
            slot.tx_unattributed = slot.tx_unattributed.saturating_add(1);
        }
    }

    pub fn read(&self, call: &Call<'_>) -> Reply {
        match call.body {
            [] => call.ok(&pack::<4>(&[
                &(CAPACITY as u16).to_le_bytes(),
                &self.used.to_le_bytes(),
            ])),
            [p @ 0..=LAST_PORT] => {
                let Some(port) = self.ports.get(usize::from(*p)) else {
                    return call.error(BridgeError::InvalidRequest);
                };
                call.ok(&pack::<57>(&[
                    &[*p],
                    &port.counts.wire(),
                    &port.invalid.to_le_bytes(),
                    &port.rx_untracked.to_le_bytes(),
                    &port.tx_unattributed.to_le_bytes(),
                ]))
            }
            [lo, hi] => {
                let index = u16::from_le_bytes([*lo, *hi]);
                if index >= self.used {
                    return call.error(BridgeError::InvalidRequest);
                }
                let Some(&i) = self.order.get(usize::from(index)) else {
                    return call.error(BridgeError::InvalidRequest);
                };
                let i = usize::from(i);
                let (Some(&[route, subnet]), Some(counts)) =
                    (self.paths.get(i), self.counts.get(i))
                else {
                    return call.error(BridgeError::InvalidRequest);
                };
                call.ok(&pack::<37>(&[
                    call.body,
                    &[(route >> 5).saturating_sub(1), subnet, route & NODE_MASK],
                    &counts.wire(),
                ]))
            }
            &[port @ 0..=LAST_PORT, subnet, node @ 0..=NODE_MASK] => {
                let counts = self
                    .index([port, subnet, node])
                    .and_then(|i| self.counts.get(i).copied());
                call.ok(&pack::<36>(&[
                    call.body,
                    &[u8::from(counts.is_some())],
                    &counts.unwrap_or_default().wire(),
                ]))
            }
            _ => call.error(BridgeError::InvalidRequest),
        }
    }
}

fn header(body: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(
        body.get(..HEADER_BYTES)?.try_into().ok()?,
    ))
}
fn destination(body: &[u8]) -> Option<[u8; 2]> {
    message::single_destination(
        (header(body)? >> tn4::MESSAGE_SHIFT) & tn4::MESSAGE_MASK,
        &body[HEADER_BYTES..],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stage_target_accounting_uses_three_mask_octets_not_the_sender() {
        let mut t = Traffic::EMPTY;
        for id in [0x35f, 0x397, 0x39f, 0x3a7, 0x3af, 0x3b7, 0x3bf] {
            let mut body = [0, 0, 0, 0, 0xab, 0x83, 0, 0, 0x80];
            body[..4].copy_from_slice(&(id << 20 | 0x4001_26c5u32).to_be_bytes());
            t.transmitted(1, &body, Outcome::NoAck);
            body[6] = 1; // nodes 1 and 24, no individual link outcome
            t.transmitted(1, &body, Outcome::Ack);
            body[8] = 0;
            t.transmitted(1, &body, Outcome::ArbitrationLost);
            body[6] = 0;
            t.transmitted(1, &body, Outcome::Ack);
            assert_eq!(destination(&body[..8]), None);
        }
        assert_eq!(t.used, 2);
        assert_eq!(t.entry([1, 0xab, 24]).unwrap().no_ack, 7);
        assert_eq!(t.entry([1, 0xab, 1]).unwrap().failed, 7);
        assert_eq!(t.ports[1].tx_unattributed, 14);
        assert_eq!(t.ports[1].counts.ack, 14);
        assert_eq!(
            message::single_destination(0x2d7, &[0, 0, 9, 0, 0, 0, 0xc0]),
            Some([9, 31])
        );
        assert_eq!(
            message::single_destination(0x2d7, &[0, 0, 9, 0, 0, 0, 0x80]),
            None
        );
        assert_eq!(message::single_destination(0x367, &[9, 0, 1, 0, 0]), None);
    }
    #[test]
    fn sources_targets_and_unaddressed_frames_stay_distinct() {
        let mut t = Traffic::EMPTY;
        let rx = [0x76, 0xf4, 0x21, 0xc0]; // subnet 0x42, node 7
        let request = [0x6d, 0x70, 0, 7, 0, 0, 0x42, 0x40, 0, 0, 0];
        let update = [0x6d, 0xf0, 0, 4, 0x42, 7, 5, 0];
        t.received(3, &rx);
        t.invalid(3);
        t.transmitted(3, &request, Outcome::Ack);
        t.transmitted(3, &update, Outcome::NoAck);
        t.transmitted(3, &request, Outcome::ArbitrationLost);
        t.transmitted(3, &rx, Outcome::Ack);
        let p = &t.ports[3];
        assert_eq!(
            (
                p.counts.rx,
                p.invalid,
                p.counts.ack,
                p.counts.no_ack,
                p.counts.failed,
                p.tx_unattributed
            ),
            (1, 1, 2, 1, 1, 1)
        );
        let c = &t.counts[t.index([3, 0x42, 7]).unwrap()];
        assert_eq!((c.rx, c.ack, c.no_ack, c.failed), (1, 1, 1, 1));
        assert_eq!(t.used, 1);
    }
    #[test]
    fn full_registry_keeps_existing_counts_and_never_wraps() {
        let mut t = Traffic::EMPTY;
        for subnet in 0..=u8::MAX {
            assert!(t.entry([0, subnet, 1]).is_some());
        }
        assert!(t.entry([1, 0, 1]).is_none());
        t.received(1, &[0, 0, 0, 0]);
        assert_eq!(t.ports[1].rx_untracked, 1);
        let near_limit = u64::MAX - 1;
        let counts = Counts {
            rx: near_limit,
            ack: near_limit,
            no_ack: near_limit,
            failed: near_limit,
        };
        *t.entry([0, 0, 1]).unwrap() = counts;
        t.ports[0] = Port {
            counts,
            invalid: near_limit,
            rx_untracked: near_limit,
            tx_unattributed: near_limit,
        };
        let update = [0x6d, 0xf0, 0, 4, 0, 1, 5, 0]; // single target: 0:1
        for _ in 0..2 {
            t.received(0, &[0, 0, 0, 64]); // registered
            t.received(0, &[0, 0, 0, 128]); // no free directory slot
            t.invalid(0);
            for outcome in [Outcome::Ack, Outcome::NoAck, Outcome::ArbitrationLost] {
                t.transmitted(0, &update, outcome);
            }
            t.transmitted(0, &[0, 0, 0, 0], Outcome::NoAck); // no single target
        }
        let p = &t.ports[0];
        assert_eq!(p.counts.wire(), [0xff; COUNT_BYTES]);
        assert_eq!(
            [p.invalid, p.rx_untracked, p.tx_unattributed],
            [u64::MAX; 3]
        );
        assert_eq!(t.entry([0, 0, 1]).unwrap().wire(), [0xff; COUNT_BYTES]);
        assert_eq!(t.used as usize, CAPACITY);
    }
}
