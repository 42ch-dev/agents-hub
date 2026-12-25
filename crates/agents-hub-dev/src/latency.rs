//! Fixture-only Rust monotonic clock for real-process latency measurements.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use agents_hub::{Refusal, Refused};
use nsh_core::element::JsObject;

#[derive(Debug, Clone, Copy, JsObject)]
#[prop(exact)]
pub struct LatencyFrameView {
    pub seq: u64,
    pub boundary_ns: u64,
    pub js_ack_ns: u64,
}

#[derive(Debug, Clone, JsObject)]
#[prop(exact)]
pub struct LatencyTurnView {
    pub frames: Vec<LatencyFrameView>,
    pub cancel_ns: Option<u64>,
    pub final_post_after_driver_completion: Option<bool>,
}

#[derive(Default)]
pub struct FrameMeasurement {
    produced: Mutex<Vec<Instant>>,
    boundary: Mutex<Vec<Instant>>,
}

impl FrameMeasurement {
    pub fn produce(&self) {
        self.produced
            .lock()
            .expect("production clock poisoned")
            .push(Instant::now());
    }

    pub fn boundary(&self, seq: u64) {
        let index = usize::try_from(seq.saturating_sub(1)).unwrap_or(usize::MAX);
        let mut boundary = self.boundary.lock().expect("boundary clock poisoned");
        if boundary.len() == index {
            boundary.push(Instant::now());
        }
    }

    pub fn frames(&self, acked: &BTreeMap<u64, Instant>) -> Vec<LatencyFrameView> {
        let produced = self.produced.lock().expect("production clock poisoned");
        let boundary = self.boundary.lock().expect("boundary clock poisoned");
        produced
            .iter()
            .zip(boundary.iter())
            .enumerate()
            .filter_map(|(index, (&produced, &boundary))| {
                let acked = acked.get(&((index + 1) as u64))?;
                Some(LatencyFrameView {
                    seq: (index + 1) as u64,
                    boundary_ns: elapsed_ns(produced, boundary),
                    js_ack_ns: elapsed_ns(boundary, *acked),
                })
            })
            .collect()
    }
}

thread_local! {
    static MEASUREMENT: RefCell<Option<Arc<FrameMeasurement>>> = const { RefCell::new(None) };
}

// Driver turns now run on the nsh background thread, so the engine-thread
// thread_local alone is not visible to the latency driver.
static GLOBAL_MEASUREMENT: Mutex<Option<Arc<FrameMeasurement>>> = Mutex::new(None);

pub fn current_measurement() -> Option<Arc<FrameMeasurement>> {
    if let Some(measurement) = MEASUREMENT.with(|measurement| measurement.borrow().clone()) {
        return Some(measurement);
    }
    GLOBAL_MEASUREMENT
        .lock()
        .expect("latency state poisoned")
        .clone()
}

#[derive(Default)]
struct Active {
    measurement: Arc<FrameMeasurement>,
    acked: BTreeMap<u64, Instant>,
    cancel_started: Option<Instant>,
    cancel_ns: Option<u64>,
    cancel_ack_ns: Option<u64>,
    finished: Option<Instant>,
    last_post_after_driver_completion: Option<bool>,
}

#[derive(Default)]
pub struct LatencyState {
    active: Mutex<Option<Active>>,
}

impl LatencyState {
    pub fn frame_state(&self) -> Option<Arc<FrameMeasurement>> {
        self.active
            .lock()
            .expect("latency state poisoned")
            .as_ref()
            .map(|active| active.measurement.clone())
    }

    pub fn begin(&self) -> Result<u64, Refused> {
        let mut active = self.active.lock().expect("latency state poisoned");
        if active.is_some() {
            return Err(Refusal::InvalidInput.into());
        }
        *active = Some(Active::default());

        let measurement = active.as_ref().map(|active| active.measurement.clone());
        MEASUREMENT.with(|slot| *slot.borrow_mut() = measurement.clone());
        *GLOBAL_MEASUREMENT.lock().expect("latency state poisoned") = measurement;

        Ok(0)
    }

    pub fn ack(&self, seq: u64) {
        if let Some(active) = self.active.lock().expect("latency state poisoned").as_mut() {
            active.acked.entry(seq).or_insert_with(Instant::now);
        }
    }

    /// Records each `Callback::post` enqueue and whether the driver future had
    /// already completed; the last recorded value is the final frame's order.
    pub fn post_enqueued(&self) {
        if let Some(active) = self.active.lock().expect("latency state poisoned").as_mut() {
            active.last_post_after_driver_completion = Some(active.finished.is_some());
        }
    }

    pub fn cancel_started(&self) {
        if let Some(active) = self.active.lock().expect("latency state poisoned").as_mut()
            && active.finished.is_none()
            && !active
                .measurement
                .produced
                .lock()
                .expect("production clock poisoned")
                .is_empty()
            && active.cancel_started.is_none()
        {
            let now = Instant::now();
            active.cancel_started = Some(now);
        }
    }

    pub fn cancel_acknowledged(&self) {
        self.cancel_acknowledged_at(Instant::now());
    }

    fn cancel_acknowledged_at(&self, acknowledged: Instant) {
        if let Some(active) = self.active.lock().expect("latency state poisoned").as_mut()
            && active.cancel_ack_ns.is_none()
        {
            active.cancel_ack_ns = active
                .cancel_started
                .map(|started| elapsed_ns(started, acknowledged));
        }
    }

    pub fn finish(&self) {
        self.finish_at(Instant::now());
    }

    fn finish_at(&self, finished: Instant) {
        if let Some(active) = self.active.lock().expect("latency state poisoned").as_mut() {
            let finished = active.finished.get_or_insert(finished);
            if active.cancel_ns.is_none() {
                active.cancel_ns = active
                    .cancel_started
                    .map(|started| elapsed_ns(started, *finished));
            }
        }
    }

    pub fn take(&self) -> Option<LatencyTurnView> {
        let active = self.active.lock().expect("latency state poisoned").take()?;

        if active.finished.is_none() {
            self.active
                .lock()
                .expect("latency state poisoned")
                .replace(active);
            return None;
        }
        let frames = active.measurement.frames(&active.acked);
        MEASUREMENT.with(|measurement| *measurement.borrow_mut() = None);
        let mut global = GLOBAL_MEASUREMENT.lock().expect("latency state poisoned");
        if global
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &active.measurement))
        {
            *global = None;
        }
        Some(LatencyTurnView {
            frames,
            cancel_ns: active.cancel_ns,
            final_post_after_driver_completion: active.last_post_after_driver_completion,
        })
    }
}

fn elapsed_ns(start: Instant, end: Instant) -> u64 {
    end.duration_since(start)
        .as_nanos()
        .try_into()
        .unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_waits_for_turn_completion_and_preserves_missing_acks() {
        let state = LatencyState::default();
        state.begin().expect("begin");
        let measurement = state.frame_state().expect("frame state");
        measurement.produce();
        measurement.produce();
        measurement.boundary(1);
        measurement.boundary(2);
        state.ack(1);
        assert!(state.take().is_none());
        state.finish();
        let report = state.take().expect("report").frames;
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].seq, 1);
    }

    #[test]
    fn report_records_whether_final_post_precedes_or_follows_turn_completion() {
        for after in [false, true] {
            let state = LatencyState::default();
            state.begin().expect("begin");
            state.frame_state().expect("frame state").produce();
            if after {
                state.finish();
            }
            state.post_enqueued();
            if !after {
                state.finish();
            }
            let report = state.take().expect("report");
            assert_eq!(report.final_post_after_driver_completion, Some(after));
        }
    }

    #[test]
    fn cancel_interval_ends_at_turn_completion_in_either_callback_order() {
        for ack_first in [true, false] {
            let state = LatencyState::default();
            state.begin().expect("begin");
            state.frame_state().expect("frame state").produce();
            let started = Instant::now();
            state
                .active
                .lock()
                .expect("latency state poisoned")
                .as_mut()
                .expect("active turn")
                .cancel_started = Some(started);
            let acknowledged = started + std::time::Duration::from_millis(10);
            let finished = started + std::time::Duration::from_millis(30);
            if ack_first {
                state.cancel_acknowledged_at(acknowledged);
                state.finish_at(finished);
            } else {
                state.finish_at(finished);
                state.cancel_acknowledged_at(acknowledged);
            }
            {
                let active = state.active.lock().expect("latency state poisoned");
                let active = active.as_ref().expect("active turn");
                assert_eq!(active.cancel_ns, Some(30_000_000), "ack_first={ack_first}");
                assert_eq!(
                    active.cancel_ack_ns,
                    Some(10_000_000),
                    "ack_first={ack_first}"
                );
            }
            assert_eq!(state.take().expect("report").cancel_ns, Some(30_000_000));
        }
    }
}
