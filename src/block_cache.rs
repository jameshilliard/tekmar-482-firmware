//! Volatile Normal-mode block evidence. Only peer reports establish values.
use crate::tn4::{self, NODE_MASK, PORT_COUNT, block, message};
use crate::trpc::{BridgeError, Call, Reply, method, service};

pub const SLOTS: usize = 320;
pub const INLINE: usize = 8; // one byte for each support-mask bit
const MAX_DATA: usize = tn4::PAYLOAD_MASK as usize - 3; // block ID and mask
const LONG_SLOTS: usize = 12;
const HISTORY: usize = 8;
pub(crate) const MAX_ROW: usize = 3 + 2 + 8 + 5 + 1 + MAX_DATA;
const TRUSTED: u8 = 0x80;
const TOMBSTONE: u8 = 1; // occupied route codes start at 0x20
const STATS: u8 = 0;
const ROW: u8 = 1;
const AUDIT: u8 = 2;
const RESET: u8 = 3;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Key {
    route: u8,
    subnet: u8,
    block: [u8; 2],
    instance: u8,
}

impl Key {
    fn port(self) -> u8 {
        (self.route >> 5).saturating_sub(1)
    }
    fn node(self) -> u8 {
        self.route & NODE_MASK
    }
    fn address(self) -> [u8; 5] {
        let [lo, hi] = self.block;
        [self.port(), self.subnet, self.node(), lo, hi]
    }
    fn hash(self) -> usize {
        let mixed = u32::from(u16::from_le_bytes(self.block)).wrapping_mul(0x9e37_79b1)
            ^ u32::from(self.route).wrapping_mul(0x85eb_ca77)
            ^ u32::from(self.subnet).wrapping_mul(0xc2b2_ae3d)
            ^ u32::from(self.instance).wrapping_mul(0x27d4_eb2d);
        (mixed >> 16) as usize % SLOTS
    }
}

fn selector_mask(block: u16) -> u8 {
    match block {
        0x38..=0x3b => 7, // schedule ID shares the byte with flags
        0x3c
        | 0x3d
        | 0x43..=0x49
        | 0x4d
        | 0x5a
        | 0x7a
        | 0x7b
        | 0x8b..=0x92
        | 0x98
        | 0xc5..=0xcf
        | 0xd1
        | 0xd2 => u8::MAX,
        _ => 0,
    }
}

#[derive(Clone, Copy)]
pub struct Slot {
    key: Key,
    len_flags: u8,
    mask: u8,
    tail: u8, // one-based index; short blocks need no extension storage
}
impl Slot {
    pub const EMPTY: Self = Self {
        key: Key {
            route: 0,
            subnet: 0,
            block: [0; 2],
            instance: 0,
        },
        len_flags: 0,
        mask: 0,
        tail: 0,
    };
    fn len(self) -> usize {
        usize::from(self.len_flags & !TRUSTED)
    }
}

#[derive(Clone, Copy, Default)]
struct Read {
    nodes: u32,
    at: u32,
    block: u16,
    subnet: u8,
    instance: u8,
}

#[derive(Clone, Copy, Default)]
struct Evidence {
    key: Key,
    time: u32,
    changed: u8,
    before: [u8; INLINE],
    after: [u8; INLINE],
}

pub struct State {
    tails: [[u8; MAX_DATA - INLINE]; LONG_SLOTS],
    used_tails: u16,
    reads: [Read; PORT_COUNT],
    history: [Evidence; HISTORY],
    next: usize,
    pub subscribed: bool,
    pub reset_notice: bool,
    used: u16,
    generation: u64,
    discoveries: u64,
    missed: u64,
    clean_ports: u8,
    masters: [Option<u8>; PORT_COUNT],
}

impl State {
    pub const EMPTY: Self = Self {
        tails: [[0; MAX_DATA - INLINE]; LONG_SLOTS],
        used_tails: 0,
        reads: [Read {
            nodes: 0,
            at: 0,
            block: 0,
            subnet: 0,
            instance: 0,
        }; PORT_COUNT],
        history: [Evidence {
            key: Slot::EMPTY.key,
            time: 0,
            changed: 0,
            before: [0; INLINE],
            after: [0; INLINE],
        }; HISTORY],
        next: 0,
        subscribed: false,
        reset_notice: false,
        used: 0,
        generation: 0,
        discoveries: 0,
        missed: 0,
        clean_ports: 0,
        masters: [None; PORT_COUNT],
    };
}

// Keep the index, short values and extension/evidence storage in separate RAM banks.
pub struct Cache<'a> {
    pub slots: &'a mut [Slot; SLOTS],
    pub short: &'a mut [[u8; INLINE]; SLOTS],
    pub state: &'a mut State,
}

fn logical(mask: u8, data: &[u8], len: usize) -> [u8; INLINE] {
    let positional = matches!(
        block::report_layout(mask, len),
        Some(block::ReportLayout::Positional)
    );
    let mut slots = [0; INLINE];
    let mut packed = 0;
    for (i, out) in slots.iter_mut().enumerate() {
        if mask & (1 << i) != 0 {
            *out = data
                .get(if positional { i } else { packed })
                .copied()
                .unwrap_or(0);
            packed += 1;
        }
    }
    slots
}

impl Cache<'_> {
    // Linear probing never loses an existing key on overflow or deletion.
    fn locate(&self, key: Key) -> Option<usize> {
        let mut at = key.hash();
        let mut vacant = None;
        for _ in 0..SLOTS {
            let old = self.slots.get(at)?.key;
            if old == key {
                return Some(at);
            }
            if old.route == 0 {
                return vacant.or(Some(at));
            }
            if old.route == TOMBSTONE && vacant.is_none() {
                vacant = Some(at);
            }
            at += 1;
            if at == SLOTS {
                at = 0;
            }
        }
        vacant
    }

    fn forget(&mut self, port: u8, address: Option<(u8, u8)>) {
        for slot in self.slots.iter_mut() {
            let k = slot.key;
            if k.route > TOMBSTONE
                && k.port() == port
                && address.is_none_or(|a| a == (k.subnet, k.node()))
            {
                if slot.tail != 0 {
                    self.state.used_tails &= !(1 << (slot.tail - 1));
                }
                slot.key.route = TOMBSTONE;
                self.state.used = self.state.used.saturating_sub(1);
                self.state.reset_notice = true;
                self.state.generation = self.state.generation.saturating_add(1);
            }
        }
        if let Some(read) = self.state.reads.get_mut(usize::from(port)) {
            read.nodes = 0;
        }
    }

    pub fn reset(&mut self) {
        self.slots.fill(Slot::EMPTY);
        self.state.used_tails = 0;
        self.state.used = 0;
        self.state.masters.fill(None);
        self.state.reads.fill(Read::default());
        self.state.clean_ports = 0;
        self.state.reset_notice = true;
        self.state.subscribed = false;
        self.state.generation = self.state.generation.saturating_add(1);
    }

    pub fn gap(&mut self, port: usize) {
        let Some(read) = self.state.reads.get_mut(port) else {
            return;
        };
        read.nodes = 0;
        if self.state.clean_ports & (1 << port) == 0 {
            return;
        }
        self.state.clean_ports &= !(1 << port);
        for slot in self
            .slots
            .iter_mut()
            .filter(|s| usize::from(s.key.port()) == port)
        {
            slot.len_flags &= !TRUSTED;
        }
    }

    pub fn expire(&mut self, ms: u32) {
        for r in &mut self.state.reads {
            if ms.wrapping_sub(r.at) >= crate::normal_read::WINDOW_MS {
                r.nodes = 0;
            }
        }
    }

    /// Record a completed local request/update, or a validated peer frame. No I/O.
    #[inline(never)]
    pub fn observe(&mut self, port: usize, frame: &[u8], ms: u32, local: bool) -> Option<usize> {
        let (bytes, data) = frame.split_first_chunk::<4>()?;
        let header = u32::from_be_bytes(*bytes);
        if data.len() != (header as usize & usize::from(tn4::PAYLOAD_MASK)) {
            return None;
        }
        let subnet = (header >> tn4::SUBNET_SHIFT) as u8;
        let node = (header >> tn4::NODE_SHIFT) as u8 & NODE_MASK;
        let method = (header >> tn4::MESSAGE_SHIFT) & tn4::MESSAGE_MASK;
        let read = self.state.reads.get_mut(port)?;
        match (method, data) {
            (message::BLOCK_REQUEST, [lo, hi, dest, a, b, c, d, arg @ ..]) => {
                read.nodes = 0;
                let block = u16::from_le_bytes([*lo, *hi]);
                let mask = selector_mask(block);
                let value = match arg {
                    [] if mask == 0 => 0,
                    [x, 0, 0, 0] => *x,
                    [x] if mask == 0 || matches!(block, 0x8b..=0x92 | 0x98) => *x,
                    [x, 0] if matches!(block, 0x43 | 0x44) => *x,
                    _ => return None,
                };
                if value & !mask == 0 {
                    *read = Read {
                        nodes: u32::from_le_bytes([*a, *b, *c, *d]),
                        at: ms,
                        block,
                        subnet: *dest,
                        instance: value,
                    };
                }
            }
            (message::BLOCK_UPDATE, _) => {
                if let Some(update) = block::Update::parse(data) {
                    for s in self.slots.iter_mut().filter(|s| {
                        s.key.node() == update.node & NODE_MASK
                            && s.key.subnet == update.subnet
                            && s.key.block == update.block
                    }) {
                        s.len_flags &= !TRUSTED;
                    }
                }
            }
            (message::TAKING_ADDRESS, [old_subnet, old_node, ..]) if !local => {
                self.forget(port as u8, Some((*old_subnet, *old_node & NODE_MASK)));
                self.forget(port as u8, Some((subnet, node)));
            }
            (message::MASTER_PRESENT, _) if !local => {
                if self
                    .state
                    .masters
                    .get_mut(port)?
                    .replace(subnet)
                    .is_some_and(|old| old != subnet)
                {
                    self.forget(port as u8, None);
                }
            }
            (message::BLOCK_REPORT, [lo, hi, mask, body @ ..]) if !local => {
                let block = u16::from_le_bytes([*lo, *hi]);
                let select = selector_mask(block);
                if block::report_layout(*mask, body.len()).is_none() || select != 0 && mask & 1 == 0
                {
                    self.gap(port);
                    self.state.missed = self.state.missed.saturating_add(1);
                    return None;
                }
                let key = Key {
                    route: ((port as u8 + 1) << 5) | node,
                    subnet,
                    block: [*lo, *hi],
                    instance: body.first().copied().unwrap_or(0) & select,
                };
                let bit = node.checked_sub(1).map_or(0, |n| 1u32 << n);
                let asked = read.nodes & bit != 0
                    && read.block == block
                    && read.subnet == subnet
                    && read.instance == key.instance
                    && ms.wrapping_sub(read.at) < crate::normal_read::WINDOW_MS;
                if asked {
                    read.nodes &= !bit;
                }
                return self.save(key, *mask, body, asked, ms);
            }
            _ => {}
        }
        None
    }

    #[inline(never)]
    fn save(&mut self, key: Key, mask: u8, data: &[u8], asked: bool, ms: u32) -> Option<usize> {
        let Some(mut i) = self.locate(key) else {
            self.state.missed = self.state.missed.saturating_add(1);
            return None;
        };
        let old = *self.slots.get(i)?;
        let exists = old.key == key;
        let size = data.len().min(INLINE);
        let (short, extra) = data.split_at_checked(size)?;
        let old_short = self.short.get(i)?;
        let old_tail = old
            .tail
            .checked_sub(1)
            .and_then(|n| self.state.tails.get(usize::from(n)));
        self.state.clean_ports |= 1 << key.port();
        if exists
            && old.mask == mask
            && old.len() == data.len()
            && old_short.get(..size) == Some(short)
            && (extra.is_empty() || old_tail.and_then(|v| v.get(..extra.len())) == Some(extra))
        {
            self.slots.get_mut(i)?.len_flags |= TRUSTED;
            return None;
        }
        let before = logical(old.mask, old_short, old.len());
        let after = logical(mask, short, data.len());
        let mut changed = 0;
        for (j, (a, b)) in before.iter().zip(after).enumerate() {
            if *a != b {
                changed |= 1 << j;
            }
        }
        changed &= old.mask & mask;
        let replaced = exists && key.block == [block::DEVICE_INFO, 0] && changed != 0;
        if replaced {
            self.forget(key.port(), Some((key.subnet, key.node())));
            i = self.locate(key)?;
        }
        let mut tail = if exists && !replaced { old.tail } else { 0 };
        if !extra.is_empty() {
            if tail == 0 {
                let n = (!self.state.used_tails).trailing_zeros() as usize;
                if n >= LONG_SLOTS {
                    // Do not keep a known-stale value as if it were still current.
                    if exists && !replaced {
                        self.slots.get_mut(i)?.key.route = TOMBSTONE;
                        self.state.used = self.state.used.saturating_sub(1);
                        self.state.generation = self.state.generation.saturating_add(1);
                        self.state.reset_notice = true;
                    }
                    self.state.missed = self.state.missed.saturating_add(1);
                    return None;
                }
                self.state.used_tails |= 1 << n;
                tail = n as u8 + 1;
            }
            self.state
                .tails
                .get_mut(usize::from(tail - 1))?
                .get_mut(..extra.len())?
                .copy_from_slice(extra);
        } else if tail != 0 {
            self.state.used_tails &= !(1 << (tail - 1));
            tail = 0;
        }
        self.short
            .get_mut(i)?
            .get_mut(..size)?
            .copy_from_slice(short);
        *self.slots.get_mut(i)? = Slot {
            key,
            mask,
            tail,
            len_flags: data.len() as u8 | TRUSTED,
        };
        if !exists || replaced {
            self.state.used += 1;
        }
        self.state.generation = self.state.generation.saturating_add(1);
        if exists
            && !replaced
            && old.len_flags & TRUSTED != 0
            && asked
            && mask == old.mask
            && changed != 0
        {
            let next = self.state.next;
            *self.state.history.get_mut(next)? = Evidence {
                key,
                time: ms,
                changed,
                before,
                after,
            };
            self.state.next = (next + 1) % HISTORY;
            self.state.discoveries = self.state.discoveries.saturating_add(1);
        }
        Some(i)
    }

    #[inline(never)]
    pub fn row(&self, mut reply: Reply, i: usize) -> Reply {
        if let Some(s) = self.slots.get(i)
            && s.key.route > TOMBSTONE
        {
            reply.append(&(i as u16).to_le_bytes());
            reply.append(&self.state.generation.to_le_bytes());
            reply.append(&s.key.address());
            reply.append(&[s.mask]);
            if let Some(body) = self.short.get(i).and_then(|b| b.get(..s.len().min(INLINE))) {
                reply.append(body);
            }
            if let Some(extra) = s
                .tail
                .checked_sub(1)
                .and_then(|t| self.state.tails.get(usize::from(t)))
                .and_then(|b| b.get(..s.len().saturating_sub(INLINE)))
            {
                reply.append(extra);
            }
        }
        reply
    }

    pub fn notify(&self, i: usize) -> Reply {
        self.row(Reply::report(method::NORMAL_BLOCK_CACHE, &[ROW]), i)
    }
    pub fn reset_report(&self) -> Reply {
        Reply::report(method::NORMAL_BLOCK_CACHE, &[RESET])
    }
    #[inline(never)]
    pub fn handle(&mut self, call: &Call<'_>) -> Reply {
        match (call.service, call.body) {
            (service::REQUEST, []) => {
                let mut r = call.ok(&[STATS]);
                for n in [SLOTS as u16, self.state.used] {
                    r.append(&n.to_le_bytes());
                }
                for n in [
                    self.state.generation,
                    self.state.missed,
                    self.state.discoveries,
                ] {
                    r.append(&n.to_le_bytes());
                }
                r.append(&[HISTORY as u8, u8::from(self.state.subscribed)]);
                r
            }
            (service::REQUEST, [ROW, a, b]) => {
                let start = usize::from(u16::from_le_bytes([*a, *b]));
                let mut i = start;
                while self.slots.get(i).is_some_and(|s| s.key.route <= TOMBSTONE) {
                    i += 1;
                }
                self.row(call.ok(call.body), i)
            }
            (service::REQUEST, [AUDIT, age]) if usize::from(*age) < HISTORY => {
                let mut r = call.ok(call.body);
                if u64::from(*age) < self.state.discoveries
                    && let Some(e) = self
                        .state
                        .history
                        .get((self.state.next + HISTORY - 1 - usize::from(*age)) % HISTORY)
                {
                    r.append(&(self.state.discoveries - u64::from(*age)).to_le_bytes());
                    r.append(&e.time.to_le_bytes());
                    r.append(&e.key.address());
                    r.append(&[e.key.instance, e.changed]);
                    r.append(&e.before);
                    r.append(&e.after);
                }
                r
            }
            (service::UPDATE, [on @ 0..=1]) => {
                self.state.subscribed = *on != 0;
                call.ok(call.body)
            }
            _ => call.error(BridgeError::InvalidRequest),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heapless::Vec;

    fn frame(method: u32, node: u8, payload: &[u8]) -> Vec<u8, { tn4::MAX_BYTES }> {
        let header = (method << tn4::MESSAGE_SHIFT)
            | (1 << tn4::SUBNET_SHIFT)
            | (u32::from(node) << tn4::NODE_SHIFT)
            | payload.len() as u32;
        let mut v = Vec::from_slice(&header.to_be_bytes()).unwrap();
        v.extend_from_slice(payload).unwrap();
        v
    }
    const READ: &[u8] = &[0x14, 0, 1, 2, 0, 0, 0];
    fn check(f: impl FnOnce(&mut Cache)) {
        let mut state = State::EMPTY;
        f(&mut Cache {
            slots: &mut [Slot::EMPTY; SLOTS],
            short: &mut [[0; INLINE]; SLOTS],
            state: &mut state,
        });
    }
    #[test]
    fn only_a_matching_read_finding_a_supported_change_is_evidence() {
        check(|c| {
            let r = |b: &[u8]| frame(message::BLOCK_REPORT, 2, b);
            let read = frame(message::BLOCK_REQUEST, 0, READ);
            let original = r(&[0x14, 0, 2, 0xfe, 0]);
            c.observe(0, &read, 5, true);
            c.observe(0, &original, 20, false).unwrap(); // first read: baseline
            c.observe(0, &read, 100, true);
            c.observe(0, &r(&[0x14, 0, 2, 0]), 200, false).unwrap(); // compact, same units
            assert_eq!(c.state.discoveries, 0);
            c.observe(0, &read, 300, false); // another observer's read on the same line
            let slot = c.observe(0, &r(&[0x14, 0, 2, 1]), 400, false).unwrap();
            assert_eq!(c.state.discoveries, 1);
            let e = c.state.history[0];
            assert_eq!((e.changed, e.before[1], e.after[1], e.time), (2, 0, 1, 400));
            let record = c.handle(&Call {
                method: method::NORMAL_BLOCK_CACHE,
                service: service::REQUEST,
                body: &[AUDIT, 0],
            });
            assert_eq!(&record.payload()[5..7], &[AUDIT, 0]);
            let bytes = &record.payload()[7..];
            assert_eq!(&bytes[..8], &[1, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(&bytes[8..19], &[0x90, 1, 0, 0, 0, 1, 2, 0x14, 0, 0, 2]);
            assert_eq!(
                (&bytes[19..27], &bytes[27..35]),
                (&[0; 8][..], &[0, 1, 0, 0, 0, 0, 0, 0][..])
            );
            assert_eq!(&c.notify(slot).payload()[16..], &[0, 1, 2, 0x14, 0, 2, 1]);
            c.observe(0, &original, 450, false); // pending read was consumed
            c.observe(1, &read, 500, true);
            c.observe(0, &r(&[0x14, 0, 2, 1]), 600, false);
            assert_eq!(c.state.discoveries, 1);
            c.observe(0, &read, 700, true);
            c.expire(11000);
            c.observe(0, &original, 12000, false);
            assert_eq!(c.state.discoveries, 1);
        });
    }
    #[test]
    fn indexed_instances_and_unknown_extended_blocks_round_trip_without_aliasing() {
        check(|c| {
            let mut data = [0xa5; 63];
            data[..3].copy_from_slice(&[0xfe, 0xcd, 0xff]);
            let i = c
                .observe(2, &frame(message::BLOCK_REPORT, 6, &data), 0, false)
                .unwrap();
            assert_eq!(&c.notify(i).payload()[19..], &data);
            let reply = c.handle(&Call {
                method: method::NORMAL_BLOCK_CACHE,
                service: service::REQUEST,
                body: &[ROW, 0, 0],
            });
            assert_eq!(&reply.payload()[5..8], &[ROW, 0, 0]);
            assert_eq!(&reply.payload()[21..], &data);
            for (stamp, idx) in [0x81, 0, 0x81].into_iter().enumerate() {
                c.observe(
                    2,
                    &frame(message::BLOCK_REPORT, 6, &[0x44, 0, 7, idx, stamp as u8, 0]),
                    0,
                    false,
                );
            }
            c.observe(
                2,
                &frame(message::BLOCK_REPORT, 6, &[0x44, 0, 2, 5]),
                2,
                false,
            );
            assert_eq!(
                (c.state.used, c.state.missed, c.state.discoveries),
                (3, 1, 0)
            );
            c.reset();
            assert_eq!((c.state.used, c.state.used_tails), (0, 0));
        });
    }
    #[test]
    fn writes_loss_and_address_moves_do_not_become_silent_edits() {
        check(|c| {
            let read = frame(message::BLOCK_REQUEST, 0, READ);
            let before = frame(message::BLOCK_REPORT, 2, &[0x14, 0, 2, 0]);
            let after = frame(message::BLOCK_REPORT, 2, &[0x14, 0, 2, 1]);
            c.observe(0, &before, 0, false);
            c.observe(
                0,
                &frame(message::BLOCK_UPDATE, 0, &[1, 2, 0x14, 0, 1]),
                1,
                true,
            );
            c.observe(0, &read, 2, true);
            c.observe(0, &after, 3, false);
            c.gap(0);
            c.observe(0, &read, 4, true);
            c.observe(0, &before, 5, false);
            c.observe(0, &frame(message::TAKING_ADDRESS, 3, &[1, 2]), 6, false);
            assert_eq!((c.state.used, c.state.discoveries), (0, 0));
            c.observe(0, &after, 7, true);
            assert_eq!(c.state.used, 0);
        });
    }
    #[test]
    fn full_table_keeps_existing_values_and_reuses_retired_slots() {
        check(|c| {
            let put = |c: &mut Cache, id: u16, node| {
                let [a, b] = id.to_le_bytes();
                c.observe(
                    0,
                    &frame(message::BLOCK_REPORT, node, &[a, b, 1, 42]),
                    0,
                    false,
                )
            };
            for n in 0..SLOTS {
                assert!(put(c, 0x100 + n as u16, 1).is_some());
            }
            assert!(put(c, 0xf100, 2).is_none());
            assert_eq!((usize::from(c.state.used), c.state.missed), (SLOTS, 1));
            assert!(put(c, 0x100, 1).is_none());
            assert_eq!(c.state.missed, 1);
            c.forget(0, Some((1, 1)));
            assert!(c.state.reset_notice);
            assert!(put(c, 0xf100, 2).is_some());
            assert_eq!(c.state.used, 1);
        });
    }
}
