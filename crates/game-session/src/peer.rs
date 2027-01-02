//! A window's end of a session: the host, which orders every change, or a replica, which asks
//! the host and applies what the host orders.
//!
//! One [`Peer`] type plays both parts because a replica may have to take over: every peer holds
//! the whole session (undo stacks included), so when the host says goodbye the replica with the
//! smallest window id carries on as host from exactly where the old one stopped.
//!
//! Replicas do not apply their own requests straight away: the host numbers every change, and
//! every peer applies changes in that order, so two windows moving the same object end up
//! agreeing on whichever the host took last.
use std::collections::{BTreeMap, VecDeque};

use solidcraft_game_core::Game;

use crate::SessionError;
use crate::ops::EditOp;
use crate::protocol::{Envelope, GameViewStats, Message, WindowId, WindowRole};
use crate::session::{Change, PlayControl, Request, Selection, Session};
use crate::transport::Transport;
use crate::view::SceneCamera;

/// Polls a replica waits for a snapshot before it says hello again.
pub const HELLO_RETRY_POLLS: u32 = 120;
/// The most changes a replica holds while it waits for a snapshot.
pub const MAX_EARLY: usize = 4096;
/// The most events kept between two polls.
pub const MAX_EVENTS: usize = 16_384;
/// The most frames one poll reads (the rest wait for the next poll, so a flood cannot stall a
/// frame of the UI).
pub const MAX_FRAMES_PER_POLL: usize = 4096;

/// What happened since the last poll, for the window's UI.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// A change was applied (by anyone, this window included).
    Changed { seq: u64, origin: WindowId, change: Box<Change> },
    /// The host refused this window's request `id`.
    Rejected { id: u64, reason: String },
    /// This replica received the whole session (it joined or caught up).
    Synced,
    /// A Game View reported its frame stats.
    Stats { window: WindowId, stats: GameViewStats },
    /// The host left and this window now hosts the session.
    BecameHost,
    /// The host left; another window takes over.
    HostLeft { host: WindowId },
    /// Another host with a smaller id is running this session; this window now follows it.
    Demoted,
    /// A frame was refused (another version, malformed, too large) or a send failed.
    Refused { reason: String },
}

/// A request waiting for the host's answer.
#[derive(Debug, Clone)]
struct Pending {
    id: u64,
    request: Request,
}

/// One window's view of a shared session.
pub struct Peer<T: Transport> {
    session_id: String,
    me: WindowId,
    role: WindowRole,
    transport: T,
    session: Session,
    is_host: bool,
    /// A replica has a snapshot and is following the host's changes in order.
    synced: bool,
    /// Changes that arrived while waiting for a snapshot.
    early: VecDeque<(u64, WindowId, u64, Change)>,
    next_id: u64,
    /// Requests sent (or, before the first snapshot, still to send) and not yet answered.
    pending: Vec<Pending>,
    stats: BTreeMap<WindowId, GameViewStats>,
    events: VecDeque<SessionEvent>,
    polls_waiting: u32,
    refused: u64,
    left: bool,
}

impl<T: Transport> Peer<T> {
    /// Starts a session for `game`, hosted by this window.
    pub fn host(session_id: &str, me: WindowId, role: WindowRole, game: Game, transport: T) -> Result<Self, SessionError> {
        if !crate::protocol::valid_session_id(session_id) {
            return Err(SessionError::Invalid(format!("{session_id:?} is not a session id")));
        }
        let mut session = Session::new(game);
        session.host = me;
        let mut peer = Peer::blank(session_id, me, role, transport, session);
        peer.is_host = true;
        peer.synced = true;
        peer.sequence(me, 0, Change::Joined { role })?;
        peer.sequence(me, 0, Change::HostChanged)?;
        peer.send(Message::Hello { role, host: true });
        Ok(peer)
    }

    /// Joins the session `session_id` as a replica; it is usable once [`Peer::is_synced`].
    pub fn join(session_id: &str, me: WindowId, role: WindowRole, transport: T) -> Result<Self, SessionError> {
        if !crate::protocol::valid_session_id(session_id) {
            return Err(SessionError::Invalid(format!("{session_id:?} is not a session id")));
        }
        let mut peer = Peer::blank(session_id, me, role, transport, Session::default());
        peer.send(Message::Hello { role, host: false });
        Ok(peer)
    }

    fn blank(session_id: &str, me: WindowId, role: WindowRole, transport: T, session: Session) -> Self {
        Peer {
            session_id: session_id.to_owned(),
            me,
            role,
            transport,
            session,
            is_host: false,
            synced: false,
            early: VecDeque::new(),
            next_id: 1,
            pending: Vec::new(),
            stats: BTreeMap::new(),
            events: VecDeque::new(),
            polls_waiting: 0,
            refused: 0,
            left: false,
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn window(&self) -> WindowId {
        self.me
    }

    pub fn role(&self) -> WindowRole {
        self.role
    }

    pub fn is_host(&self) -> bool {
        self.is_host
    }

    /// The host is this window, or this replica holds the session and follows the host.
    pub fn is_synced(&self) -> bool {
        self.synced
    }

    /// Requests sent and not yet answered by the host.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// The transport, for hosts that poll it themselves or tests that drop frames.
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Frames refused since the window opened.
    pub fn refused_frames(&self) -> u64 {
        self.refused
    }

    /// The latest stats each Game View reported.
    pub fn stats(&self) -> &BTreeMap<WindowId, GameViewStats> {
        &self.stats
    }

    /// Asks for a change. The host applies it at once and returns `Ok(0)`, or the error; a
    /// replica checks what it can locally, sends it, and returns the request's id (its answer is
    /// a [`SessionEvent::Changed`] or [`SessionEvent::Rejected`] from a later poll).
    pub fn request(&mut self, request: Request) -> Result<u64, SessionError> {
        if self.left {
            return Err(SessionError::Transport("the window left the session".into()));
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        if self.is_host {
            self.sequence(self.me, id, Change::Request { request: Box::new(request) })?;
            return Ok(id);
        }
        if self.synced {
            self.session.check(self.me, &request)?;
            let frame = Envelope::new(&self.session_id, self.me, Message::Request { id, request: Box::new(request.clone()) }).encode()?;
            self.transport.send(&frame)?;
        }
        self.pending.push(Pending { id, request });
        Ok(id)
    }

    pub fn edit(&mut self, op: EditOp) -> Result<u64, SessionError> {
        self.request(Request::Edit { op })
    }

    pub fn undo(&mut self) -> Result<u64, SessionError> {
        self.request(Request::Undo)
    }

    pub fn redo(&mut self) -> Result<u64, SessionError> {
        self.request(Request::Redo)
    }

    pub fn select(&mut self, selection: Selection) -> Result<u64, SessionError> {
        self.request(Request::Select { selection })
    }

    pub fn play(&mut self, control: PlayControl) -> Result<u64, SessionError> {
        self.request(Request::PlayControl { control })
    }

    pub fn set_camera(&mut self, camera: SceneCamera) -> Result<u64, SessionError> {
        self.request(Request::SetCamera { camera })
    }

    /// A Game View reports its frame stats to the other windows.
    pub fn report_stats(&mut self, stats: GameViewStats) {
        self.stats.insert(self.me, stats);
        self.send(Message::GameViewStats { stats });
    }

    /// Says goodbye: the host's replicas elect a new host; a replica's host forgets it.
    pub fn leave(&mut self) {
        if !self.left {
            self.send(Message::Bye);
            self.left = true;
        }
    }

    /// Reads what arrived and returns what happened since the last poll. Call once per UI
    /// frame.
    pub fn poll(&mut self) -> Vec<SessionEvent> {
        for _ in 0..MAX_FRAMES_PER_POLL {
            let Some(frame) = self.transport.try_recv() else { break };
            match Envelope::decode(&frame, &self.session_id) {
                Ok(env) if env.from == self.me => {}
                Ok(env) => self.handle(env.from, env.msg),
                Err(SessionError::OtherSession) => {}
                Err(e) => self.refuse(e.to_string()),
            }
        }
        if !self.synced && !self.left {
            self.polls_waiting = self.polls_waiting.saturating_add(1);
            if self.polls_waiting >= HELLO_RETRY_POLLS {
                self.polls_waiting = 0;
                self.send(Message::Hello { role: self.role, host: false });
            }
        }
        self.events.drain(..).collect()
    }

    fn event(&mut self, event: SessionEvent) {
        if self.events.len() >= MAX_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    fn refuse(&mut self, reason: String) {
        self.refused = self.refused.saturating_add(1);
        self.event(SessionEvent::Refused { reason });
    }

    fn send(&mut self, msg: Message) {
        let result = Envelope::new(&self.session_id, self.me, msg).encode().and_then(|f| self.transport.send(&f));
        if let Err(e) = result {
            self.event(SessionEvent::Refused { reason: format!("sending failed: {e}") });
        }
    }

    /// Host: applies a change, numbers it and tells everyone.
    fn sequence(&mut self, origin: WindowId, id: u64, change: Change) -> Result<(), SessionError> {
        self.session.apply(origin, change.clone())?;
        if id > 0 {
            self.session.accepted.insert(origin, id);
        }
        let seq = self.session.seq;
        self.send(Message::Sequenced { seq, origin, id, change: change.clone() });
        self.after_change(seq, origin, change);
        Ok(())
    }

    fn after_change(&mut self, seq: u64, origin: WindowId, change: Change) {
        if matches!(change, Change::Left) {
            self.stats.remove(&origin);
        }
        self.event(SessionEvent::Changed { seq, origin, change: Box::new(change) });
    }

    fn snapshot_to(&mut self, to: WindowId) {
        self.send(Message::Snapshot { to, session: Box::new(self.session.clone()) });
    }

    fn handle(&mut self, from: WindowId, msg: Message) {
        match msg {
            Message::GameViewStats { stats } => {
                if self.stats.len() < crate::session::MAX_WINDOWS || self.stats.contains_key(&from) {
                    self.stats.insert(from, stats);
                    self.event(SessionEvent::Stats { window: from, stats });
                }
            }
            msg if self.is_host => self.handle_as_host(from, msg),
            msg => self.handle_as_replica(from, msg),
        }
    }

    fn handle_as_host(&mut self, from: WindowId, msg: Message) {
        match msg {
            Message::Hello { role, host: false } => {
                if self.session.role(from) != Some(role)
                    && let Err(e) = self.sequence(from, 0, Change::Joined { role })
                {
                    self.send(Message::Rejected { to: from, id: 0, reason: e.to_string(), rejoin: false });
                    return;
                }
                self.snapshot_to(from);
            }
            Message::Hello { host: true, .. } => {
                // Two hosts for one session (a race when a host left): the smaller id keeps it.
                if from < self.me {
                    self.is_host = false;
                    self.synced = false;
                    self.polls_waiting = 0;
                    self.event(SessionEvent::Demoted);
                    self.send(Message::Hello { role: self.role, host: false });
                } else {
                    self.send(Message::Hello { role: self.role, host: true });
                }
            }
            Message::Resync => {
                if self.session.windows.contains_key(&from) {
                    self.snapshot_to(from);
                }
            }
            Message::Request { id, request } => {
                if self.session.accepted.get(&from).is_some_and(|last| id <= *last) {
                    return; // a repeat of a request already done
                }
                if let Err(e) = self.sequence(from, id, Change::Request { request }) {
                    let rejoin = matches!(e, SessionError::NotJoined(_));
                    self.send(Message::Rejected { to: from, id, reason: e.to_string(), rejoin });
                }
            }
            Message::Bye => {
                if self.session.windows.contains_key(&from) {
                    let _ = self.sequence(from, 0, Change::Left);
                }
            }
            // Another peer numbering changes while this one hosts: it is behind; its own Hello
            // or this host's answer sorts it out. Snapshots and rejections are for replicas.
            Message::Sequenced { .. } | Message::Snapshot { .. } | Message::Rejected { .. } | Message::GameViewStats { .. } => {}
        }
    }

    fn handle_as_replica(&mut self, from: WindowId, msg: Message) {
        match msg {
            // Only a window waiting for one takes a snapshot.
            Message::Snapshot { to, session } if to == self.me && !self.synced => self.take_snapshot(*session),
            Message::Sequenced { seq, origin, id, change } => self.follow(from, seq, origin, id, change),
            Message::Rejected { to, id, reason, rejoin } if to == self.me => {
                if rejoin {
                    self.synced = false;
                    self.send(Message::Hello { role: self.role, host: false });
                } else {
                    self.pending.retain(|p| p.id != id);
                    self.event(SessionEvent::Rejected { id, reason });
                }
            }
            Message::Hello { host: true, .. } if !self.synced => {
                // A host appeared (or this window's hello was lost): ask again.
                self.polls_waiting = 0;
                self.send(Message::Hello { role: self.role, host: false });
            }
            Message::Bye if self.synced && from == self.session.host => self.host_left(from),
            _ => {}
        }
    }

    fn take_snapshot(&mut self, session: Session) {
        if let Err(e) = session.validate() {
            self.refuse(format!("a snapshot that does not check: {e}"));
            return;
        }
        self.session = session;
        self.synced = true;
        self.polls_waiting = 0;
        let mut early = std::mem::take(&mut self.early);
        self.event(SessionEvent::Synced);
        while let Some((seq, origin, id, change)) = early.pop_front() {
            if seq > self.session.seq {
                let host = self.session.host;
                self.follow(host, seq, origin, id, change);
            }
        }
        // Drop what the host already did; send the rest (the host ignores repeats).
        let done = self.session.accepted.get(&self.me).copied().unwrap_or(0);
        self.pending.retain(|p| p.id > done);
        self.resend_pending();
    }

    fn resend_pending(&mut self) {
        let pending = self.pending.clone();
        for p in pending {
            self.send(Message::Request { id: p.id, request: Box::new(p.request) });
        }
    }

    fn ask_resync(&mut self) {
        if self.synced {
            self.synced = false;
            self.polls_waiting = 0;
            self.send(Message::Resync);
        }
    }

    /// Replica: applies the host's next change, or notices a gap and catches up.
    fn follow(&mut self, from: WindowId, seq: u64, origin: WindowId, id: u64, change: Change) {
        if !self.synced {
            if self.early.len() >= MAX_EARLY {
                self.early.pop_front();
            }
            self.early.push_back((seq, origin, id, change));
            return;
        }
        // Only the host numbers changes; a HostChanged comes from the new host itself.
        let from_host = from == self.session.host || (matches!(change, Change::HostChanged) && origin == from);
        if !from_host || seq <= self.session.seq {
            return;
        }
        if seq != self.session.seq.saturating_add(1) {
            self.early.push_back((seq, origin, id, change));
            self.ask_resync();
            return;
        }
        let host_changed = matches!(change, Change::HostChanged);
        match self.session.apply(origin, change.clone()) {
            Ok(()) => {
                if id > 0 {
                    self.session.accepted.insert(origin, id);
                }
                if origin == self.me {
                    self.pending.retain(|p| p.id != id);
                }
                self.after_change(seq, origin, change);
                if host_changed {
                    self.resend_pending();
                }
            }
            Err(e) => {
                self.refuse(format!("change {seq} did not apply here ({e}); catching up"));
                self.ask_resync();
            }
        }
    }

    /// The host said goodbye: the remaining window with the smallest id takes over.
    fn host_left(&mut self, host: WindowId) {
        let next = self.session.windows.keys().copied().find(|w| *w != host);
        if next != Some(self.me) {
            self.event(SessionEvent::HostLeft { host });
            return;
        }
        self.is_host = true;
        self.early.clear();
        // Carry on from where the old host stopped: it is gone, and this window is in charge.
        let _ = self.sequence(self.me, 0, Change::HostChanged);
        let _ = self.sequence(host, 0, Change::Left);
        // Requests this window sent the old host that it never answered: do them now.
        let pending = std::mem::take(&mut self.pending);
        for p in pending {
            if let Err(e) = self.sequence(self.me, p.id, Change::Request { request: Box::new(p.request) }) {
                self.event(SessionEvent::Rejected { id: p.id, reason: e.to_string() });
            }
        }
        self.event(SessionEvent::BecameHost);
    }
}

impl<T: Transport> Drop for Peer<T> {
    fn drop(&mut self) {
        self.leave();
    }
}
