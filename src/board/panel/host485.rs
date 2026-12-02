//! The three 485 alert contacts, polarity switches and host status indicators.
use super::{CLR, FIO0, FIO1, MASK, PIN, PINSEL0, PanelInputs, SET, now, read, write};

const CONTACTS: [(u32, u32); 3] = [(5, 7), (18, 12), (19, 15)];
const READY: u32 = 1 << 8;
const NETWORK: u32 = 1 << 30;
const ALERT_LEDS: [(usize, u32); 3] = [(FIO1, 1 << 19), (FIO0, 1 << 25), (FIO1, 1 << 17)];
const INPUTS: u32 = (1 << 5) | (1 << 7) | (1 << 12) | (1 << 15) | (1 << 18) | (1 << 19);
const OUTPUTS0: u32 = READY | NETWORK | ALERT_LEDS[1].1;
const OUTPUTS1: u32 = ALERT_LEDS[0].1 | ALERT_LEDS[2].1;
const PINSEL1: usize = PINSEL0 + 4;

fn sample() -> u8 {
    let levels = read(FIO0 + PIN);
    CONTACTS
        .iter()
        .enumerate()
        .fold(0, |bits, (i, (contact, polarity))| {
            bits | ((((levels >> contact) ^ (levels >> polarity)) & 1) as u8) << i
        })
}

fn show(bank: usize, bit: u32, on: bool) {
    write(bank + if on { CLR } else { SET }, bit);
}

pub(super) struct Panel {
    mux1: u32,
    dir0: u32,
    dir1: u32,
    contacts: PanelInputs,
    pending: u8,
    last_report: u32,
}

impl Panel {
    pub(super) fn init() -> Self {
        let mux1 = read(PINSEL1);
        let dir0 = read(FIO0);
        let dir1 = read(FIO1);
        // P0.14 and the Beagle reset/watchdog are not panel inputs/outputs here.
        for (reg, base) in [(PINSEL0, 0), (PINSEL1, 16)] {
            let mut mux = read(reg);
            for i in 0..16 {
                if (INPUTS | OUTPUTS0) & (1 << (i + base)) != 0 {
                    mux &= !(3 << (2 * i));
                }
            }
            write(reg, mux);
        }
        write(FIO0 + MASK, read(FIO0 + MASK) & !(INPUTS | OUTPUTS0));
        write(FIO1 + MASK, read(FIO1 + MASK) & !OUTPUTS1);
        write(FIO0 + SET, OUTPUTS0);
        write(FIO1 + SET, OUTPUTS1);
        write(FIO0, (dir0 & !INPUTS) | OUTPUTS0);
        write(FIO1, dir1 | OUTPUTS1);
        let initial = sample();
        let panel = Self {
            mux1,
            dir0,
            dir1,
            contacts: PanelInputs::new(now(), initial),
            pending: initial,
            last_report: now(),
        };
        panel.show_contacts();
        panel
    }

    fn show_contacts(&self) {
        for (i, (bank, bit)) in ALERT_LEDS.iter().enumerate() {
            show(*bank, *bit, self.contacts.stable() & (1 << i) != 0);
        }
    }

    pub(super) fn poll(&mut self, time: u32) {
        const REFRESH_US: u32 = 60_000_000;
        if let Some(changed) = self.contacts.sample(time, sample) {
            if changed != 0 {
                self.pending |= changed;
                self.show_contacts();
            }
            if time.wrapping_sub(self.last_report) >= REFRESH_US {
                self.pending = (1 << CONTACTS.len()) - 1;
                self.last_report = time;
            }
        }
    }

    pub(super) fn report(&mut self) -> Option<tekmar_tn4_firmware::trpc::Reply> {
        let channel = self.pending.trailing_zeros() as u8;
        let value = self.contact(channel)?;
        self.pending &= !(1 << channel);
        Some(tekmar_tn4_firmware::trpc::Reply::report(
            tekmar_tn4_firmware::tpck::host485::PrivateMethod::AlertInput as u32,
            &[channel, u8::from(value)],
        ))
    }

    pub(super) fn indicator(&self, system: bool, on: bool) {
        show(FIO0, if system { READY } else { NETWORK }, on);
    }

    pub(super) fn contact(&self, channel: u8) -> Option<bool> {
        (usize::from(channel) < CONTACTS.len())
            .then(|| self.contacts.stable() & (1 << channel) != 0)
    }

    pub(super) fn stop(&self) {
        write(
            FIO0,
            (read(FIO0) & !(INPUTS | OUTPUTS0)) | (self.dir0 & (INPUTS | OUTPUTS0)),
        );
        write(FIO1, (read(FIO1) & !OUTPUTS1) | (self.dir1 & OUTPUTS1));
        write(PINSEL1, self.mux1);
    }
}
