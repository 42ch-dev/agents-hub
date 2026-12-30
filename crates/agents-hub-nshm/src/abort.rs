//! A Web `AbortSignal` passed by a JS caller in one turn request.
//!
//! Native Shell's JS runtime owns the real `AbortSignal`; this binding only
//! reads `aborted` and listens once for `abort`, mirroring `nsh-core`'s
//! updater binding without depending on its internals.

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll, Waker},
};

use nsh_core::element::{JsHost, JsIn, JsOwned, JsValue, PropError, TsTypes};

#[derive(Default)]
struct State {
    aborted: AtomicBool,
    wakers: Mutex<Vec<(u64, Waker)>>,
    next_id: AtomicU64,
}

/// A JS `AbortSignal`, or a Rust-side one that never aborts unless
/// [`AbortSignal::abort`] is called.
#[derive(Clone, Default)]
pub struct AbortSignal(Arc<State>);

impl fmt::Debug for AbortSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AbortSignal")
            .field("aborted", &self.aborted())
            .finish()
    }
}

impl AbortSignal {
    /// Whether it aborted.
    #[must_use]
    pub fn aborted(&self) -> bool {
        self.0.aborted.load(Ordering::Acquire)
    }

    /// Aborts it, waking what waits on [`AbortSignal::wait`].
    pub fn abort(&self) {
        if !self.0.aborted.swap(true, Ordering::AcqRel) {
            let wakers =
                std::mem::take(&mut *self.0.wakers.lock().unwrap_or_else(|e| e.into_inner()));
            for (_, waker) in wakers {
                waker.wake();
            }
        }
    }

    /// Settles once it aborted (at once when it already has).
    pub fn wait(&self) -> impl Future<Output = ()> + use<> {
        Aborted {
            state: self.0.clone(),
            registration: None,
        }
    }
}

struct Aborted {
    state: Arc<State>,
    registration: Option<u64>,
}

impl Future for Aborted {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.state.aborted.load(Ordering::Acquire) {
            return Poll::Ready(());
        }
        let mut wakers = this.state.wakers.lock().unwrap_or_else(|e| e.into_inner());
        // Checked again under the lock `abort` takes, so a wake is not lost.
        if this.state.aborted.load(Ordering::Acquire) {
            return Poll::Ready(());
        }
        match this.registration {
            Some(id) => {
                if let Some((_, waker)) = wakers.iter_mut().find(|(key, _)| *key == id) {
                    if !waker.will_wake(cx.waker()) {
                        *waker = cx.waker().clone();
                    }
                } else {
                    wakers.push((id, cx.waker().clone()));
                }
            }
            None => {
                let id = this.state.next_id.fetch_add(1, Ordering::Relaxed);
                this.registration = Some(id);
                wakers.push((id, cx.waker().clone()));
            }
        }
        Poll::Pending
    }
}

impl Drop for Aborted {
    fn drop(&mut self) {
        if let Some(id) = self.registration.take() {
            let mut wakers = self.state.wakers.lock().unwrap_or_else(|e| e.into_inner());
            wakers.retain(|(key, _)| *key != id);
        }
    }
}

impl JsValue for AbortSignal {
    fn ts_type(_types: &mut TsTypes) -> String {
        "AbortSignal".into()
    }

    /// Reads `aborted` and adds a one-time `abort` listener. A host that
    /// cannot call methods gets only `aborted`.
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let aborted = value.field("aborted")?;
        let Some(aborted) = aborted.get().as_bool() else {
            return Err(value.expected("an AbortSignal"));
        };
        let signal = AbortSignal::default();
        if aborted {
            signal.abort();
            return Ok(signal);
        }
        // shortcut: mirrors nsh-core 0.12.0; the JS listener stays attached until
        // abort or GC, so callers should pass a one-shot signal per turn.
        let host = value.host();
        let listener = {
            let signal = signal.clone();
            host.new_function(Box::new(move || signal.abort()))
        };
        let Ok(listener) = listener else {
            return Ok(signal);
        };
        let listener = JsOwned::new(host, listener);
        let listened = listen(host, value, listener.get());
        if listened.is_err() && value.field("addEventListener")?.get().is_nullish() {
            return Err(value.expected("an AbortSignal"));
        }
        Ok(signal)
    }

    fn to_js<'a>(&self, _host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Err(PropError("an AbortSignal does not cross back to JS".into()))
    }
}

/// `signal.addEventListener("abort", listener, { once: true })`.
fn listen(host: &dyn JsHost, signal: JsIn<'_>, listener: JsIn<'_>) -> Result<(), PropError> {
    let event = JsOwned::new(host, host.new_string("abort")?);
    let options = JsOwned::new(host, host.new_object()?);
    host.set_field(options.get().raw(), "once", host.new_bool(true))?;
    signal
        .invoke("addEventListener", &[event.get(), listener, options.get()])
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wait_settles_on_abort_and_after_it() {
        let signal = AbortSignal::default();
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let mut wait = std::pin::pin!(signal.wait());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        signal.abort();
        assert!(signal.aborted());
        assert!(wait.as_mut().poll(&mut cx).is_ready());
        assert!(std::pin::pin!(signal.wait()).poll(&mut cx).is_ready());
    }

    #[test]
    fn dropping_wait_removes_registered_waker() {
        let signal = AbortSignal::default();
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        {
            let mut wait = std::pin::pin!(signal.wait());
            assert!(wait.as_mut().poll(&mut cx).is_pending());
            assert_eq!(signal.0.wakers.lock().expect("wakers").len(), 1);
        }
        assert!(signal.0.wakers.lock().expect("wakers").is_empty());
        signal.abort();
        assert!(signal.aborted());
    }

    #[test]
    fn from_js_reads_already_aborted_signal() {
        let signal: AbortSignal =
            nsh_core::element::from_json(&json!({"aborted": true})).expect("aborted signal");
        assert!(signal.aborted());
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(std::pin::pin!(signal.wait()).poll(&mut cx).is_ready());
        assert!(format!("{signal:?}").contains("aborted: true"));

        let error = nsh_core::element::from_json::<AbortSignal>(&json!({"aborted": "yes"}))
            .expect_err("non-boolean aborted is not a signal");
        assert!(error.0.contains("AbortSignal"), "unexpected: {}", error.0);
    }

    #[test]
    fn ts_type_is_web_abort_signal() {
        let mut types = TsTypes::default();
        assert_eq!(AbortSignal::ts_type(&mut types), "AbortSignal");
    }
}
