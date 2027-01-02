//! How frames travel between windows.
//!
//! A [`Transport`] broadcasts: a frame one window sends reaches every other window on the same
//! channel, in the order that window sent them, and never comes back to the sender. That is the
//! contract of a browser `BroadcastChannel`, and [`LocalBus`] gives native windows (and tests) the
//! same contract inside one process.
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::SessionError;

/// A broadcast link to the session's other windows.
pub trait Transport {
    /// Sends a frame to every other window.
    fn send(&mut self, frame: &str) -> Result<(), SessionError>;
    /// The next frame that arrived, if any (never blocks).
    fn try_recv(&mut self) -> Option<String>;
}

/// The most frames a window may have waiting; past it the oldest are dropped, and the window
/// notices the gap in sequence numbers and asks for a snapshot.
pub const MAX_QUEUED_FRAMES: usize = 65_536;

#[derive(Default)]
struct BusInner {
    queues: BTreeMap<u64, VecDeque<Arc<str>>>,
    next: u64,
    dropped: u64,
}

/// An in-process broadcast channel: the native app's windows (egui viewports) each hold a
/// [`LocalTransport`] from [`LocalBus::connect`].
#[derive(Clone, Default)]
pub struct LocalBus {
    inner: Arc<Mutex<BusInner>>,
}

fn lock(inner: &Mutex<BusInner>) -> MutexGuard<'_, BusInner> {
    // A poisoned lock means a window's thread panicked mid-send; the queues are still whole.
    inner.lock().unwrap_or_else(|e| e.into_inner())
}

impl LocalBus {
    pub fn new() -> Self {
        LocalBus::default()
    }

    /// A new endpoint on the bus; it receives frames sent from now on.
    pub fn connect(&self) -> LocalTransport {
        let mut inner = lock(&self.inner);
        let id = inner.next;
        inner.next = inner.next.wrapping_add(1);
        inner.queues.insert(id, VecDeque::new());
        LocalTransport { bus: self.clone(), id }
    }

    /// How many endpoints are connected.
    pub fn endpoints(&self) -> usize {
        lock(&self.inner).queues.len()
    }

    /// How many frames were dropped from full queues, in total.
    pub fn dropped(&self) -> u64 {
        lock(&self.inner).dropped
    }
}

/// One window's end of a [`LocalBus`]. Dropping it disconnects.
pub struct LocalTransport {
    bus: LocalBus,
    id: u64,
}

impl Transport for LocalTransport {
    fn send(&mut self, frame: &str) -> Result<(), SessionError> {
        let frame: Arc<str> = Arc::from(frame);
        let mut inner = lock(&self.bus.inner);
        let mut dropped = 0;
        for (id, queue) in inner.queues.iter_mut() {
            if *id == self.id {
                continue;
            }
            if queue.len() >= MAX_QUEUED_FRAMES {
                queue.pop_front();
                dropped += 1;
            }
            queue.push_back(frame.clone());
        }
        inner.dropped = inner.dropped.saturating_add(dropped);
        Ok(())
    }

    fn try_recv(&mut self) -> Option<String> {
        let mut inner = lock(&self.bus.inner);
        inner.queues.get_mut(&self.id).and_then(|q| q.pop_front()).map(|f| f.to_string())
    }
}

impl Drop for LocalTransport {
    fn drop(&mut self) {
        lock(&self.bus.inner).queues.remove(&self.id);
    }
}

/// A transport that only queues: frames sent wait in [`QueueTransport::take_outgoing`], and
/// frames the caller hands to [`QueueTransport::push_incoming`] are received. The engine keeps
/// its window's [`crate::Peer`] on one (it is `Send` and `Sync`, as the engine's session must
/// be), and the UI carries its frames to and from the real channel each frame.
#[derive(Debug, Default, Clone)]
pub struct QueueTransport {
    outgoing: VecDeque<String>,
    incoming: VecDeque<String>,
    dropped: u64,
}

impl QueueTransport {
    pub fn new() -> Self {
        QueueTransport::default()
    }

    /// The frames sent since the last call, oldest first.
    pub fn take_outgoing(&mut self) -> Vec<String> {
        self.outgoing.drain(..).collect()
    }

    /// Queues a frame another window sent, for the next poll.
    pub fn push_incoming(&mut self, frame: String) {
        if self.incoming.len() >= MAX_QUEUED_FRAMES {
            self.incoming.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.incoming.push_back(frame);
    }

    /// How many frames were dropped from full queues, in total.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

impl Transport for QueueTransport {
    fn send(&mut self, frame: &str) -> Result<(), SessionError> {
        if self.outgoing.len() >= MAX_QUEUED_FRAMES {
            self.outgoing.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.outgoing.push_back(frame.to_owned());
        Ok(())
    }

    fn try_recv(&mut self) -> Option<String> {
        self.incoming.pop_front()
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::BroadcastTransport;

#[cfg(target_arch = "wasm32")]
mod web {
    //! Browser windows of one origin share a session over a `BroadcastChannel` named after it.
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::Closure;
    use web_sys::{BroadcastChannel, MessageEvent};

    use super::{MAX_QUEUED_FRAMES, Transport};
    use crate::SessionError;
    use crate::protocol::{MAX_FRAME_BYTES, valid_session_id};

    /// A [`Transport`] over `BroadcastChannel("solidcraft-game-<session>")`.
    pub struct BroadcastTransport {
        channel: BroadcastChannel,
        queue: Rc<RefCell<VecDeque<String>>>,
        _on_message: Closure<dyn FnMut(MessageEvent)>,
    }

    impl BroadcastTransport {
        /// Opens the channel for `session` (letters, digits, `-` and `_`, at most 64).
        pub fn open(session: &str) -> Result<Self, SessionError> {
            if !valid_session_id(session) {
                return Err(SessionError::Invalid(format!("{session:?} is not a session id")));
            }
            let channel = BroadcastChannel::new(&format!("solidcraft-game-{session}"))
                .map_err(|e| SessionError::Transport(format!("BroadcastChannel: {e:?}")))?;
            let queue: Rc<RefCell<VecDeque<String>>> = Rc::default();
            let sink = Rc::clone(&queue);
            let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
                // Only strings are frames; anything else another script posts is ignored.
                let Some(text) = event.data().as_string() else { return };
                if text.len() > MAX_FRAME_BYTES {
                    return;
                }
                if let Ok(mut q) = sink.try_borrow_mut() {
                    if q.len() >= MAX_QUEUED_FRAMES {
                        q.pop_front();
                    }
                    q.push_back(text);
                }
            });
            channel.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            Ok(BroadcastTransport { channel, queue, _on_message: on_message })
        }
    }

    impl Transport for BroadcastTransport {
        fn send(&mut self, frame: &str) -> Result<(), SessionError> {
            self.channel.post_message(&frame.into()).map_err(|e| SessionError::Transport(format!("postMessage: {e:?}")))
        }

        fn try_recv(&mut self) -> Option<String> {
            self.queue.try_borrow_mut().ok().and_then(|mut q| q.pop_front())
        }
    }

    impl Drop for BroadcastTransport {
        fn drop(&mut self) {
            self.channel.set_onmessage(None);
            self.channel.close();
        }
    }

    /// The page's launch parameters, from `location.search`.
    pub fn launch_from_location() -> crate::Launch {
        let search = web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default();
        crate::Launch::from_query(&search)
    }

    /// A fresh random session id or window id for this browser window.
    pub fn random_u64() -> u64 {
        let hi = (js_sys::Math::random() * 4_294_967_296.0) as u64;
        let lo = (js_sys::Math::random() * 4_294_967_296.0) as u64;
        (hi << 32) | lo
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::{launch_from_location, random_u64};
