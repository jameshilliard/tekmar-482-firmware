//! Interleaved original 485 host records and 482 tRPC. No mode latch.
use super::{Decoder, EOF, ESC, Header, Packet, SOF, State, TN4, TRPC};
use crate::{
    diagnostics::errors::HostError,
    tn4::{HEADER_BYTES, frame_len},
    trpc::{Call, Reply, service},
};

const SIGNAL_TEST: u8 = 2;
const NATIVE_SERVICE: u8 = 0;
const UNKNOWN: u8 = 0xff;
const CONTACT_COUNT: u8 = 3;
pub const INVALID_RECORD: u8 = 1;

/// One pending stock request per physical line. Mask admission is atomic;
/// 0x3f is the stock broadcast, not port index 63.
pub struct NativeQueue([Option<crate::tn4::tx::Request>; crate::tn4::PORT_COUNT]);

impl NativeQueue {
    pub const EMPTY: Self = Self([const { None }; crate::tn4::PORT_COUNT]);

    pub fn submit(&mut self, selector: u8, body: &[u8]) -> bool {
        let mask = selector & crate::tn4::ALL_PORTS_MASK;
        if mask == 0
            || self
                .0
                .iter()
                .enumerate()
                .any(|(p, slot)| mask & (1 << p) != 0 && slot.is_some())
        {
            return false;
        }
        let Some(request) = crate::tn4::tx::Request::new(0, body) else {
            return false;
        };
        for (p, slot) in self.0.iter_mut().enumerate() {
            if mask & (1 << p) != 0 {
                let mut req = request.clone();
                req.port = p as u8;
                *slot = Some(req);
            }
        }
        true
    }

    pub fn pending(&self, p: usize) -> bool {
        self.0.get(p).is_some_and(Option::is_some)
    }

    pub fn take(&mut self, p: usize) -> Option<crate::tn4::tx::Request> {
        self.0.get_mut(p)?.take()
    }
}

#[derive(Clone, Copy)]
#[repr(u32)]
pub enum PrivateMethod {
    AlertInput = 0x1000,
    RecoveryInput = 0x1001,
    SystemStatus = 0x1002,
    NetworkStatus = 0x1003,
}

impl PrivateMethod {
    fn from_id(id: u32) -> Option<Self> {
        Some(match id {
            0x1000 => Self::AlertInput,
            0x1001 => Self::RecoveryInput,
            0x1002 => Self::SystemStatus,
            0x1003 => Self::NetworkStatus,
            _ => return None,
        })
    }
}

pub enum Input<'a> {
    Native { selector: u8, body: &'a [u8] },
    SignalTest(&'a [u8]),
    Private(PrivateCall<'a>),
    Gateway(Call<'a>),
}

impl Input<'_> {
    pub fn reply_header(&self) -> Header {
        match self {
            Self::Gateway(_) => Header::Escaped,
            _ => Header::Literal,
        }
    }
}

pub struct PrivateCall<'a> {
    method: PrivateMethod,
    service: u8,
    body: &'a [u8],
}

pub enum PrivateAction {
    Reply(Reply),
    Indicator { system: bool, on: bool },
}

impl PrivateCall<'_> {
    /// Read the effective contact (physical input XOR its polarity switch).
    /// Missing board input is unknown, not an open contact.
    pub fn handle(&self, contact: impl FnOnce(u8) -> Option<bool>) -> Option<PrivateAction> {
        use PrivateMethod::*;
        let response = match self.service {
            service::REQUEST => service::RESPONSE_REQUEST,
            service::UPDATE => service::RESPONSE_UPDATE,
            service::REPORT if matches!(self.method, NetworkStatus | SystemStatus) => {
                return Some(PrivateAction::Indicator {
                    system: matches!(self.method, SystemStatus),
                    on: *self.body.first()? == 1,
                });
            }
            _ => return None,
        };
        let reply =
            |data: &[u8]| PrivateAction::Reply(Reply::new(response, self.method as u32, data));
        Some(match self.method {
            AlertInput => {
                let channel = *self.body.first()?;
                let value = if self.service == service::REQUEST && channel < CONTACT_COUNT {
                    contact(channel).map_or(UNKNOWN, u8::from)
                } else {
                    UNKNOWN
                };
                reply(&[channel, value])
            }
            SystemStatus if self.service == service::REQUEST => reply(&[1]),
            RecoveryInput | SystemStatus | NetworkStatus => reply(&[UNKNOWN]),
        })
    }
}

#[derive(Default)]
pub struct Host {
    decoder: Decoder,
    prefix: Option<u8>,
}

impl Host {
    pub fn set_header(&mut self, header: Header) {
        self.prefix = None;
        self.decoder.set_header(header);
    }

    pub fn idle(&self) -> bool {
        self.decoder.idle()
    }

    pub fn reset(&mut self) {
        self.decoder.reset();
        self.prefix = None;
    }

    pub fn push(&mut self, byte: u8, mut fault: impl FnMut(HostError)) -> Option<Packet<'_>> {
        if self.decoder.header == Header::Literal {
            return self.decoder.push(byte, fault);
        }
        // The only stock 485 packets long enough for a reserved length are
        // type 1 (10..73 bytes). 2f 01 and 35 01 therefore mean literal
        // lengths; 2f followed by a reserved byte is an escaped 482 length.
        if let Some(prefix) = self.prefix.take() {
            match (prefix, byte) {
                (_, TN4) => {
                    self.decoder.push(ESC, &mut fault);
                    self.decoder.push(prefix, &mut fault);
                }
                (ESC, SOF | EOF | ESC) => {
                    self.decoder.push(ESC, &mut fault);
                }
                _ => {
                    self.decoder.reset();
                    fault(HostError::TpckFraming);
                    if byte == SOF {
                        self.decoder.push(byte, fault);
                    }
                    return None;
                }
            }
        } else if self.decoder.state == State::Length && matches!(byte, ESC | EOF) {
            self.prefix = Some(byte);
            return None;
        }
        self.decoder.push(byte, fault)
    }
}

pub fn classify(packet: Packet<'_>) -> Option<Input<'_>> {
    match (packet.kind, packet.data) {
        (TN4, [NATIVE_SERVICE, selector, _, _, _, _, body @ ..])
            if body.len() == frame_len(*body.get(HEADER_BYTES - 1)?) =>
        {
            Some(Input::Native {
                selector: *selector,
                body,
            })
        }
        (SIGNAL_TEST, [opcode, args @ ..]) => {
            let expected = match opcode {
                0..=5 => 0,
                6 => 16,
                7 | 8 => 22,
                _ => return None,
            };
            (args.len() == expected).then_some(Input::SignalTest(packet.data))
        }
        (TRPC, [service, a, b, c, d, body @ ..]) => {
            match PrivateMethod::from_id(u32::from_le_bytes([*a, *b, *c, *d])) {
                Some(method) => Some(Input::Private(PrivateCall {
                    service: *service,
                    method,
                    body,
                })),
                None => Call::parse(packet).map(Input::Gateway),
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tpck::Encoder;
    use crate::trpc::service::{REPORT, REQUEST, UPDATE};

    #[test]
    fn reserved_stock_native_lengths_deliver_the_entire_frame_once() {
        let mut host = Host::default();
        for size in [10usize, 47, 53, 73] {
            let mut payload = [0; 73];
            payload[1] = 0x10;
            payload[9] = (size - 10) as u8;
            payload[10..size].fill(SOF);
            let mut encoder = Encoder::EMPTY;
            encoder.set_header(Header::Literal);
            let mut delivered = 0;
            encoder
                .write(TN4, &payload[..size], usize::MAX, |byte| {
                    if let Some(input) = host
                        .push(byte, |_| panic!("valid 485 frame rejected"))
                        .and_then(classify)
                    {
                        let Input::Native { selector, body } = input else {
                            panic!("wrong route")
                        };
                        assert_eq!(selector, 0x10);
                        assert_eq!(body, &payload[6..size]);
                        delivered += 1;
                    }
                })
                .unwrap();
            assert_eq!(delivered, 1);
        }
    }

    #[test]
    fn factory_records_require_command_specific_sizes() {
        for (opcode, size) in [(0, 1), (5, 1), (6, 17), (7, 23), (8, 23)] {
            let mut body = [0; 24];
            body[0] = opcode;
            let parsed = |len| {
                classify(Packet {
                    kind: 2,
                    data: &body[..len],
                })
            };
            assert!(matches!(parsed(size), Some(Input::SignalTest(data)) if data == &body[..size]));
            assert!(parsed(size - 1).is_none());
            assert!(parsed(size + 1).is_none());
        }
        assert!(
            classify(Packet {
                kind: TN4,
                data: &[0, 1, 0, 0, 0, 0, 0, 0, 0, 2, 1]
            })
            .is_none()
        );
    }

    #[test]
    fn contact_and_indicator_semantics_are_distinct_from_482_requests() {
        for (service, channel, available, expected) in [
            (REQUEST, 0, Some(true), 1),
            (REQUEST, 2, Some(false), 0),
            (REQUEST, 1, None, 0xff),
            (REQUEST, 3, Some(true), 0xff),
            (UPDATE, 0, Some(true), 0xff),
        ] {
            let data = [service, 0, 0x10, 0, 0, channel];
            let Some(Input::Private(call)) = classify(Packet {
                kind: 6,
                data: &data,
            }) else {
                panic!()
            };
            let Some(PrivateAction::Reply(reply)) = call.handle(|input| {
                assert_eq!((service, input), (REQUEST, channel));
                assert!(input < 3);
                available
            }) else {
                panic!()
            };
            assert_eq!(
                reply.payload(),
                &[service + 3, 0, 0x10, 0, 0, channel, expected]
            );
        }
        for (method, value, system, on) in [(2, 1, true, true), (3, 0, false, false)] {
            let data = [REPORT, method, 0x10, 0, 0, value];
            let Some(Input::Private(call)) = classify(Packet {
                kind: 6,
                data: &data,
            }) else {
                panic!()
            };
            assert!(
                matches!(call.handle(|_| panic!()), Some(PrivateAction::Indicator {system: s, on: v}) if s == system && v == on)
            );
        }
    }
}
