//! UART management on the 485, from flash or SRAM. No tN4 or panel outputs.
use super::{
    PCONP,
    baud::Acquisition,
    enter_isp,
    lpc2146::{PRESCALE_MICROSECONDS, gpio, timer, uart0},
    read, write,
};
use embassy_futures::yield_now;
use heapless::Deque;
use tekmar_482_firmware::{
    tpck::{
        Encoder, Header, TRPC,
        host485::{Host, Input, PrivateAction, classify},
    },
    trpc::{AfterDrain, Reply},
};

const REPLY_SLOTS: usize = 4;
const TIMER_EXTERNAL_MATCH: usize = 0x3c;
const MATCH_OUTPUT_LEVELS: u32 = 0x0f;

struct BaudInputs {
    pin_register: usize,
    saved_mask: Option<u32>,
    timer_power: u32,
}

impl BaudInputs {
    fn start() -> Self {
        // Sample RXD0 through the GPIO bank already selected by the bootloader.
        // Do not switch banks or change GPIO directions or output latches.
        let (pin_register, saved_mask) = if read(gpio::SYSTEM_CONTROLS) & gpio::FAST_PORT0 != 0 {
            let mask = read(gpio::FIO0 + gpio::MASK);
            write(gpio::FIO0 + gpio::MASK, mask & !gpio::RXD0);
            (gpio::FIO0 + gpio::PIN, Some(mask))
        } else {
            (gpio::IO0PIN, None)
        };
        let power = read(PCONP);
        write(PCONP, power | timer::TIMER0_POWER);
        let t = timer::TIMER0;
        write(t + timer::CONTROL, timer::RESET);
        write(t + timer::MATCH_CONTROL, 0);
        // EMR actions are independent of MCR. Leave MAT levels as found.
        let emr = t + TIMER_EXTERNAL_MATCH;
        write(emr, read(emr) & MATCH_OUTPUT_LEVELS);
        write(t + timer::CAPTURE_CONTROL, 0);
        write(t + timer::COUNT_CONTROL, 0);
        write(t + timer::PRESCALE, PRESCALE_MICROSECONDS);
        write(t + timer::CONTROL, timer::ENABLE);
        Self {
            pin_register,
            saved_mask,
            timer_power: power & timer::TIMER0_POWER,
        }
    }

    fn stop(self) {
        write(timer::TIMER0 + timer::CONTROL, 0);
        write(
            PCONP,
            (read(PCONP) & !timer::TIMER0_POWER) | self.timer_power,
        );
        if let Some(mask) = self.saved_mask {
            write(gpio::FIO0 + gpio::MASK, mask);
        }
    }
}

fn dispatch(input: Input<'_>) -> Option<(Header, Reply)> {
    let header = input.reply_header();
    let reply = match input {
        Input::Gateway(call) => call.uart_management()?,
        Input::Private(call) => match call.handle(|_| None)? {
            PrivateAction::Reply(reply) => reply,
            PrivateAction::Indicator { .. } => return None,
        },
        // The management image must never energize a line or factory output.
        Input::Native { .. } | Input::SignalTest(_) => return None,
    };
    Some((header, reply))
}

type ReplyQueue = Deque<(Header, Reply), REPLY_SLOTS>;
pub(crate) struct BootResources(&'static mut ReplyQueue);

impl BootResources {
    /// # Safety
    /// Only reset may take ownership of the reply storage, once.
    pub(crate) unsafe fn from_reset() -> Self {
        static mut REPLIES: ReplyQueue = ReplyQueue::new();
        Self(unsafe { crate::reset_resource(&raw mut REPLIES) })
    }
}

pub(crate) async fn run(BootResources(replies): BootResources) -> ! {
    let inputs = BaudInputs::start();
    let mut baud = Acquisition::new();
    let mut host = Host::default();
    let mut encoder = Encoder::EMPTY;
    let mut handoff = false;
    let mut discard_rx = false;
    loop {
        let now = read(timer::TIMER0 + timer::COUNTER);
        let status = read(uart0::LSR);
        if status & uart0::RX_ERRORS != 0 {
            baud.activity(now);
            baud.invalid();
            discard_rx |= status & uart0::RX_READY != 0;
            host.reset();
        }
        if !handoff && !baud.measuring() && !replies.is_full() && status & uart0::RX_READY != 0 {
            let b = read(uart0::DATA) as u8;
            baud.activity(now);
            if !core::mem::take(&mut discard_rx)
                && let Some(packet) = host.push(b, |_| baud.invalid())
            {
                // Confirm even a valid frame whose application method is unknown.
                baud.accepted();
                if let Some((header, r)) = classify(packet).and_then(dispatch) {
                    handoff = matches!(r.after_drain, AfterDrain::EnterRom);
                    let _ = replies.push_back((header, r)); // space checked before reading
                }
            }
        }
        if !handoff {
            baud.poll(
                now,
                &mut host,
                read(inputs.pin_register) & gpio::RXD0 == 0,
                !replies.is_empty(),
                || !encoder.started() && status & (uart0::TEMT | uart0::RX_READY) == uart0::TEMT,
            );
        }
        if (baud.can_transmit() || encoder.started())
            && status & uart0::THRE != 0
            && let Some((header, reply)) = replies.front()
        {
            if !encoder.started() {
                encoder.set_header(*header);
            }
            let _ = encoder.write(TRPC, reply.payload(), uart0::FIFO_BYTES, |b| {
                write(uart0::DATA, u32::from(b))
            });
            if encoder.finished() {
                replies.pop_front();
                encoder.reset();
                baud.sent(now, !replies.is_empty());
            }
        } else if handoff && replies.is_empty() && status & uart0::TEMT != 0 {
            inputs.stop();
            enter_isp();
        }
        yield_now().await;
    }
}
