//! Protocol state machine for a live Wayland data-control clipboard connection.

use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dictation_types::{AppError, AppResult};

use crate::clipboard_contents::{
    ClipboardContents, ClipboardEntry, ClipboardSnapshot, FORMAT_BYTES, TargetKind, classify_target,
};
use crate::config::InsertionTuning;
use crate::insertion_parts::OwnershipToken;
use crate::wayland::data_control_state::OwnedWaylandSelection;
use crate::wayland::data_control_state::proto::{
    DC_DEVICE_DESTROY, DC_DEVICE_EV_DATA_OFFER, DC_DEVICE_EV_FINISHED,
    DC_DEVICE_EV_PRIMARY_SELECTION, DC_DEVICE_EV_SELECTION, DC_DEVICE_SET_SELECTION,
    DC_MANAGER_CREATE_DATA_SOURCE, DC_MANAGER_DESTROY, DC_OFFER_DESTROY, DC_OFFER_EV_OFFER,
    DC_OFFER_RECEIVE, DC_SOURCE_DESTROY, DC_SOURCE_EV_CANCELLED, DC_SOURCE_EV_SEND,
    DC_SOURCE_OFFER, WL_CALLBACK_EV_DONE, WL_DISPLAY_EV_DELETE_ID, WL_DISPLAY_EV_ERROR,
    WL_DISPLAY_SYNC,
};
use crate::wayland::wire::{
    IdAllocator, MessageBuilder, MessageReader, PipeRead, WL_DISPLAY_ID, WireEvent, WireSocket,
    make_nonblocking_pipe, poll_single_fd, read_pipe_bounded, set_nonblocking, try_write_pipe,
};

pub(crate) struct PendingWrite {
    pub(crate) fd: OwnedFd,
    data: Vec<u8>,
    offset: usize,
    pub(crate) deadline: Instant,
}

pub(crate) struct ClientState {
    socket: WireSocket,
    ids: IdAllocator,
    manager_id: u32,
    device_id: u32,
    tuning: Arc<Mutex<InsertionTuning>>,
    pub(crate) finished: bool,
    pending_offers: HashMap<u32, Vec<String>>,
    selection_offer: Option<(u32, Vec<String>)>,
    current_source: Option<u32>,
    retired_sources: HashSet<u32>,
    pub(crate) owned: OwnedWaylandSelection,
    next_token: u64,
    pub(crate) pending_writes: Vec<PendingWrite>,
}

impl ClientState {
    pub(crate) fn new(
        socket: WireSocket,
        ids: IdAllocator,
        manager_id: u32,
        device_id: u32,
        tuning: Arc<Mutex<InsertionTuning>>,
    ) -> Self {
        Self {
            socket,
            ids,
            manager_id,
            device_id,
            tuning,
            finished: false,
            pending_offers: HashMap::new(),
            selection_offer: None,
            current_source: None,
            retired_sources: HashSet::new(),
            owned: OwnedWaylandSelection::None,
            next_token: 0,
            pending_writes: Vec::new(),
        }
    }

    pub(crate) fn socket_fd(&self) -> std::os::fd::RawFd {
        self.socket.raw_fd()
    }

    pub(crate) fn owns_token(&self, token: OwnershipToken) -> bool {
        self.owned.token() == Some(token) && self.current_source.is_some()
    }

    pub(crate) fn next_ownership_token(&mut self) -> OwnershipToken {
        self.next_token += 1;
        OwnershipToken(self.next_token)
    }

    fn current_tuning(&self) -> InsertionTuning {
        self.tuning
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn request_timeout(&self) -> Duration {
        Duration::from_millis(self.current_tuning().clipboard_request_timeout_ms)
    }

    fn send(&self, bytes: &[u8], fd: Option<BorrowedFd<'_>>) -> io::Result<()> {
        self.socket.send_message(bytes, fd, self.request_timeout())
    }

    fn destroy_object(&self, id: u32, opcode: u16) {
        if let Ok(frame) = MessageBuilder::new().finish(id, opcode) {
            let _ = self.send(&frame, None);
        }
    }

    fn retire_source(&mut self, source_id: u32) {
        self.retired_sources.insert(source_id);
        self.destroy_object(source_id, DC_SOURCE_DESTROY);
    }

    pub(crate) fn sync(&mut self, timeout: Duration) -> io::Result<()> {
        let cb_id = self.ids.alloc()?;
        let mut msg = MessageBuilder::new();
        msg.put_u32(cb_id);
        let frame = msg.finish(WL_DISPLAY_ID, WL_DISPLAY_SYNC)?;
        self.send(&frame, None)?;

        let deadline = Instant::now() + timeout;
        loop {
            self.socket.read_available()?;
            while let Some(ev) = self.socket.pop_event()? {
                if ev.object_id == cb_id && ev.opcode == WL_CALLBACK_EV_DONE {
                    return Ok(());
                }
                self.dispatch_event(ev)?;
                if self.finished {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "Wayland data-control device finished",
                    ));
                }
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Wayland display sync timed out",
                ));
            };
            if !poll_single_fd(self.socket.raw_fd(), libc::POLLIN, left)? {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Wayland display sync timed out",
                ));
            }
        }
    }

    pub(crate) fn drain_events(&mut self) -> io::Result<()> {
        self.socket.read_available()?;
        while let Some(ev) = self.socket.pop_event()? {
            self.dispatch_event(ev)?;
        }
        Ok(())
    }

    fn dispatch_event(&mut self, ev: WireEvent) -> io::Result<()> {
        if ev.object_id == WL_DISPLAY_ID {
            let mut reader = MessageReader::new(&ev.payload);
            match ev.opcode {
                WL_DISPLAY_EV_ERROR => {
                    let obj = reader.read_u32().unwrap_or(0);
                    let code = reader.read_u32().unwrap_or(0);
                    let text = reader.read_string().unwrap_or_default();
                    return Err(io::Error::other(format!(
                        "Wayland protocol error on object {obj} (code {code}): {text}"
                    )));
                }
                WL_DISPLAY_EV_DELETE_ID => {
                    if let Some(id) = reader.read_u32() {
                        self.retired_sources.remove(&id);
                        self.ids.recycle(id);
                    }
                }
                _ => {}
            }
            return Ok(());
        }

        if ev.object_id == self.device_id {
            let mut reader = MessageReader::new(&ev.payload);
            match ev.opcode {
                DC_DEVICE_EV_DATA_OFFER => {
                    if let Some(offer_id) = reader.read_u32() {
                        self.pending_offers.insert(offer_id, Vec::new());
                    }
                }
                DC_DEVICE_EV_SELECTION => {
                    let offer_id = reader.read_u32().unwrap_or(0);
                    if let Some((old_id, _)) = self.selection_offer.take() {
                        self.destroy_object(old_id, DC_OFFER_DESTROY);
                    }
                    if offer_id != 0 {
                        let mimes = self.pending_offers.remove(&offer_id).unwrap_or_default();
                        self.selection_offer = Some((offer_id, mimes));
                    }
                }
                DC_DEVICE_EV_PRIMARY_SELECTION => {
                    let offer_id = reader.read_u32().unwrap_or(0);
                    if offer_id != 0 {
                        self.pending_offers.remove(&offer_id);
                        self.destroy_object(offer_id, DC_OFFER_DESTROY);
                    }
                }
                DC_DEVICE_EV_FINISHED => {
                    self.finished = true;
                    self.owned.notify_replaced();
                    self.owned = OwnedWaylandSelection::None;
                }
                _ => {}
            }
            return Ok(());
        }

        if let Some(mimes) = self.pending_offers.get_mut(&ev.object_id) {
            if ev.opcode == DC_OFFER_EV_OFFER {
                let mut reader = MessageReader::new(&ev.payload);
                if let Some(mime) = reader.read_string() {
                    mimes.push(mime);
                }
            }
            return Ok(());
        }

        if let Some((sel_id, ref mut mimes)) = self.selection_offer
            && ev.object_id == sel_id
        {
            if ev.opcode == DC_OFFER_EV_OFFER {
                let mut reader = MessageReader::new(&ev.payload);
                if let Some(mime) = reader.read_string() {
                    mimes.push(mime);
                }
            }
            return Ok(());
        }

        if self.current_source == Some(ev.object_id) {
            match ev.opcode {
                DC_SOURCE_EV_SEND => {
                    let mut reader = MessageReader::new(&ev.payload);
                    let mime = reader.read_string().unwrap_or_default();
                    let Some(fd) = self.socket.take_fd() else {
                        return Ok(());
                    };
                    self.handle_source_send(&mime, fd);
                }
                DC_SOURCE_EV_CANCELLED => {
                    let source_id = ev.object_id;
                    self.current_source = None;
                    self.owned.notify_replaced();
                    self.owned = OwnedWaylandSelection::None;
                    self.retire_source(source_id);
                }
                _ => {}
            }
            return Ok(());
        }

        if self.retired_sources.contains(&ev.object_id) && ev.opcode == DC_SOURCE_EV_SEND {
            let _ = self.socket.take_fd();
        }
        Ok(())
    }

    fn handle_source_send(&mut self, mime: &str, fd: OwnedFd) {
        let Some((bytes, counts_as_read)) = self.owned.payload_for(mime) else {
            return;
        };
        if counts_as_read {
            self.owned.notify_read();
        }
        if bytes.is_empty() || set_nonblocking(fd.as_raw_fd()).is_err() {
            return;
        }
        match try_write_pipe(fd.as_raw_fd(), &bytes) {
            Ok(written) if written >= bytes.len() => {}
            Ok(written) => {
                self.pending_writes.push(PendingWrite {
                    fd,
                    data: bytes,
                    offset: written,
                    deadline: Instant::now() + self.request_timeout(),
                });
            }
            Err(true) => {
                self.pending_writes.push(PendingWrite {
                    fd,
                    data: bytes,
                    offset: 0,
                    deadline: Instant::now() + self.request_timeout(),
                });
            }
            Err(false) => {}
        }
    }

    pub(crate) fn advance_pending_writes(&mut self) {
        let now = Instant::now();
        self.pending_writes.retain_mut(|pw| {
            if now >= pw.deadline {
                return false;
            }
            match try_write_pipe(pw.fd.as_raw_fd(), &pw.data[pw.offset..]) {
                Ok(0) => false,
                Ok(n) => {
                    pw.offset += n;
                    pw.offset < pw.data.len()
                }
                Err(true) => true,
                Err(false) => false,
            }
        });
    }

    pub(crate) fn snapshot_clipboard(&mut self) -> AppResult<ClipboardSnapshot> {
        self.drain_events().map_err(|err| {
            AppError::injection(format!("Wayland clipboard connection error: {err}"))
        })?;
        if self.current_source.is_some() {
            return Ok(self.owned.snapshot_self());
        }
        let Some((offer_id, mimes)) = self.selection_offer.clone() else {
            return Ok(ClipboardSnapshot::Contents(ClipboardContents::empty()));
        };

        let cfg = self.current_tuning();
        let req_timeout = Duration::from_millis(cfg.clipboard_request_timeout_ms);
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        let mut total_bytes: usize = 0;
        let mut dropped = false;

        for mime in mimes {
            if !seen.insert(mime.clone()) {
                continue;
            }
            match classify_target(&mime) {
                TargetKind::Metadata => continue,
                TargetKind::Unsupported => {
                    dropped = true;
                    continue;
                }
                TargetKind::SafeData => {}
            }
            let remaining = cfg.max_restore_total_bytes.saturating_sub(total_bytes);
            let limit = cfg.max_restore_target_bytes.min(remaining);
            if limit == 0 {
                dropped = true;
                continue;
            }
            let Ok((read_fd, write_fd)) = make_nonblocking_pipe() else {
                dropped = true;
                continue;
            };
            let mut msg = MessageBuilder::new();
            msg.put_string(&mime);
            let Ok(frame) = msg.finish(offer_id, DC_OFFER_RECEIVE) else {
                dropped = true;
                continue;
            };
            if self.send(&frame, Some(write_fd.as_fd())).is_err() {
                dropped = true;
                continue;
            }
            drop(write_fd);

            match read_pipe_bounded(read_fd, limit, req_timeout) {
                PipeRead::Ok(data) => {
                    total_bytes = total_bytes.saturating_add(data.len());
                    entries.push(ClipboardEntry {
                        type_name: mime.clone(),
                        target: mime,
                        format: FORMAT_BYTES,
                        data,
                    });
                }
                PipeRead::TooLarge | PipeRead::Failed => dropped = true,
            }
        }

        Ok(ClipboardSnapshot::from_captured(true, entries, dropped))
    }

    pub(crate) fn set_owned_selection(&mut self, next: OwnedWaylandSelection) -> AppResult<()> {
        let mimes = next.offered_mime_types();
        if mimes.is_empty() {
            let mut msg = MessageBuilder::new();
            msg.put_u32(0);
            let frame = msg
                .finish(self.device_id, DC_DEVICE_SET_SELECTION)
                .map_err(|err| AppError::injection(format!("Wayland encode failed: {err}")))?;
            self.send(&frame, None).map_err(|err| {
                AppError::injection(format!("Wayland set_selection(null) failed: {err}"))
            })?;
            self.owned = OwnedWaylandSelection::None;
            if let Some(old_id) = self.current_source.take() {
                self.retire_source(old_id);
            }
            return self.sync(self.request_timeout()).map_err(|err| {
                AppError::injection(format!("Wayland clipboard sync failed: {err}"))
            });
        }

        let source_id = self.ids.alloc().map_err(|err| {
            AppError::injection(format!("Wayland source ID allocation failed: {err}"))
        })?;
        let mut create = MessageBuilder::new();
        create.put_u32(source_id);
        let create_frame = create
            .finish(self.manager_id, DC_MANAGER_CREATE_DATA_SOURCE)
            .map_err(|err| AppError::injection(format!("Wayland encode failed: {err}")))?;
        self.send(&create_frame, None).map_err(|err| {
            AppError::injection(format!("Wayland create_data_source failed: {err}"))
        })?;

        for mime in &mimes {
            let mut offer = MessageBuilder::new();
            offer.put_string(mime);
            let offer_frame = offer
                .finish(source_id, DC_SOURCE_OFFER)
                .map_err(|err| AppError::injection(format!("Wayland encode failed: {err}")))?;
            self.send(&offer_frame, None).map_err(|err| {
                AppError::injection(format!("Wayland data_source.offer failed: {err}"))
            })?;
        }

        let mut set_sel = MessageBuilder::new();
        set_sel.put_u32(source_id);
        let set_frame = set_sel
            .finish(self.device_id, DC_DEVICE_SET_SELECTION)
            .map_err(|err| AppError::injection(format!("Wayland encode failed: {err}")))?;
        self.send(&set_frame, None)
            .map_err(|err| AppError::injection(format!("Wayland set_selection failed: {err}")))?;

        let old_source = self.current_source.replace(source_id);
        self.owned = next;
        if let Some(old_id) = old_source {
            self.retire_source(old_id);
        }

        self.sync(self.request_timeout())
            .map_err(|err| AppError::injection(format!("Wayland clipboard sync failed: {err}")))
    }

    pub(crate) fn shutdown(self) {
        if let Some(source_id) = self.current_source {
            self.destroy_object(source_id, DC_SOURCE_DESTROY);
        }
        if let Some((offer_id, _)) = self.selection_offer {
            self.destroy_object(offer_id, DC_OFFER_DESTROY);
        }
        self.destroy_object(self.device_id, DC_DEVICE_DESTROY);
        self.destroy_object(self.manager_id, DC_MANAGER_DESTROY);
    }
}
