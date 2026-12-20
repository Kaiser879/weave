use crate::wire::{Event, EventKind};
use std::collections::VecDeque;

pub const EVENT_LIMIT: usize = 128;

#[derive(Default)]
pub struct EventLog {
    next: u64,
    events: VecDeque<Event>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    /// Events in (after, next) were evicted before this delivery.
    pub gap: Option<(u64, u64)>,
    pub events: Vec<Event>,
}

impl EventLog {
    pub fn record(&mut self, kind: EventKind) -> &Event {
        self.next += 1;
        self.events.push_back(Event {
            sequence: self.next,
            kind,
        });
        while self.events.len() > EVENT_LIMIT {
            self.events.pop_front();
        }
        self.events.back().expect("event just pushed")
    }

    pub fn sequence(&self) -> u64 {
        self.next
    }

    pub fn after(&self, cursor: u64, limit: usize) -> Delivery {
        let oldest = self
            .events
            .front()
            .map(|event| event.sequence)
            .unwrap_or(self.next + 1);
        let gap = (cursor < self.next && cursor + 1 < oldest).then_some((cursor, oldest));
        let start = gap.map(|(_, next)| next - 1).unwrap_or(cursor);
        let events = self
            .events
            .iter()
            .filter(|event| event.sequence > start)
            .take(limit)
            .cloned()
            .collect();
        Delivery { gap, events }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(revision: u64) -> EventKind {
        EventKind::Output { revision }
    }

    #[test]
    fn sequences_start_at_one_and_resume_strictly_after_cursor() {
        let mut log = EventLog::default();
        assert_eq!(log.sequence(), 0);
        assert!(log.after(0, 10).events.is_empty());
        log.record(output(1));
        log.record(output(2));
        log.record(output(3));
        assert_eq!(log.sequence(), 3);
        let delivery = log.after(1, 10);
        assert_eq!(delivery.gap, None);
        assert_eq!(
            delivery
                .events
                .iter()
                .map(|e| e.sequence)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert!(log.after(3, 10).events.is_empty());
        assert!(log.after(9, 10).events.is_empty());
    }

    #[test]
    fn bounded_ring_reports_gaps_after_eviction() {
        let mut log = EventLog::default();
        for revision in 1..=EVENT_LIMIT as u64 + 5 {
            log.record(output(revision));
        }
        let delivery = log.after(0, 10);
        assert_eq!(delivery.gap, Some((0, 6)));
        assert_eq!(
            delivery
                .events
                .iter()
                .map(|e| e.sequence)
                .collect::<Vec<_>>(),
            (6..16).collect::<Vec<_>>()
        );
        let older = log.after(2, 1);
        assert_eq!(older.gap, Some((2, 6)));
        assert_eq!(older.events[0].sequence, 6);
        let recent = log.after(EVENT_LIMIT as u64, 5);
        assert_eq!(recent.gap, None);
        assert_eq!(recent.events[0].sequence, EVENT_LIMIT as u64 + 1);
    }
}
