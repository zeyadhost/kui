//! Back-buffer rows are packed. The display pitch can include padding.
//! Offsets and lengths below are bytes, input x coordinates are pixels.
pub const MAX_COPIES: usize = 96;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Copy {
    pub src: u32,
    pub dst: u32,
    pub bytes: u32,
}

pub fn plan_spans(
    spans: &[(u32, u32, u32)],
    width: u32,
    height: u32,
    pitch: u32,
) -> Option<alloc::vec::Vec<Copy>> {
    let stride = width.checked_mul(4)?;
    if stride > pitch || pitch % 4 != 0 {
        return None;
    }
    pitch.checked_mul(height)?;
    let mut plan: alloc::vec::Vec<Copy> = alloc::vec::Vec::with_capacity(spans.len());
    for &(row, x0, x1) in spans {
        if row >= height || x0 >= x1 || x1 > width {
            return None;
        }
        let src = row * stride + x0 * 4;
        let dst = row * pitch + x0 * 4;
        let bytes = (x1 - x0) * 4;
        if let Some(last) = plan.last_mut() {
            if last.src + last.bytes == src
                && last.dst + last.bytes == dst
                && last.bytes + bytes <= 64 << 20
            {
                last.bytes += bytes;
                continue;
            }
        }
        plan.push(Copy { src, dst, bytes });
    }
    Some(plan)
}
