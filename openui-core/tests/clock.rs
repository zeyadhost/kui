#[path = "../../kernel/src/drivers/rtc/clock.rs"]
mod clock;
use clock::{Clock, RtcTime};

const RTC: RtcTime = RtcTime {
    year: 2026,
    month: 12,
    day: 13,
    hour: 14,
    minute: 7,
    second: 29,
};

#[test]
fn cairo_offset_moves_desktop_only_for_a_utc_rtc() {
    let c = Clock::parse(b"quiet utc-offset=+2 rtc=utc").unwrap();
    assert_eq!(Clock::parse(b"").unwrap(), Clock::UTC);
    assert_eq!(c.local(RTC).to_string(), "2026-12-13 16:07:29");
    assert_eq!(c.to_string(), "UTC+02:00");
    assert_eq!(c.utc(RTC), RTC);
    assert_eq!(c.unix_seconds(RTC), Clock::UTC.unix_seconds(RTC));
    let local = Clock::parse(b"rtc=local utc-offset=+02:00").unwrap();
    assert_eq!(local.utc(c.local(RTC)), RTC);
    assert_eq!(local.local(c.local(RTC)), c.local(RTC));
    assert_eq!(local.unix_seconds(c.local(RTC)), c.unix_seconds(RTC));
}

#[test]
fn negative_and_fractional_hours_cross_calendar_boundaries() {
    let midnight = RtcTime {
        year: 2000,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
    };
    let west = Clock::parse(b"utc-offset=-03:30").unwrap();
    assert_eq!(west.local(midnight).to_string(), "1999-12-31 20:30:00");
    assert_eq!(west.to_string(), "UTC-03:30");
    let east = Clock::parse(b"rtc=local utc-offset=+05:45").unwrap();
    assert_eq!(east.unix_seconds(midnight), Some(946684800 - 20700));
    assert_eq!(east.utc(midnight).to_string(), "1999-12-31 18:15:00");
    assert_eq!(
        east.utc(RtcTime {
            month: 3,
            ..midnight
        })
        .to_string(),
        "2000-02-29 18:15:00"
    );
    let summer = Clock::parse(b"utc-offset=+10:30")
        .unwrap()
        .adjusted(30)
        .unwrap();
    assert_eq!(
        summer.local(RtcTime { day: 31, ..RTC }).to_string(),
        "2027-01-01 01:07:29"
    );
    let local_west = Clock {
        local_rtc: true,
        ..west
    };
    assert_eq!(local_west.unix_seconds(midnight), Some(946684800 + 12600));
    assert_eq!(
        local_west
            .utc(RtcTime {
                year: 2099,
                month: 12,
                day: 31,
                hour: 23,
                ..midnight
            })
            .to_string(),
        "2100-01-01 02:30:00"
    );
}

#[test]
fn reject_invalid_readings_offsets_and_modes() {
    for arg in [
        "utc-offset=",
        "utc-offset=2",
        "utc-offset=+1:5",
        "utc-offset=+2:60",
        "utc-offset=-12:01",
        "utc-offset=+14:01",
        "rtc=auto",
        "utc-offset=+::",
    ] {
        assert!(Clock::parse(arg.as_bytes()).is_none(), "{arg}");
    }
    assert!(Clock::parse(b"utc-offset=+14")
        .unwrap()
        .adjusted(15)
        .is_none());
    assert!(Clock::parse(b"utc-offset=-12")
        .unwrap()
        .adjusted(-15)
        .is_none());
    assert!(Clock::UTC
        .unix_seconds(RtcTime {
            month: 2,
            day: 29,
            ..RTC
        })
        .is_none());
}

#[test]
fn queued_mode_switch_preserves_intervening_offset_edits() {
    use clock::ClockEdit::{LocalRtc, Reset, Shift};
    let mut clock = Clock::UTC;
    // All actions are created from a single paint, then dispatched in order.
    for action in [Shift(60), Shift(60), LocalRtc(true)] {
        clock.apply(action);
    }
    assert_eq!(clock.minutes, 120);
    assert_eq!(clock.utc(RTC).hour, 12);
    clock.apply(Shift(-15));
    clock.apply(LocalRtc(false));
    assert_eq!(clock.minutes, 105);
    assert_eq!(clock.utc(RTC), RTC);
    clock.apply(LocalRtc(true));
    clock.apply(Shift(840));
    assert_eq!(clock.minutes, 105);
    clock.apply(Reset);
    assert_eq!(clock, Clock::UTC);
}
