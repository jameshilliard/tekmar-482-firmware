//! One read-only pass per identified endpoint. Never allocate a list of missing rows.
use super::{Cache, Endpoint, Key, SLOTS};
use crate::inventory::BACKGROUND_REPLY_WINDOW_MS;
use crate::normal_read::{ALL_NODES, Query};
use crate::tn4::tx::{Outcome, Request};
#[path = "catalog.rs"]
mod catalog;

// Spread even successful reads on the slow field bus; examine at most one slot
// or candidate per work slice so a full table cannot stall capture servicing.
const READ_SPACING_MS: u32 = 250;
// Leave the line to peers for their immediate follow-up or reply burst.
const PEER_FIRST_MS: u32 = 250;
const WALK_SLICE_MS: u32 = 2;
const MAX_LINK_RETRIES: u8 = 2;

#[derive(Clone, Copy)]
enum Rule {
    One,
    Pair,
    Four,
    Sixteen,
    Pump,
    PairPump,
    Loop,
    Available(u8),
}

impl Rule {
    fn selector(self, cache: &Cache, path: Endpoint, n: u8) -> Option<u8> {
        let mask = match self {
            Self::One => return (n == 0).then_some(0),
            Self::Pair => return (n < 2).then_some(n),
            Self::Four => return (n < 4).then_some(n),
            Self::Sixteen => return (n < 16).then_some(n),
            Self::Pump => return [0, 129].get(usize::from(n)).copied(),
            Self::PairPump => return [0, 1, 129].get(usize::from(n)).copied(),
            Self::Loop => cache.routes.loop_mask(path),
            Self::Available(parent) => {
                let key = Key {
                    block: [parent, 0],
                    ..Key::identity(path)
                };
                cache
                    .entry(key)
                    .and_then(|i| cache.store.value(i))
                    .and_then(|(mask, bytes, _)| (mask & 1 != 0).then(|| bytes.first()).flatten())
                    .copied()
                    .unwrap_or(1)
            }
        };
        // n is the ordinal among set bits, not the wire selector.
        (0..8).filter(|i| mask & (1 << i) != 0).nth(usize::from(n))
    }
}

fn profile(mask: u8, bytes: &[u8]) -> Option<u8> {
    let id = bytes.first_chunk::<5>()?;
    if mask & 0x1f != 0x1f || id[3..5] == [0, 0] {
        return None;
    }
    catalog::IDENTITIES
        .iter()
        .find_map(|&[a, b, c, j, k, plan]| {
            (id[..3] == [a, b, c] && ([j, k] == [0; 2] || id[3..5] == [j, k])).then_some(plan)
        })
}

#[derive(Clone, Copy)]
pub(super) struct Walk {
    slot: u16,
    left: u16,
    plan: Option<u8>,
    item: u8,
    ordinal: u8,
    master: Option<u8>,
    fallback: Option<u8>,
    loops: u8,
    zero_seen: bool,
    zero_pending: bool,
    pending: Option<Key>, // node zero denotes an identity bitmap request
    sent: bool,
    retries: u8,
    last: u32,
    pub(super) peer_at: u32,
    delay: u16,
}

impl Walk {
    pub(super) const EMPTY: Self = Self {
        slot: 0,
        left: 0,
        plan: None,
        item: 0,
        ordinal: 0,
        master: None,
        fallback: None,
        loops: 0,
        zero_seen: false,
        zero_pending: false,
        pending: None,
        sent: false,
        retries: 0,
        last: 0,
        peer_at: 0,
        delay: 0,
    };
    pub(super) fn seen_zero(&mut self) {
        if !self.zero_seen {
            self.discover(0);
        }
    }
    pub(super) fn discover(&mut self, subnet: u8) {
        if subnet == 0 {
            self.zero_seen = true;
            self.zero_pending = true;
        } else {
            self.master = Some(subnet);
        }
    }
    pub(super) fn fallback(&mut self, subnet: u8) {
        if self.fallback.is_none() && subnet != 0 {
            self.fallback = Some(subnet);
            self.discover(subnet);
        }
    }
    pub(super) fn survey_loops(&mut self, direct: u8, loops: &[u8]) {
        self.loops = 0;
        for (i, &subnet) in loops.iter().enumerate() {
            if subnet != 0 && subnet != direct {
                self.loops |= 1 << i;
            }
        }
    }
    pub(super) fn invalidate(&mut self) {
        self.plan = None;
        self.item = 0;
        self.ordinal = 0;
        self.pending = None;
        self.sent = false;
        self.retries = 0;
    }
    fn next_slot(&mut self) {
        self.invalidate();
        self.slot = (self.slot + 1) % SLOTS as u16;
        self.left = self.left.saturating_sub(1);
    }
    fn pause(&mut self, ms: u32, delay: u32) {
        self.last = ms;
        self.delay = delay as u16;
    }
    pub(super) fn observed(&mut self, key: Key, ms: u32) {
        if self.pending == Some(key) {
            self.pending = None;
            self.retries = 0;
            if self.sent {
                self.sent = false;
                self.pause(ms, READ_SPACING_MS);
            }
        }
    }
}

impl Cache<'_> {
    pub(super) fn newly_available(&self, key: Key, mask: u8, body: &[u8]) -> bool {
        // Only reconsider a completed or bypassed dependency. An on-time answer
        // to our own parent read will be used later in this same pass.
        if !matches!(key.block, [0x35 | 0x50 | 0x5b | 0x97, 0])
            || mask & 1 == 0
            || self
                .state
                .walks
                .get(usize::from(key.port()))
                .is_some_and(|w| w.pending == Some(key))
        {
            return false;
        }
        let previous = self
            .entry(key)
            .and_then(|i| self.store.value(i))
            .and_then(|(m, b, _)| (m & 1 != 0).then(|| b.first()).flatten())
            .copied()
            .unwrap_or(1); // With no availability value only selector zero was probed.
        body.first().is_some_and(|bits| bits & !previous != 0)
    }

    pub(super) fn schedule_identity(&mut self, i: usize, path: Endpoint) {
        self.store.walk_flag(i, true);
        if let Some(w) = self.state.walks.get_mut(usize::from(path.port())) {
            w.left = SLOTS as u16;
            if usize::from(w.slot) == i {
                w.invalidate();
            }
        }
    }

    pub fn warm_due(&self, port: usize, ms: u32) -> bool {
        self.state.walks.get(port).is_some_and(|w| {
            (w.left != 0
                || w.master.is_some()
                || w.zero_pending
                || w.loops != 0
                || self.state.presence.probe_due(port)
                || w.pending.is_some())
                && ms.wrapping_sub(w.last) >= u32::from(w.delay)
                && ms.wrapping_sub(w.peer_at) >= PEER_FIRST_MS
        })
    }

    pub fn warm_quiet(&self, port: usize, ms: u32) -> bool {
        self.state
            .walks
            .get(port)
            .is_some_and(|w| ms.wrapping_sub(w.peer_at) >= PEER_FIRST_MS)
    }

    pub fn warm_current(&self, port: usize) -> bool {
        self.state
            .walks
            .get(port)
            .is_some_and(|w| w.pending.is_some() && !w.sent)
    }

    #[inline(never)]
    pub fn next_warm(&mut self, port: usize, ms: u32) -> Option<Request> {
        let mut w = *self.state.walks.get(port)?;
        if w.sent {
            w.sent = false;
            w.pending = None;
        }
        w.pause(ms, WALK_SLICE_MS);
        if w.pending.is_none() {
            w.pending = self.choose(port as u8, &mut w);
        }
        *self.state.walks.get_mut(port)? = w;
        let key = w.pending?;
        let nodes = key.node().checked_sub(1).map_or(ALL_NODES, |n| 1 << n);
        Query::new(key.subnet, nodes, key.block, u8::MAX, key.instance)?
            .background_frame(port as u8)
    }

    fn choose(&mut self, port: u8, w: &mut Walk) -> Option<Key> {
        if let Some(subnet) = w.master.or(w.zero_pending.then_some(0)).or_else(|| {
            self.routes
                .loops(usize::from(port))?
                .get(w.loops.trailing_zeros() as usize)
                .copied()
        }) {
            return Some(Key::identity(Endpoint::at(port, subnet, 0)));
        }
        if let Some(path) = self.state.presence.next_probe(port) {
            return Some(Key::identity(path));
        }
        if w.left == 0 {
            return None;
        }
        let i = usize::from(w.slot);
        let key = *self.store.keys.get(i)?;
        if !self.store.needs_walk(i) || key.port() != port {
            w.next_slot();
            return None;
        }
        let path = key.endpoint();
        let plan = w.plan.or_else(|| {
            let (mask, data, _) = self.store.value(i)?;
            profile(mask, data)
        });
        w.plan = plan;
        let Some(&(block, rule)) = plan
            .and_then(|p| catalog::PLANS.get(usize::from(p)))
            .and_then(|plan| plan.get(usize::from(w.item)))
        else {
            self.store.walk_flag(i, false);
            w.next_slot();
            return None;
        };
        let Some(instance) = rule.selector(self, path, w.ordinal) else {
            w.item += 1;
            w.ordinal = 0;
            return None;
        };
        let candidate = Key {
            block: [block, 0],
            instance,
            ..key
        };
        if self.entry(candidate).is_some() {
            w.ordinal += 1;
            return None;
        }
        Some(candidate)
    }

    pub fn warm_finished(&mut self, port: usize, ms: u32, outcome: Option<Outcome>) {
        if let Some(w) = self.state.walks.get_mut(port)
            && let Some(key) = w.pending
        {
            // NoAck still means a complete request. A truncated frame (or an
            // unavailable driver) did not ask the peer for anything.
            if !matches!(outcome, Some(Outcome::Ack | Outcome::NoAck))
                && w.retries < MAX_LINK_RETRIES
            {
                w.retries += 1;
                w.pause(ms, BACKGROUND_REPLY_WINDOW_MS * u32::from(w.retries));
                return;
            }
            w.retries = 0;
            if key.node() == 0 && matches!(outcome, Some(Outcome::Ack | Outcome::NoAck)) {
                self.state.presence.surveyed(port as u8, key.subnet);
            }
            if key.node() != 0 {
                // A directed identity read is independent of the catalog cursor.
                if key != Key::identity(key.endpoint()) {
                    w.ordinal += 1;
                }
            } else if key.subnet == 0 {
                w.zero_pending = false;
            } else if w.master == Some(key.subnet) {
                w.master = None;
            } else if let Some(loops) = self.routes.loops(port) {
                for (i, &subnet) in loops.iter().enumerate() {
                    if subnet == key.subnet {
                        w.loops &= !(1 << i);
                    }
                }
            }
            w.sent = true;
            w.pause(ms, BACKGROUND_REPLY_WINDOW_MS);
        }
    }
}
