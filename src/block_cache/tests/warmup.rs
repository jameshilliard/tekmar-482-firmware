use super::*;
use crate::tn4::tx::{Mode, Outcome, Sender};

fn id(number: u32, j: u16) -> [u8; 9] {
    let [a, b, c, _] = number.to_le_bytes();
    let [x, y] = j.to_le_bytes();
    [0, 0, 0x3f, a, b, c, x, y, 1]
}

fn offer(c: &mut Cache, p: usize, ms: u32) -> Option<[u8; 11]> {
    if !c.warm_due(p, ms) {
        return None;
    }
    let r = c.next_warm(p, ms)?;
    let s = Sender::new(&r, 0, Mode::Normal);
    assert_eq!(&s.body()[..4], &[0x2d, 0x70, 0, 11]);
    Some(s.body()[4..].try_into().unwrap())
}

#[test]
fn incomplete_wire_attempts_back_off_but_complete_silence_does_not_retransmit() {
    for terminal in [Outcome::Late, Outcome::NoAck, Outcome::Ack] {
        check(|c| {
            c.observe(0, &frame(message::MASTER_PRESENT, 31, &[]), 10, false);
            let req = offer(c, 0, 300).unwrap();
            c.warm_finished(0, 300, Some(Outcome::Late));
            assert!(offer(c, 0, 1299).is_none());
            assert_eq!(offer(c, 0, 1300), Some(req));
            c.warm_finished(0, 1300, Some(Outcome::EchoMismatch));
            assert!(offer(c, 0, 3299).is_none());
            assert_eq!(offer(c, 0, 3300), Some(req));
            c.warm_finished(0, 3300, Some(terminal));
            if terminal == Outcome::Late {
                // None of the bitmap attempts completed: only the known sender
                // still has its directed discovery pending.
                let directed = offer(c, 0, 4400).unwrap();
                assert_eq!(&directed[..7], &[0, 0, 1, 0, 0, 0, 64]);
                c.warm_finished(0, 4400, Some(Outcome::Ack));
                assert!(offer(c, 0, 5500).is_none());
            } else {
                assert!(offer(c, 0, 4400).is_none());
            }
            assert!(!c.warm_due(0, 30_000));
        });
    }
}

#[test]
fn reads_missing_blocks_once_even_if_all_requests_go_unanswered() {
    check(|c| {
        let observe = |c: &mut Cache, body: &[u8]| {
            c.observe(0, &frame(message::BLOCK_REPORT, 3, body), 1, false)
        };
        observe(c, &id(107201, 1234));
        observe(c, &[0x15, 0, 0]); // An empty support mask is still a reply.
        let mut seen = [false; 256];
        let mut discoveries = 0;
        for i in 1..1600 {
            let ms = i * 1010;
            if let Some(req) = offer(c, 0, ms) {
                c.warm_finished(0, ms, Some(Outcome::Ack));
                assert_eq!(req[2], 1);
                if req[0] == 0 {
                    assert_eq!(&req[3..7], &[255, 255, 255, 127]);
                    discoveries += 1;
                } else {
                    assert_eq!(&req[3..], &[4, 0, 0, 0, 0, 0, 0, 0]);
                    assert!(!core::mem::replace(&mut seen[usize::from(req[0])], true));
                }
            }
        }
        assert_eq!(discoveries, 1);
        assert!(seen[3] && seen[0x37] && seen[0xb0] && !seen[0x15] && !seen[0xff]);
        assert_eq!(c.state.used, 2); // No synthetic rows for silence or TX.
        assert!(!c.warm_due(0, 3_000_000));
        observe(c, &id(107201, 1234));
        assert!(!c.warm_due(0, 3_000_000));
    });
}

#[test]
fn parent_masks_and_confirmed_aliases_control_indexed_reads() {
    check(|c| {
        let loops = [1, 2];
        for (p, s) in [(0, 1u8), (1, 2)] {
            let mut f = frame(message::MASTER_PRESENT, 31, &loops);
            let mut h = u32::from_be_bytes(f[..4].try_into().unwrap());
            h ^= u32::from(1 ^ s) << tn4::SUBNET_SHIFT;
            f[..4].copy_from_slice(&h.to_be_bytes());
            c.observe(p, &f, 1, false);
        }
        for p in [0, 1] {
            c.observe(
                p,
                &frame(message::BLOCK_REPORT, 31, &id(104103, 1206)),
                1,
                false,
            );
        }
        c.observe(
            1,
            &frame(message::BLOCK_REPORT, 31, &[0x50, 0, 1, 0b1001]),
            2,
            false,
        );
        c.observe(
            1,
            &frame(message::BLOCK_REPORT, 31, &[0x4d, 0, 1, 3]),
            3,
            false,
        );
        let mut pump = Vec::<u8, 8>::new();
        let mut counters = Vec::<u8, 8>::new();
        for n in 1..1600 {
            let ms = n * 1010;
            for p in 0..2 {
                if let Some(req) = offer(c, p, ms) {
                    c.warm_finished(p, ms, Some(Outcome::Ack));
                    if req[0] != 0 {
                        assert_eq!(p, 0);
                        assert_eq!(&req[3..7], &[0, 0, 0, 64]); // node 31, not a thermostat slot
                        match req[0] {
                            0x4d => pump.push(req[7]).unwrap(),
                            0x48 => counters.push(req[7]).unwrap(),
                            0x50 => panic!("availability already reported via the confirmed alias"),
                            _ => {}
                        }
                    }
                }
            }
        }
        assert_eq!(&pump[..], &[0]);
        assert_eq!(&counters[..], &[0, 1]);
        assert!(!c.warm_due(0, 2_000_000));
        let extra = frame(message::BLOCK_REPORT, 31, &[0x50, 0, 1, 0b10000]);
        c.observe(1, &extra, 2_000_000, false);
        pump.clear();
        for n in 1..1000 {
            let ms = 2_000_000 + n * 1010;
            if let Some(req) = offer(c, 0, ms) {
                c.warm_finished(0, ms, Some(Outcome::Ack));
                if req[0] == 0x4d {
                    pump.push(req[7]).unwrap();
                }
            }
        }
        assert_eq!(&pump[..], &[4]);
        c.observe(1, &extra, 4_000_000, false);
        assert!(!c.warm_due(0, 4_001_000));
    });
}

#[test]
fn an_unsent_offer_is_reoffered_until_satisfied_or_retired() {
    check(|c| {
        c.observe(
            0,
            &frame(message::BLOCK_REPORT, 4, &id(105102, 1336)),
            5,
            false,
        );
        for n in 1..1400 {
            let ms = n * 1010;
            if let Some(req) = offer(c, 0, ms) {
                if req[0] == 0 {
                    c.warm_finished(0, ms, Some(Outcome::Ack));
                    continue;
                }
                assert!(c.warm_current(0));
                assert_eq!(offer(c, 0, ms + 10), Some(req)); // foreground took the unsent slot
                c.observe(
                    0,
                    &frame(message::BLOCK_REPORT, 4, &[req[0], 0, 1, 0]),
                    ms + 20,
                    false,
                );
                assert!(!c.warm_current(0));
                c.observe(
                    0,
                    &frame(message::TAKING_ADDRESS, 5, &[1, 4]),
                    ms + 21,
                    false,
                );
                let now = ms + 1000;
                let id = offer(c, 0, now).unwrap();
                assert_eq!(&id[..7], &[0, 0, 1, 16, 0, 0, 0]); // New address only.
                c.warm_finished(0, now, Some(Outcome::Ack));
                for later in 2..800 {
                    assert!(offer(c, 0, ms + 1000 * later).is_none());
                }
                return;
            }
        }
        panic!("no model-specific read");
    });
}
