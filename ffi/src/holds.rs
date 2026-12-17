//! Snooze and Dismiss, and taking them off.

use jiff::Timestamp;
use redpen_core::{Event, Hold, SnoozeFor};

use crate::{Core, FfiError};

/// How long a Snooze lasts, as the menus offer it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Snooze {
    /// Three hours.
    Later,
    /// Nine tomorrow morning.
    Tomorrow,
    /// Nine next Monday morning.
    Monday,
    /// A time chosen on a calendar or typed, in seconds since 1970.
    At { until: i64 },
}

#[uniffi::export]
impl Core {
    /// Snoozes the pull request `key` names, or with no `snooze` Dismisses it until something new happens on it.
    pub fn hold_pull(
        &self,
        key: String,
        place: String,
        snooze: Option<Snooze>,
    ) -> Result<(), FfiError> {
        let now = jiff::Zoned::now();
        let until = match snooze {
            None => None,
            Some(Snooze::At { until }) => {
                let until = Timestamp::from_second(until)
                    .map_err(|error| FfiError::Other(format!("{error}")))?;
                // As the GPUI app's date prompt does: a time gone by would be a Snooze that's already over.
                if until <= now.timestamp() {
                    return Err(FfiError::Other("That time’s already gone.".into()));
                }
                Some(until)
            }
            Some(Snooze::Later) => Some(SnoozeFor::Later.until(&now)),
            Some(Snooze::Tomorrow) => Some(SnoozeFor::Tomorrow.until(&now)),
            Some(Snooze::Monday) => Some(SnoozeFor::Monday.until(&now)),
        };
        self.database().hold(
            &key,
            &Hold {
                until,
                since: Timestamp::now(),
                place,
            },
        )?;
        self.hooks_for(&until.map_or(Event::Dismissed, Event::Snoozed), &key);
        Ok(())
    }

    /// Takes a Snooze or Dismiss off, as Undo does.
    pub fn release_pull(&self, key: String) -> Result<(), FfiError> {
        Ok(self.database().release(&key)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_is_kept_until_it_is_released() {
        let core = Core::in_memory();
        core.hold_pull("1:o/r#2".into(), "review".into(), Some(Snooze::Tomorrow))
            .unwrap();
        assert!(core.database().holds().unwrap().contains_key("1:o/r#2"));
        core.release_pull("1:o/r#2".into()).unwrap();
        assert!(core.database().holds().unwrap().is_empty());
    }

    #[test]
    fn a_snooze_lasts_until_the_time_chosen_and_refuses_one_gone_by() {
        let core = Core::in_memory();
        let until = Timestamp::now().as_second() + 86_400;
        core.hold_pull(
            "1:o/r#3".into(),
            "review".into(),
            Some(Snooze::At { until }),
        )
        .unwrap();
        let holds = core.database().holds().unwrap();
        assert_eq!(
            holds["1:o/r#3"].until.map(Timestamp::as_second),
            Some(until)
        );
        let gone = Timestamp::now().as_second() - 60;
        assert!(
            core.hold_pull(
                "1:o/r#4".into(),
                "review".into(),
                Some(Snooze::At { until: gone })
            )
            .is_err()
        );
    }
}
