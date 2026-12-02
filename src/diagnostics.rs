//! Little-endian bridge diagnostics. Event totals are lifetime, saturating u64;
//! hardware capture registers and pin masks remain u32.
use crate::tn4::PORT_COUNT;

pub mod errors;
pub mod timing;
pub mod traffic;

/// Fixed diagnostic wire slots; unpopulated field ports are zero, never GPIOs.
pub const WIRE_PORTS: usize = 5;
pub const CAPTURE_BYTES: usize =
    (2 + WIRE_PORTS) * size_of::<u32>() + WIRE_PORTS * size_of::<u64>();
pub const PANEL_BYTES: usize = 5 * size_of::<u32>() + 2 * size_of::<u64>();

fn pack<const N: usize>(parts: &[&[u8]]) -> [u8; N] {
    let mut bytes = [0; N];
    for (dest, src) in bytes
        .iter_mut()
        .zip(parts.iter().flat_map(|part| part.iter()))
    {
        *dest = *src;
    }
    bytes
}

pub fn port_drops(port: u8, counts: [u64; 2]) -> [u8; 1 + 2 * size_of::<u64>()] {
    pack(&[&[port], counts.map(u64::to_le_bytes).as_flattened()])
}

fn wire_slots<T: Copy + Default>(values: [T; PORT_COUNT]) -> [T; WIRE_PORTS] {
    core::array::from_fn(|p| values.get(p).copied().unwrap_or_default())
}

pub fn trace_drops(mask: u8, counts: [u64; PORT_COUNT]) -> [u8; 1 + WIRE_PORTS * size_of::<u64>()] {
    pack(&[
        &[mask],
        wire_slots(counts).map(u64::to_le_bytes).as_flattened(),
    ])
}

pub fn panel(inputs: [u32; 2], counts: [u64; 2], outputs: [u32; 3]) -> [u8; PANEL_BYTES] {
    pack(&[
        inputs.map(u32::to_le_bytes).as_flattened(),
        counts.map(u64::to_le_bytes).as_flattened(),
        outputs.map(u32::to_le_bytes).as_flattened(),
    ])
}

pub fn capture(
    timers: [u32; 2],
    edges: [u64; PORT_COUNT],
    ticks: [u32; PORT_COUNT],
) -> [u8; CAPTURE_BYTES] {
    pack(&[
        timers.map(u32::to_le_bytes).as_flattened(),
        wire_slots(edges).map(u64::to_le_bytes).as_flattened(),
        wire_slots(ticks).map(u32::to_le_bytes).as_flattened(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_counts_preserve_high_words_and_hardware_register_boundaries() {
        const HIGH: u64 = 0xfedc_ba98_7654_3210;
        const LE: [u8; 8] = [0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe];
        let drops = port_drops(4, [HIGH, u64::MAX]);
        assert_eq!(drops.len(), 17);
        assert_eq!(drops[0], 4);
        assert_eq!(drops[1..9], LE);
        assert_eq!(drops[9..], [255; 8]);
        let counts = [HIGH; PORT_COUNT];
        let trace = trace_drops(crate::tn4::ALL_PORTS_MASK, counts);
        assert_eq!(trace.len(), 41);
        assert_eq!(trace[0], crate::tn4::ALL_PORTS_MASK);
        assert_eq!(trace[1..9], LE);
        assert!(trace[1 + 8 * PORT_COUNT..].iter().all(|&byte| byte == 0));
        let p = panel([2, 1], [u64::MAX, HIGH], [17, 3, 1]);
        assert_eq!(p.len(), 36);
        assert_eq!(p[8..16], [255; 8]);
        assert_eq!(p[16..24], LE);
        assert_eq!(p[24..], [17, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0]);
        let c = capture([1, u32::MAX], counts, [0xfe; PORT_COUNT]);
        assert_eq!(c.len(), 68);
        assert_eq!(c[4..8], [255; 4]);
        assert_eq!(c[8..16], LE);
        assert!(c[8 + 8 * PORT_COUNT..48].iter().all(|&byte| byte == 0));
        assert_eq!(c[48..52], [0xfe, 0, 0, 0]);
    }
}
