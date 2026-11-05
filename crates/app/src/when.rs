//! Between the dates Typecase's prompt reads (`Moment`, a day and maybe a time, as typed) and the times Red Pen keeps.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use typecase_dates::Moment;

/// The hour a day chosen without a time starts at, as Tomorrow and Monday's Snoozes do.
const MORNING: i8 = 9;

/// `now` as the prompt counts from it.
pub fn moment(now: &Zoned) -> Moment {
    Moment {
        year: i64::from(now.year()),
        month: i64::from(now.month()),
        day: i64::from(now.day()),
        time: Some((i64::from(now.hour()), i64::from(now.minute()))),
    }
}

/// When `moment` is in `zone`: a day alone is nine that morning. None for a date there's no such time on.
pub fn timestamp(moment: Moment, zone: &TimeZone) -> Option<Timestamp> {
    let (hour, minute) = moment.time.unwrap_or((i64::from(MORNING), 0));
    Date::new(
        i16::try_from(moment.year).ok()?,
        i8::try_from(moment.month).ok()?,
        i8::try_from(moment.day).ok()?,
    )
    .ok()?
    .at(i8::try_from(hour).ok()?, i8::try_from(minute).ok()?, 0, 0)
    .to_zoned(zone.clone())
    .ok()
    .map(|zoned| zoned.timestamp())
}

#[cfg(test)]
mod tests {
    use super::{moment, timestamp};
    use jiff::tz::TimeZone;
    use typecase_dates::{Moment, resolve_date};

    #[test]
    fn a_date_typed_in_the_prompt_is_a_time_red_pen_keeps() {
        let now: jiff::Zoned = "2026-11-04T15:20[America/New_York]".parse().unwrap();
        let zone = TimeZone::get("America/New_York").unwrap();
        let from = moment(&now);
        assert_eq!(from.time, Some((15, 20)));
        let when = |typed: &str| {
            let chosen = resolve_date(typed, from, from).unwrap();
            timestamp(chosen, &zone)
                .unwrap()
                .to_zoned(zone.clone())
                .strftime("%a %-d %b %H:%M")
                .to_string()
        };
        assert_eq!(when("fri 3pm"), "Fri 6 Nov 15:00");
        assert_eq!(
            when("fri"),
            "Fri 6 Nov 09:00",
            "a day alone is nine that morning"
        );
        assert_eq!(when("+2h"), "Wed 4 Nov 17:20");
        assert_eq!(when("+2w"), "Wed 18 Nov 09:00");
        let impossible = Moment {
            year: 2026,
            month: 2,
            day: 31,
            time: None,
        };
        assert_eq!(timestamp(impossible, &zone), None);
    }
}
