use chrono::{
    DateTime, Days, FixedOffset, Local, LocalResult, NaiveDate, TimeDelta, TimeZone, Utc,
};

/// Timezone used to convert stored UTC timestamps into local wall-clock dates and times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalTz {
    System,
    Fixed(FixedOffset),
}

impl LocalTz {
    pub fn utc() -> Self {
        Self::Fixed(FixedOffset::east_opt(0).expect("valid UTC offset"))
    }

    pub fn fixed_east_opt(secs: i32) -> Option<Self> {
        FixedOffset::east_opt(secs).map(Self::Fixed)
    }

    pub fn to_local(self, ts: DateTime<Utc>) -> DateTime<FixedOffset> {
        match self {
            Self::System => ts.with_timezone(&Local).fixed_offset(),
            Self::Fixed(offset) => ts.with_timezone(&offset),
        }
    }

    pub fn date(self, ts: DateTime<Utc>) -> NaiveDate {
        self.to_local(ts).date_naive()
    }

    pub fn day_bounds_utc(self, day: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
        let start_naive = day.and_hms_opt(0, 0, 0).expect("valid midnight");
        let end_naive = day
            .and_hms_nano_opt(23, 59, 59, 999_999_999)
            .expect("valid end of day");

        match self {
            Self::Fixed(offset) => {
                let start = offset
                    .from_local_datetime(&start_naive)
                    .single()
                    .expect("fixed offset is unambiguous")
                    .to_utc();
                let end = offset
                    .from_local_datetime(&end_naive)
                    .single()
                    .expect("fixed offset is unambiguous")
                    .to_utc();
                (start, end)
            }
            Self::System => {
                let start = match Local.from_local_datetime(&start_naive) {
                    LocalResult::Single(dt) => dt.to_utc(),
                    LocalResult::Ambiguous(earliest, _) => earliest.to_utc(),
                    LocalResult::None => day
                        .checked_sub_days(Days::new(1))
                        .and_then(|prev| prev.and_hms_nano_opt(23, 59, 59, 999_999_999))
                        .and_then(|prev_end| Local.from_local_datetime(&prev_end).latest())
                        .map(|dt| dt.to_utc() + TimeDelta::nanoseconds(1))
                        .unwrap_or_else(|| {
                            (*Local::now().offset())
                                .from_local_datetime(&start_naive)
                                .single()
                                .expect("fixed offset is unambiguous")
                                .to_utc()
                        }),
                };
                let end = match Local.from_local_datetime(&end_naive) {
                    LocalResult::Single(dt) => dt.to_utc(),
                    LocalResult::Ambiguous(_, latest) => latest.to_utc(),
                    LocalResult::None => day
                        .checked_add_days(Days::new(1))
                        .and_then(|next| next.and_hms_opt(0, 0, 0))
                        .and_then(|next_start| Local.from_local_datetime(&next_start).earliest())
                        .map(|dt| dt.to_utc() - TimeDelta::nanoseconds(1))
                        .unwrap_or_else(|| {
                            (*Local::now().offset())
                                .from_local_datetime(&end_naive)
                                .single()
                                .expect("fixed offset is unambiguous")
                                .to_utc()
                        }),
                };
                (start, end)
            }
        }
    }
}

/// Clock pairing a UTC timestamp source with a local timezone for UI formatting and day cutoffs.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    now: fn() -> DateTime<Utc>,
    tz: LocalTz,
}

impl Clock {
    pub fn system() -> Self {
        Self {
            now: Utc::now,
            tz: LocalTz::System,
        }
    }

    pub fn utc(now: fn() -> DateTime<Utc>) -> Self {
        Self {
            now,
            tz: LocalTz::utc(),
        }
    }

    pub fn with_tz(now: fn() -> DateTime<Utc>, tz: LocalTz) -> Self {
        Self { now, tz }
    }

    pub fn with_offset(now: fn() -> DateTime<Utc>, offset: FixedOffset) -> Self {
        Self {
            now,
            tz: LocalTz::Fixed(offset),
        }
    }

    pub fn now_utc(self) -> DateTime<Utc> {
        (self.now)()
    }

    pub fn today(self) -> NaiveDate {
        self.tz.date(self.now_utc())
    }

    pub fn tz(self) -> LocalTz {
        self.tz
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed_late_utc() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 11, 23, 30, 0).unwrap()
    }

    #[test]
    fn utc_plus_8_converts_late_utc_evening_to_next_local_day_and_bounds() {
        let tz = LocalTz::fixed_east_opt(8 * 3600).unwrap();
        let ts = fixed_late_utc();

        let local = tz.to_local(ts);
        assert_eq!(local.format("%Y-%m-%d %H:%M").to_string(), "2026-12-12 07:30");

        let day = tz.date(ts);
        assert_eq!(day, NaiveDate::from_ymd_opt(2026, 12, 12).unwrap());

        let clock = Clock::with_tz(fixed_late_utc, tz);
        assert_eq!(clock.today(), day);

        let (start, end) = tz.day_bounds_utc(day);
        assert_eq!(start, Utc.with_ymd_and_hms(2026, 12, 11, 16, 0, 0).unwrap());
        assert_eq!(
            end,
            Utc.with_ymd_and_hms(2026, 12, 12, 15, 59, 59)
                .unwrap()
                + TimeDelta::nanoseconds(999_999_999)
        );
    }

    #[test]
    fn system_timezone_matches_chrono_local() {
        let ts = fixed_late_utc();
        assert_eq!(LocalTz::System.to_local(ts), ts.with_timezone(&Local).fixed_offset());
        assert_eq!(LocalTz::System.date(ts), ts.with_timezone(&Local).date_naive());
    }
}
