//! Reacquire from ordinary TPCK frames. Only validated RX can change the TX rate.
use super::{
    lpc2146::{PCLK_HZ, uart0},
    read, write,
};
#[cfg(not(feature = "485"))]
pub(super) use tekmar_tn4_firmware::tpck::Decoder;
#[cfg(feature = "485")]
pub(super) use tekmar_tn4_firmware::tpck::host485::Host as Decoder;

const VENDOR_BAUD: u32 = 9_600;
const DIVISOR_CLOCK: u32 = uart0::CLOCKS_PER_BIT * VENDOR_BAUD;
const DEFAULT_DIVISOR: u32 = (PCLK_HZ + DIVISOR_CLOCK / 2) / DIVISOR_CLOCK;
const RX_QUIET_US: u32 = 16_000;
// Share the single divider under an output backlog; neither turn expires recovery.
const TX_TURN_US: u32 = 4 * RX_QUIET_US;
const TPCK_SOF_LOW_BITS: u32 = 2;

fn set_divisor(divisor: u32) {
    write(uart0::ACR, uart0::CLEAR_AUTOBAUD_FLAGS);
    write(uart0::LCR, uart0::FORMAT_8N1 | uart0::DLAB);
    write(uart0::DATA, divisor & u32::from(u8::MAX));
    write(uart0::DLM, divisor >> u8::BITS);
    write(uart0::LCR, uart0::FORMAT_8N1);
}

#[derive(Clone, Copy)]
enum Phase {
    Working,
    Drain,
    Measure(u32),
    Confirm { turn: u32, measured_frame: bool },
    Transmit(u32),
}

pub(super) struct Acquisition {
    phase: Phase,
    working: u32,
    candidate: Option<u32>,
    last_rx: Option<u32>,
    damaged: bool,
}

impl Acquisition {
    pub fn new() -> Self {
        set_divisor(DEFAULT_DIVISOR);
        Self {
            phase: Phase::Working,
            working: DEFAULT_DIVISOR,
            candidate: None,
            last_rx: None,
            damaged: false,
        }
    }

    pub fn can_transmit(&self) -> bool {
        matches!(self.phase, Phase::Working | Phase::Transmit(_))
    }

    pub fn measuring(&self) -> bool {
        matches!(self.phase, Phase::Measure(_))
    }

    pub fn activity(&mut self, now: u32) {
        self.last_rx = Some(now);
    }

    pub fn invalid(&mut self) {
        self.damaged = true;
    }

    pub fn accepted(&mut self) {
        if matches!(self.phase, Phase::Confirm { .. })
            && let Some(divisor) = self.candidate
        {
            self.working = divisor;
        }
        self.candidate = None;
        self.phase = Phase::Working;
        self.clear_activity();
    }

    fn clear_activity(&mut self) {
        self.last_rx = None;
        self.damaged = false;
    }

    pub fn sent(&mut self, now: u32, pending: bool) {
        if let Phase::Transmit(start) = self.phase
            && (!pending || now.wrapping_sub(start) >= TX_TURN_US)
        {
            self.phase = Phase::Drain;
        }
    }

    pub fn poll(
        &mut self,
        now: u32,
        parser: &mut Decoder,
        rx_low: bool,
        pending: bool,
        tx_idle: impl FnOnce() -> bool,
    ) {
        // Wrong-speed activity may produce no complete character in the FIFO.
        if rx_low {
            self.activity(now);
        }
        let quiet = self
            .last_rx
            .is_none_or(|t| now.wrapping_sub(t) >= RX_QUIET_US);
        let failed = self.last_rx.is_some() && quiet && (self.damaged || parser.idle());
        match self.phase {
            Phase::Working if failed => self.phase = Phase::Drain,
            Phase::Drain if quiet && tx_idle() => {
                parser.reset();
                self.clear_activity();
                if let Some(divisor) = self.candidate {
                    set_divisor(divisor);
                    self.phase = Phase::Confirm {
                        turn: now,
                        measured_frame: false,
                    };
                } else {
                    write(
                        uart0::ACR,
                        uart0::CLEAR_AUTOBAUD_FLAGS
                            | uart0::AUTOBAUD_START
                            | uart0::AUTOBAUD_MODE_1
                            | uart0::AUTOBAUD_RESTART,
                    );
                    self.phase = Phase::Measure(now);
                }
            }
            Phase::Drain if !quiet && pending => self.phase = Phase::Transmit(now),
            Phase::Measure(_) if read(uart0::ACR) & uart0::AUTOBAUD_START == 0 => {
                write(uart0::LCR, uart0::FORMAT_8N1 | uart0::DLAB);
                let measured = (read(uart0::DLM) << u8::BITS) | read(uart0::DATA);
                // SOF starts with two low bits. Hardware may measure 33 ticks for 32.
                let divisor = (measured / TPCK_SOF_LOW_BITS).clamp(1, u32::from(u16::MAX));
                set_divisor(divisor);
                self.candidate = Some(divisor);
                self.phase = Phase::Confirm {
                    turn: now,
                    measured_frame: true,
                };
                self.last_rx = Some(now);
                self.damaged = false;
                // Keep any real SOF captured by the receiver. Never synthesize
                // a header for a partially received command.
                parser.reset();
            }
            Phase::Confirm {
                turn,
                measured_frame: true,
            } if quiet => {
                // The measurement frame's damaged tail doesn't disprove its rate.
                self.phase = Phase::Confirm {
                    turn,
                    measured_frame: false,
                };
                self.clear_activity();
            }
            Phase::Confirm { .. } if failed => {
                self.candidate = None;
                set_divisor(self.working);
                self.switch_input(parser);
                self.phase = Phase::Drain;
            }
            Phase::Measure(turn) | Phase::Confirm { turn, .. }
                if pending
                    && (quiet && now.wrapping_sub(turn) >= RX_QUIET_US
                        || now.wrapping_sub(turn) >= TX_TURN_US) =>
            {
                // Never send even one UART byte at an unconfirmed divider.
                // Resume measuring (or testing the same candidate) after TX.
                set_divisor(self.working);
                self.switch_input(parser);
                self.phase = Phase::Transmit(now);
            }
            _ => {}
        }
    }

    fn switch_input(&mut self, parser: &mut Decoder) {
        write(uart0::FCR, uart0::FIFO_ENABLE | uart0::RESET_RX_FIFO);
        parser.reset();
        self.clear_activity();
    }
}
