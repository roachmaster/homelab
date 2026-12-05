//! Interleave broker claims with durable scans so an expired or exhausted
//! notification cannot starve while other pools keep producing wakeups.
const MAX_CONSECUTIVE_HINTS: u8 = 8;

#[derive(Default)]
pub(super) struct DeliverySchedule {
    consecutive: u8,
}
impl DeliverySchedule {
    pub(super) fn claim<T, E>(
        &mut self,
        hinted: impl FnOnce() -> Option<T>,
        mut durable: impl FnMut() -> Result<Option<T>, E>,
    ) -> Result<Option<T>, E> {
        let scan_first = self.consecutive >= MAX_CONSECUTIVE_HINTS;
        if scan_first {
            let lease = durable()?;
            self.consecutive = 0;
            if lease.is_some() {
                return Ok(lease);
            }
        }
        if let Some(lease) = hinted() {
            self.consecutive += 1;
            return Ok(Some(lease));
        }
        self.consecutive = 0;
        if scan_first {
            Ok(None)
        } else {
            durable()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn busy_broker_cannot_starve_a_durable_claim_and_outage_never_polls_twice() {
        let mut scheduler = DeliverySchedule::default();
        for _ in 0..MAX_CONSECUTIVE_HINTS {
            assert_eq!(
                scheduler.claim(
                    || Some(2),
                    || -> Result<_, ()> { panic!("unexpected scan") }
                ),
                Ok(Some(2))
            );
        }
        assert_eq!(
            scheduler.claim(|| panic!("claimed a second task"), || Ok::<_, ()>(Some(1))),
            Ok(Some(1))
        );
        assert_eq!(
            scheduler.claim(|| None, || Ok::<_, ()>(Some(3))),
            Ok(Some(3))
        );
        scheduler.consecutive = MAX_CONSECUTIVE_HINTS;
        let mut scans = 0;
        assert_eq!(
            scheduler.claim(
                || None,
                || {
                    scans += 1;
                    Ok::<_, ()>(None::<usize>)
                }
            ),
            Ok(None)
        );
        assert_eq!(scans, 1);
    }
    #[test]
    fn failed_fairness_scan_is_retried_before_the_next_hint() {
        let mut scheduler = DeliverySchedule {
            consecutive: MAX_CONSECUTIVE_HINTS,
        };
        assert_eq!(
            scheduler.claim::<usize, _>(|| panic!("lost database"), || Err("offline")),
            Err("offline")
        );
        assert_eq!(
            scheduler.claim(|| Some(2), || Ok::<_, ()>(Some(1))),
            Ok(Some(1))
        );
    }
}
