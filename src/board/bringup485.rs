//! Volatile UART-only 485 trial. No tN4, contact, LED or test-output pin is claimed.
use super::{
    enter_isp,
    lpc2146::{PCLK_HZ, uart0},
    read, write,
};
use embassy_futures::yield_now;
use heapless::Deque;
use tekmar_482_firmware::{
    tpck::{
        Encoder, Header, TRPC,
        host485::{Host, Input, PrivateAction},
    },
    trpc::{AfterDrain, Reply},
};

const BAUD: u32 = 9_600;
const DIVISOR: u32 = PCLK_HZ.div_ceil(uart0::CLOCKS_PER_BIT * BAUD);
const REPLY_SLOTS: usize = 4;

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
    write(uart0::LCR, uart0::FORMAT_8N1 | uart0::DLAB);
    write(uart0::DATA, DIVISOR & 0xff);
    write(uart0::DLM, DIVISOR >> 8);
    write(uart0::LCR, uart0::FORMAT_8N1);
    let mut host = Host::default();
    let mut encoder = Encoder::EMPTY;
    let mut handoff = false;
    loop {
        let status = read(uart0::LSR);
        let damaged = status & uart0::RX_ERRORS != 0;
        if damaged {
            host.reset();
        }
        if !handoff && !replies.is_full() && status & uart0::RX_READY != 0 {
            let b = read(uart0::DATA) as u8;
            if !damaged && let Some(input) = host.push(b, |_| {}) {
                let header = input.reply_header();
                let reply = match input {
                    Input::Gateway(call) => call.uart_trial(),
                    Input::Private(call) => match call.handle(|_| None) {
                        Some(PrivateAction::Reply(r)) => Some(r),
                        _ => None,
                    },
                    // The UART trial must never energize a line, including factory outputs.
                    Input::Native { .. } | Input::SignalTest(_) => None,
                };
                if let Some(r) = reply {
                    handoff = matches!(r.after_drain, AfterDrain::EnterRom);
                    let _ = replies.push_back((header, r)); // space checked before reading
                }
            }
        }
        if status & uart0::THRE != 0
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
            }
        }
        if handoff && replies.is_empty() && read(uart0::LSR) & uart0::TEMT != 0 {
            enter_isp();
        }
        yield_now().await;
    }
}
