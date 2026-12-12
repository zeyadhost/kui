use crate::arch::port::{inb, outb};

#[derive(Debug, Clone, Copy)]
pub struct RtcTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

fn read_cmos(reg: u8) -> u8 {
    unsafe {
        outb(0x70, reg);
        inb(0x71)
    }
}

fn write_cmos(reg: u8, value: u8) {
    unsafe {
        outb(0x70, reg);
        outb(0x71, value);
    }
}

/// Sample a counter across 16 periods at 1024 Hz. IRQ8 must remain masked.
pub fn measure_periodic(mut sample: impl FnMut() -> u32) -> Option<(u32, u32)> {
    fn wait_period() -> Option<()> {
        for _ in 0..100_000 {
            let status = read_cmos(0x0c);
            if status == 0xff {
                return None;
            }
            if status & 0x40 != 0 {
                return Some(());
            }
            core::hint::spin_loop();
        }
        None
    }

    let old = read_cmos(0x0a);
    if old == 0xff {
        return None;
    }
    let old_control = read_cmos(0x0b);
    write_cmos(0x0a, (old & 0x70) | 6);
    write_cmos(0x0b, old_control | 0x40);
    read_cmos(0x0c);
    let result = (|| {
        wait_period()?;
        let start = sample();
        for _ in 0..16 {
            wait_period()?;
        }
        Some((start, sample()))
    })();
    write_cmos(0x0b, old_control);
    write_cmos(0x0a, old & 0x7f);
    read_cmos(0x0c);
    result
}

fn bcd_to_bin(val: u8) -> u8 {
    (val & 0x0F) + ((val >> 4) * 10)
}

pub fn read_time() -> RtcTime {
    // Wait until update-in-progress bit clears
    let mut spins = 0;
    while (read_cmos(0x0A) & 0x80) != 0 && spins < 10_000 {
        spins += 1;
    }

    let mut sec = read_cmos(0x00);
    let mut min = read_cmos(0x02);
    let mut hour = read_cmos(0x04);
    let mut day = read_cmos(0x07);
    let mut month = read_cmos(0x08);
    let mut year = read_cmos(0x09);
    let reg_b = read_cmos(0x0B);

    if (reg_b & 0x04) == 0 {
        sec = bcd_to_bin(sec);
        min = bcd_to_bin(min);
        hour = bcd_to_bin(hour & 0x7F) | (hour & 0x80);
        day = bcd_to_bin(day);
        month = bcd_to_bin(month);
        year = bcd_to_bin(year);
    }
    if (reg_b & 0x02) == 0 {
        hour = (hour & 0x7F) % 12 + if hour & 0x80 != 0 { 12 } else { 0 };
    }

    RtcTime {
        year: 2000 + year as u16,
        month,
        day,
        hour,
        minute: min,
        second: sec,
    }
}

/// Firmware RTC in UTC, with a two-digit year interpreted as 2000..2099.
pub fn unix_seconds() -> Option<u64> {
    let t = read_time();
    if !(2000..2100).contains(&t.year) || t.hour >= 24 || t.minute >= 60 || t.second >= 60 {
        return None;
    }
    let leap = t.year % 4 == 0;
    let months = [
        31u8,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let m = usize::from(t.month.checked_sub(1)?);
    if t.day == 0 || t.day > *months.get(m)? {
        return None;
    }
    let years = u64::from(t.year - 2000);
    let days = 10957
        + 365 * years
        + years.div_ceil(4)
        + months[..m].iter().map(|n| u64::from(*n)).sum::<u64>()
        + u64::from(t.day - 1);
    Some(((days * 24 + u64::from(t.hour)) * 60 + u64::from(t.minute)) * 60 + u64::from(t.second))
}
