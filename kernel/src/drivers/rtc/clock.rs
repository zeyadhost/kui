//! Fixed civil offsets only. A CMOS reading carries no time-zone information.
use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtcTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl fmt::Display for RtcTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub minutes: i16,
    pub local_rtc: bool,
}

// Controls can dispatch several edits before their next paint. Only Reset
// is an absolute replacement of both the offset and the RTC convention.
#[derive(Debug, Clone, Copy)]
pub enum ClockEdit {
    Shift(i16),
    LocalRtc(bool),
    Reset,
}

impl Clock {
    pub fn apply(&mut self, edit: ClockEdit) {
        match edit {
            ClockEdit::Shift(delta) => {
                if let Some(next) = self.adjusted(delta) {
                    *self = next;
                }
            }
            ClockEdit::LocalRtc(local) => self.local_rtc = local,
            ClockEdit::Reset => *self = Self::UTC,
        }
    }

    pub const UTC: Self = Self {
        minutes: 0,
        local_rtc: false,
    };

    pub fn parse(args: &[u8]) -> Option<Self> {
        let mut clock = Self::UTC;
        for part in args.split(u8::is_ascii_whitespace) {
            if let Some(mode) = part.strip_prefix(b"rtc=") {
                clock.local_rtc = match mode {
                    b"utc" => false,
                    b"local" => true,
                    _ => return None,
                };
            } else if let Some(value) = part.strip_prefix(b"utc-offset=") {
                let (sign, digits) = value.split_first()?;
                let mut parts = digits.split(|b| *b == b':');
                let hours = parts.next()?;
                let minutes = parts.next().unwrap_or(b"00");
                if !(1..=2).contains(&hours.len())
                    || minutes.len() != 2
                    || parts.next().is_some()
                    || !hours.iter().chain(minutes).all(u8::is_ascii_digit)
                {
                    return None;
                }
                let number = |s: &[u8]| s.iter().fold(0i16, |n, d| n * 10 + i16::from(d - b'0'));
                if number(minutes) >= 60 {
                    return None;
                }
                let value = number(hours) * 60 + number(minutes);
                clock.minutes = match sign {
                    b'+' => value,
                    b'-' => -value,
                    _ => return None,
                };
                if !Self::RANGE.contains(&clock.minutes) {
                    return None;
                }
            }
        }
        Some(clock)
    }

    const RANGE: core::ops::RangeInclusive<i16> = -720..=840;

    pub fn adjusted(self, delta: i16) -> Option<Self> {
        let minutes = self.minutes.checked_add(delta)?;
        Self::RANGE
            .contains(&minutes)
            .then_some(Self { minutes, ..self })
    }

    pub fn local(self, raw: RtcTime) -> RtcTime {
        if self.local_rtc {
            raw
        } else {
            raw.shift(self.minutes)
        }
    }

    pub fn utc(self, raw: RtcTime) -> RtcTime {
        if self.local_rtc {
            raw.shift(-self.minutes)
        } else {
            raw
        }
    }

    // Validate the physical reading before conversion. An offset may cross
    // the two-digit RTC year boundary in either direction.
    pub fn unix_seconds(self, raw: RtcTime) -> Option<u64> {
        if !(2000..2100).contains(&raw.year) || !raw.valid() {
            return None;
        }
        let years = i64::from(raw.year - 2000);
        let days = 10957
            + 365 * years
            + (years + 3) / 4
            + (1..raw.month)
                .map(|m| i64::from(month_days(raw.year, m)))
                .sum::<i64>()
            + i64::from(raw.day - 1);
        let offset = if self.local_rtc { self.minutes } else { 0 };
        let minutes = days * 1440 + raw.minutes() as i64 - i64::from(offset);
        Some((minutes * 60 + i64::from(raw.second)) as u64)
    }
}

impl fmt::Display for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.minutes.unsigned_abs();
        write!(
            f,
            "UTC{}{:02}:{:02}",
            if self.minutes < 0 { '-' } else { '+' },
            n / 60,
            n % 60
        )
    }
}

fn month_days(year: u16, month: u8) -> u8 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl RtcTime {
    fn minutes(self) -> i16 {
        i16::from(self.hour) * 60 + i16::from(self.minute)
    }

    fn valid(self) -> bool {
        (1..=12).contains(&self.month)
            && (1..=month_days(self.year, self.month)).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60
    }

    fn shift(mut self, offset: i16) -> Self {
        if !self.valid() || offset == 0 {
            return self;
        }
        let n = self.minutes() + offset;
        if n < 0 {
            if self.day == 1 {
                if self.month == 1 {
                    self.year -= 1;
                    self.month = 13;
                }
                self.month -= 1;
                self.day = month_days(self.year, self.month);
            } else {
                self.day -= 1;
            }
        } else if n >= 1440 {
            if self.day == month_days(self.year, self.month) {
                self.day = 1;
                if self.month == 12 {
                    self.year += 1;
                    self.month = 0;
                }
                self.month += 1;
            } else {
                self.day += 1;
            }
        }
        self.hour = (n.rem_euclid(1440) / 60) as u8;
        self.minute = n.rem_euclid(60) as u8;
        self
    }
}
