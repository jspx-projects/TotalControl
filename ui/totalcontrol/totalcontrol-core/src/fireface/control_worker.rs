//! The control-I/O worker (H4 in the architecture diagram).
//!
//! One worker serves every backend: it executes word bursts and vendor
//! requests in submission order and owns the device pacing, so the
//! service thread's event drain never waits on control I/O. Backends
//! supply a [`ControlSink`]; the orchestration is shared.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::error::Error;

use super::abi::HWDEP_MAX_WORDS;
use super::device::ControlTransport;
use super::hwdep::Direction;

/// Gap after a small IF1 burst.  The reference host sends a small action
/// as one transfer and inserts no per-word wait.  The Linux hwdep path uses
/// a short gap here; without it a run of live writes can fill the device
/// receive FIFO and `usb_bulk_msg` reports ETIMEDOUT.
const IF1_WRITE_GAP: Duration = Duration::from_millis(5);
/// Pause after a multi-word IF1 burst.  The reference host chunks a large
/// action at 63 words and spaces the transfers by a roughly 30 Hz cadence.
/// A Total Reset capture measured 20-51 ms between its 63-word transfers.
/// The Linux hwdep path needs at least the 16 ms floor; 5 ms per burst
/// overflows the receive FIFO (ETIMEDOUT).
const IF1_WRITE_BURST_GAP: Duration = Duration::from_millis(16);
/// Upper bound for a full control-I/O drain.  A healthy device drains a
/// scene in well under this; a stuck transport is reported instead of
/// blocking the open forever.
const CONTROL_IO_DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

/// Largest IF1 burst the hwdep ABI accepts. Scene writes are coalesced
/// into chunks of this size so the pacing applies once per burst rather
/// than once per register.
const IF1_WRITE_CHUNK: usize = HWDEP_MAX_WORDS;

/// The control-I/O surface a backend supplies to the worker: vendor
/// requests and IF1 word bursts. Event reads stay with the backend.
pub(crate) trait ControlSink: Send {
    fn vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, Error>;
    fn write_words(&self, words: &[(u16, u16)]) -> Result<(), Error>;
}

impl ControlSink for dyn ControlTransport {
    fn vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, Error> {
        ControlTransport::vendor(self, request, direction, value, index, data)
    }

    fn write_words(&self, words: &[(u16, u16)]) -> Result<(), Error> {
        ControlTransport::write_words(self, words)
    }
}

/// One operation in an ordered scene batch: a register word or a vendor
/// write. The worker executes the sequence in order, pacing only the
/// word bursts, so a scene stays one queued command.
pub(crate) enum BatchOp {
    Word(u16, u16),
    /// A fader record: level then pan on the same address.  The two words
    /// are one ordered record and are never coalesced.
    Fader(u16, u16, u16),
    Vendor { request: u8, value: u16, index: u16 },
}

/// One value in a word run.
///
/// A fader record writes the level and the pan to the same address.  The two
/// words are one ordered value and stay adjacent in every burst.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WordEntry {
    Word(u16, u16),
    Fader(u16, u16, u16),
}

impl WordEntry {
    fn len(self) -> usize {
        match self {
            Self::Word(..) => 1,
            Self::Fader(..) => 2,
        }
    }

    fn append(self, words: &mut Vec<(u16, u16)>) {
        match self {
            Self::Word(addr, value) => words.push((addr, value)),
            Self::Fader(addr, level, pan) => {
                words.push((addr, level));
                words.push((addr, pan));
            }
        }
    }
}

/// A run of register values. A later value for the same address replaces the
/// earlier one; distinct addresses keep their first position.  A fader record
/// is one value at its address, so a repeated fader write collapses as a whole
/// record and never leaves a level without its pan.
#[derive(Default)]
struct WordSegment {
    entries: Vec<WordEntry>,
    slots: HashMap<u16, usize>,
}

impl WordSegment {
    /// Merge one plain word.  `coalesce` keeps the queue bounded by replacing
    /// an earlier value at the same address.  A value of a different kind at
    /// that address is appended, so no write is silently dropped.
    fn push_word(&mut self, addr: u16, value: u16, coalesce: bool) {
        if coalesce {
            if let Some(&slot) = self.slots.get(&addr) {
                if matches!(self.entries[slot], WordEntry::Word(..)) {
                    self.entries[slot] = WordEntry::Word(addr, value);
                    return;
                }
            }
        }
        self.slots.insert(addr, self.entries.len());
        self.entries.push(WordEntry::Word(addr, value));
    }

    /// Merge one fader record as an ordered pair.  A later record at the same
    /// address replaces the earlier record as a whole.
    fn push_fader(&mut self, addr: u16, level: u16, pan: u16, coalesce: bool) {
        if coalesce {
            if let Some(&slot) = self.slots.get(&addr) {
                if matches!(self.entries[slot], WordEntry::Fader(..)) {
                    self.entries[slot] = WordEntry::Fader(addr, level, pan);
                    return;
                }
            }
        }
        self.slots.insert(addr, self.entries.len());
        self.entries.push(WordEntry::Fader(addr, level, pan));
    }

    /// Expand the run to the wire words.  Only used by tests.
    #[cfg(test)]
    fn words(&self) -> Vec<(u16, u16)> {
        let mut words = Vec::new();
        for entry in &self.entries {
            entry.append(&mut words);
        }
        words
    }
}

/// A run of vendor state writes. A later value for the same
/// `(request, index)` replaces the earlier one.
#[derive(Default)]
struct VendorSegment {
    writes: Vec<(u8, u16, u16)>,
    slots: HashMap<(u8, u16), usize>,
}

impl VendorSegment {
    fn push(&mut self, request: u8, value: u16, index: u16) {
        let key = (request, index);
        match self.slots.get(&key) {
            Some(&slot) => self.writes[slot] = (request, value, index),
            None => {
                self.slots.insert(key, self.writes.len());
                self.writes.push((request, value, index));
            }
        }
    }
}

/// One ordered queue entry.
enum Segment {
    Words(WordSegment),
    Vendors(VendorSegment),
    Barrier(WriterCommand),
}

/// A barrier: an action whose position in the device stream matters.
///
/// State before a barrier is sent first and state after it starts a new
/// segment. A control read and an explicit flush are barriers.
pub(crate) enum WriterCommand {
    Vendor {
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: Vec<u8>,
        reply: Option<Sender<Result<Vec<u8>, String>>>,
    },
    /// Sync point for tests and explicit flushes; production paths rely
    /// on the ordered queue and the shutdown drain.
    #[allow(dead_code)]
    Flush(Sender<Result<(), String>>),
}

/// The worker queue holds an ordered journal: one open state run and a
/// bounded sequence of sealed runs and barriers.
///
/// A state write merges into an open run of its own kind and never waits,
/// so a producer keeps protocol speed while the device drains. Word and
/// vendor runs stay separate, so a vendor request never overtakes queued
/// words. A run is bounded by the number of distinct device keys. Barriers
/// are actions, so their backlog stays bounded and may apply backpressure;
/// the state before a barrier is sent before it.
const WORKER_QUEUE_CAP: usize = 512;

struct QueueState {
    segments: VecDeque<Segment>,
    /// The open run at the tail: words or vendor writes.
    current: Option<Segment>,
}

struct WorkerQueue {
    state: Mutex<QueueState>,
    cv: Condvar,
    closed: AtomicBool,
    /// True from the moment a segment is handed to the writer until it has
    /// been executed. The queue can be empty while a burst is still being
    /// paced out, so a status read keys on this as well as the backlog.
    busy: AtomicBool,
}

impl WorkerQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(QueueState {
                segments: VecDeque::new(),
                current: None,
            }),
            cv: Condvar::new(),
            closed: AtomicBool::new(false),
            busy: AtomicBool::new(false),
        }
    }

    /// Whether a write is queued or still being executed. A status read
    /// uses this to serve a cached value instead of sleeping behind the
    /// device's burst pacing.
    fn has_pending(&self) -> bool {
        let state = self.state.lock().unwrap();
        !state.segments.is_empty() || state.current.is_some() || self.busy.load(Ordering::Relaxed)
    }

    fn mark_idle(&self) {
        self.busy.store(false, Ordering::Relaxed);
    }

    fn seal_current(state: &mut QueueState) {
        if let Some(current) = state.current.take() {
            state.segments.push_back(current);
        }
    }

    /// Merge one word into the open word run, or into the word run at the
    /// back of the queue when the writer has already taken the open run but
    /// not yet popped it. A later value for one address replaces the earlier
    /// value, so the state backlog stays bounded by the device key set.
    fn push_word(state: &mut QueueState, addr: u16, value: u16, coalesce: bool) {
        if let Some(Segment::Words(run)) = state.current.as_mut() {
            run.push_word(addr, value, coalesce);
            return;
        }
        if state.current.is_none() {
            if let Some(Segment::Words(run)) = state.segments.back_mut() {
                run.push_word(addr, value, coalesce);
                return;
            }
        }
        Self::seal_current(state);
        let mut run = WordSegment::default();
        run.push_word(addr, value, coalesce);
        state.current = Some(Segment::Words(run));
    }

    /// Merge one fader record into the open word run.  The pair stays
    /// adjacent inside larger bursts, so a scene needs one pacing gap per
    /// burst rather than one per record.
    fn push_fader(state: &mut QueueState, addr: u16, level: u16, pan: u16) {
        if let Some(Segment::Words(run)) = state.current.as_mut() {
            run.push_fader(addr, level, pan, true);
            return;
        }
        if state.current.is_none() {
            if let Some(Segment::Words(run)) = state.segments.back_mut() {
                run.push_fader(addr, level, pan, true);
                return;
            }
        }
        Self::seal_current(state);
        let mut run = WordSegment::default();
        run.push_fader(addr, level, pan, true);
        state.current = Some(Segment::Words(run));
    }

    /// Merge one vendor state write into the open vendor run, or into the
    /// vendor run at the back of the queue when it is still pending.
    fn push_vendor(state: &mut QueueState, request: u8, value: u16, index: u16) {
        if let Some(Segment::Vendors(run)) = state.current.as_mut() {
            run.push(request, value, index);
            return;
        }
        if state.current.is_none() {
            if let Some(Segment::Vendors(run)) = state.segments.back_mut() {
                run.push(request, value, index);
                return;
            }
        }
        Self::seal_current(state);
        let mut run = VendorSegment::default();
        run.push(request, value, index);
        state.current = Some(Segment::Vendors(run));
    }

    /// Merge word state into the pending word run. This never waits.
    fn push_fader_state(&self, addr: u16, level: u16, pan: u16) -> Result<(), Error> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(writer_stopped());
        }
        {
            let mut state = self.state.lock().unwrap();
            Self::push_fader(&mut state, addr, level, pan);
            self.cv.notify_one();
        }
        Ok(())
    }

    fn push_words(&self, words: impl IntoIterator<Item = (u16, u16)>) -> Result<(), Error> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(writer_stopped());
        }
        {
            let mut state = self.state.lock().unwrap();
            for (addr, value) in words {
                Self::push_word(&mut state, addr, value, true);
            }
            self.cv.notify_one();
        }
        Ok(())
    }

    /// Merge vendor state into the pending vendor run. This never waits.
    fn push_vendor_state(&self, writes: impl IntoIterator<Item = (u8, u16, u16)>) -> Result<(), Error> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(writer_stopped());
        }
        {
            let mut state = self.state.lock().unwrap();
            for (request, value, index) in writes {
                Self::push_vendor(&mut state, request, value, index);
            }
            self.cv.notify_one();
        }
        Ok(())
    }

    /// Merge an ordered batch into the pending runs. The batch is classified
    /// under one lock, so the writer cannot split it while it is enqueued.
    fn push_batch(&self, ops: impl IntoIterator<Item = BatchOp>) -> Result<(), Error> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(writer_stopped());
        }
        {
            let mut state = self.state.lock().unwrap();
            for op in ops {
                match op {
                    BatchOp::Word(addr, value) => {
                        Self::push_word(&mut state, addr, value, true);
                    }
                    BatchOp::Fader(addr, level, pan) => {
                        Self::push_fader(&mut state, addr, level, pan);
                    }
                    BatchOp::Vendor {
                        request,
                        value,
                        index,
                    } => Self::push_vendor(&mut state, request, value, index),
                }
            }
            self.cv.notify_one();
        }
        Ok(())
    }

    /// Seal the open state and queue one barrier after it.
    fn push_barrier(&self, cmd: WriterCommand) -> Result<(), Error> {
        let mut state = self.state.lock().unwrap();
        let deadline = Instant::now() + CONTROL_IO_DRAIN_TIMEOUT;
        loop {
            let need = 1 + usize::from(state.current.is_some());
            if state.segments.len() + need <= WORKER_QUEUE_CAP {
                break;
            }
            if self.closed.load(Ordering::Relaxed) {
                return Err(writer_stopped());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Io(std::io::Error::other(
                    "control-I/O queue did not drain",
                )));
            }
            let (next, _) = self.cv.wait_timeout(state, remaining).unwrap();
            state = next;
        }
        if self.closed.load(Ordering::Relaxed) {
            return Err(writer_stopped());
        }
        Self::seal_current(&mut state);
        state.segments.push_back(Segment::Barrier(cmd));
        self.cv.notify_one();
        Ok(())
    }

    fn recv(&self) -> Option<Segment> {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some(segment) = state.segments.pop_front() {
                self.busy.store(true, Ordering::Relaxed);
                self.cv.notify_all();
                return Some(segment);
            }
            if state.current.is_some() {
                self.busy.store(true, Ordering::Relaxed);
                return state.current.take();
            }
            if self.closed.load(Ordering::Relaxed) {
                return None;
            }
            state = self.cv.wait(state).unwrap();
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.cv.notify_all();
    }
}

/// One executed unit of the device write stream, in execution order.
///
/// A word run is recorded as one frame holding the run's expanded words;
/// the pacing layer may split the run into smaller bursts on the wire.
/// Recording happens on the worker paths only; the synchronous fallback
/// (`exec_batch_inline`) is not recorded. The log is a test and
/// differential oracle: it shows what the sink received, after the
/// journal's coalescing, which setter-level records cannot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WireFrame {
    Words(Vec<(u16, u16)>),
    Vendor {
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: Vec<u8>,
    },
    Flush,
}

/// Control-I/O worker handle. The calling thread queues words and vendor
/// requests and returns; the worker executes them in submission order
/// and owns the burst cadence.
pub(crate) struct AsyncWriter {
    queue: Arc<WorkerQueue>,
    join: Mutex<Option<JoinHandle<()>>>,
}

type FrameLog = Arc<Mutex<Vec<WireFrame>>>;

fn record(log: &Option<FrameLog>, frame: WireFrame) {
    if let Some(log) = log {
        log.lock().unwrap().push(frame);
    }
}

impl AsyncWriter {
    pub(crate) fn new(sink: Arc<Mutex<Box<dyn ControlSink>>>) -> Option<Self> {
        Self::with_frame_log(sink, None)
    }

    /// Start a worker that appends every executed frame to `log`.
    /// Production backends use [`AsyncWriter::new`] and record nothing.
    pub(crate) fn new_with_frame_log(
        sink: Arc<Mutex<Box<dyn ControlSink>>>,
        log: FrameLog,
    ) -> Option<Self> {
        Self::with_frame_log(sink, Some(log))
    }

    fn with_frame_log(
        sink: Arc<Mutex<Box<dyn ControlSink>>>,
        frame_log: Option<FrameLog>,
    ) -> Option<Self> {
        let queue = Arc::new(WorkerQueue::new());
        let worker_queue = Arc::clone(&queue);
        match thread::Builder::new()
            .name("totalcontrol-control-io".into())
            .spawn(move || writer_loop(worker_queue, sink, frame_log))
        {
            Ok(join) => Some(Self {
                queue,
                join: Mutex::new(Some(join)),
            }),
            Err(e) => {
                log::warn!("Starting the control-I/O worker failed: {e:?}");
                None
            }
        }
    }

    pub(crate) fn send_words(&self, words: Vec<(u16, u16)>) -> Result<(), Error> {
        self.queue.push_words(words)
    }

    /// Queue one fader record without coalescing its two words.
    pub(crate) fn send_fader(&self, addr: u16, level: u16, pan: u16) -> Result<(), Error> {
        self.queue.push_fader_state(addr, level, pan)
    }

    pub(crate) fn send_batch(&self, ops: Vec<BatchOp>) -> Result<(), Error> {
        if ops.is_empty() {
            return Ok(());
        }
        // A batch is an ordered sequence of words and vendor state. Words
        // and vendor state merge into their own open run, so a vendor write
        // never overtakes queued words while repeated state to one device
        // key collapses to its latest value. A payload or a reply is an
        // action and stays a barrier.
        self.queue.push_batch(ops)
    }

    pub(crate) fn send_vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<(), Error> {
        // An output request with no payload is a state write and coalesces
        // by `(request, index)`. A request that carries a payload is an
        // action and stays an ordered barrier.
        if direction == Direction::Out && data.is_empty() {
            return self
                .queue
                .push_vendor_state(std::iter::once((request, value, index)));
        }
        self.queue.push_barrier(WriterCommand::Vendor {
            request,
            direction,
            value,
            index,
            data: data.to_vec(),
            reply: None,
        })
    }

    /// Whether a write is queued or still being paced out. A status read
    /// serves a cached value while this is true rather than blocking behind
    /// the write burst.
    pub(crate) fn has_pending(&self) -> bool {
        self.queue.has_pending()
    }

    pub(crate) fn request_vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let (tx, rx) = mpsc::channel();
        self.queue.push_barrier(WriterCommand::Vendor {
            request,
            direction,
            value,
            index,
            data: data.to_vec(),
            reply: Some(tx),
        })?;
        match rx.recv() {
            Ok(Ok(bytes)) => Ok(bytes),
            Ok(Err(e)) => Err(Error::Io(std::io::Error::other(e))),
            Err(_) => Err(writer_stopped()),
        }
    }

    /// Sync point for tests and explicit flushes.
    #[allow(dead_code)]
    pub(crate) fn flush(&self) -> Result<(), Error> {
        let (tx, rx) = mpsc::channel();
        self.queue.push_barrier(WriterCommand::Flush(tx))?;
        match rx.recv_timeout(CONTROL_IO_DRAIN_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(Error::Io(std::io::Error::other(e))),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(Error::Io(
                std::io::Error::other("control-I/O flush timed out"),
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(writer_stopped()),
        }
    }
}

impl Drop for AsyncWriter {
    fn drop(&mut self) {
        self.queue.close();
        if let Some(join) = self.join.lock().unwrap().take() {
            let _ = join.join();
        }
    }
}

fn writer_stopped() -> Error {
    Error::Io(std::io::Error::other("control-I/O worker stopped"))
}

fn writer_loop(
    queue: Arc<WorkerQueue>,
    sink: Arc<Mutex<Box<dyn ControlSink>>>,
    frame_log: Option<FrameLog>,
) {
    while let Some(segment) = queue.recv() {
        match segment {
            Segment::Words(run) => execute_words(&sink, &run, &frame_log),
            Segment::Vendors(run) => execute_vendors(&sink, &run.writes, &frame_log),
            Segment::Barrier(command) => execute_barrier(&queue, &sink, command, &frame_log),
        }
        queue.mark_idle();
    }
}

/// Send one coalesced value run with the device pacing.
fn execute_words(
    sink: &Arc<Mutex<Box<dyn ControlSink>>>,
    run: &WordSegment,
    frame_log: &Option<FrameLog>,
) {
    if frame_log.is_some() {
        let mut words = Vec::new();
        for entry in &run.entries {
            entry.append(&mut words);
        }
        record(frame_log, WireFrame::Words(words));
    }
    let _ = paced_entries(sink, &run.entries);
}

/// Send one coalesced vendor state run in order.
fn execute_vendors(
    sink: &Arc<Mutex<Box<dyn ControlSink>>>,
    writes: &[(u8, u16, u16)],
    frame_log: &Option<FrameLog>,
) {
    for &(request, value, index) in writes {
        record(
            frame_log,
            WireFrame::Vendor {
                request,
                direction: Direction::Out,
                value,
                index,
                data: Vec::new(),
            },
        );
        if let Err(e) = sink
            .lock()
            .unwrap()
            .vendor(request, Direction::Out, value, index, &[])
        {
            log::warn!("Vendor write 0x{request:02x} failed: {e:?}");
        }
    }
}

/// Execute one barrier in submission order. The state sealed before it has
/// already been sent, so a read or flush observes every earlier write.
fn execute_barrier(
    queue: &WorkerQueue,
    sink: &Arc<Mutex<Box<dyn ControlSink>>>,
    cmd: WriterCommand,
    frame_log: &Option<FrameLog>,
) {
    match cmd {
        WriterCommand::Vendor {
            request,
            direction,
            value,
            index,
            data,
            reply,
        } => {
            record(
                frame_log,
                WireFrame::Vendor {
                    request,
                    direction,
                    value,
                    index,
                    data: data.clone(),
                },
            );
            let result = sink
                .lock()
                .unwrap()
                .vendor(request, direction, value, index, &data)
                .map_err(|e| format!("{e:?}"));
            match reply {
                Some(reply) => {
                    let _ = reply.send(result);
                }
                None => {
                    if let Err(e) = result {
                        log::warn!("Vendor write 0x{request:02x} failed: {e}");
                    }
                }
            }
        }
        WriterCommand::Flush(reply) => {
            record(frame_log, WireFrame::Flush);
            // The flush reply is the drained postcondition: a caller
            // that sees it must also see the writer idle. Clear busy
            // before replying; work queued behind the barrier still
            // reads as pending through the queue itself.
            queue.mark_idle();
            let _ = reply.send(Ok(()));
        }
    }
}

/// Execute an ordered batch without a worker (the synchronous fallback):
/// word runs are paced, vendor writes execute in their place.
pub(crate) fn exec_batch_inline<T: ControlSink + ?Sized>(
    sink: &Mutex<Box<T>>,
    ops: &[BatchOp],
) -> Result<(), Error> {
    let mut entries: Vec<WordEntry> = Vec::new();
    for op in ops {
        match op {
            BatchOp::Word(addr, value) => entries.push(WordEntry::Word(*addr, *value)),
            BatchOp::Fader(addr, level, pan) => {
                entries.push(WordEntry::Fader(*addr, *level, *pan));
            }
            BatchOp::Vendor {
                request,
                value,
                index,
            } => {
                paced_entries(sink, &entries)?;
                entries.clear();
                sink.lock()
                    .unwrap()
                    .vendor(*request, Direction::Out, *value, *index, &[])?;
            }
        }
    }
    paced_entries(sink, &entries)
}

/// Send a word list in ABI-sized bursts, pacing each burst so the
/// device FIFO can drain.
pub(crate) fn paced_words<T: ControlSink + ?Sized>(
    sink: &Mutex<Box<T>>,
    words: &[(u16, u16)],
) -> Result<(), Error> {
    let entries: Vec<WordEntry> = words
        .iter()
        .map(|&(addr, value)| WordEntry::Word(addr, value))
        .collect();
    paced_entries(sink, &entries)
}

/// Send ordered values in ABI-sized bursts.  A fader record is never split
/// across a burst boundary, so its level and pan always arrive together.
fn paced_entries<T: ControlSink + ?Sized>(
    sink: &Mutex<Box<T>>,
    entries: &[WordEntry],
) -> Result<(), Error> {
    let mut chunk: Vec<(u16, u16)> = Vec::with_capacity(IF1_WRITE_CHUNK);
    for entry in entries {
        if !chunk.is_empty() && chunk.len() + entry.len() > IF1_WRITE_CHUNK {
            send_chunk(sink, &mut chunk)?;
        }
        entry.append(&mut chunk);
    }
    send_chunk(sink, &mut chunk)
}

fn send_chunk<T: ControlSink + ?Sized>(
    sink: &Mutex<Box<T>>,
    chunk: &mut Vec<(u16, u16)>,
) -> Result<(), Error> {
    if chunk.is_empty() {
        return Ok(());
    }
    let result = sink.lock().unwrap().write_words(chunk);
    if let Err(e) = &result {
        log::warn!(
            "IF1 burst of {} words starting 0x{:04x} failed: {e:?}",
            chunk.len(),
            chunk.first().map(|w| w.0).unwrap_or(0)
        );
        return result;
    }
    // Small bursts are the live-parameter path; a full 63-word scene burst
    // needs the device's drain time.
    let gap = if chunk.len() <= 8 {
        IF1_WRITE_GAP
    } else {
        IF1_WRITE_BURST_GAP
    };
    chunk.clear();
    std::thread::sleep(gap);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[derive(Clone, Debug, PartialEq)]
    enum Observed {
        Words(Vec<(u16, u16)>),
        Vendor(u8, u16, u16),
    }

    struct RecordingSink {
        log: Arc<Mutex<Vec<Observed>>>,
        /// Signals the first `write_words` call and blocks until released.
        gate: Option<Arc<Gate>>,
    }

    struct Gate {
        started: Mutex<Option<mpsc::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl ControlSink for RecordingSink {
        fn vendor(
            &self,
            request: u8,
            _direction: Direction,
            value: u16,
            index: u16,
            _data: &[u8],
        ) -> Result<Vec<u8>, Error> {
            self.log
                .lock()
                .unwrap()
                .push(Observed::Vendor(request, value, index));
            Ok(Vec::new())
        }

        fn write_words(&self, words: &[(u16, u16)]) -> Result<(), Error> {
            if let Some(gate) = &self.gate {
                if let Ok(mut started) = gate.started.lock() {
                    if let Some(started) = started.take() {
                        let _ = started.send(());
                    }
                }
                let release = gate.release.lock().unwrap();
                let _ = release.recv_timeout(Duration::from_secs(5));
            }
            self.log
                .lock()
                .unwrap()
                .push(Observed::Words(words.to_vec()));
            Ok(())
        }
    }

    fn writer_with(
        log: &Arc<Mutex<Vec<Observed>>>,
        gate: Option<Arc<Gate>>,
    ) -> AsyncWriter {
        AsyncWriter::new(Arc::new(Mutex::new(Box::new(RecordingSink {
            log: Arc::clone(log),
            gate,
        }))))
        .expect("worker starts")
    }

    fn observed_words(log: &Arc<Mutex<Vec<Observed>>>) -> Vec<(u16, u16)> {
        log.lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                Observed::Words(words) => Some(words.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn observed_vendors(log: &Arc<Mutex<Vec<Observed>>>) -> Vec<(u8, u16, u16)> {
        log.lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                Observed::Vendor(request, value, index) => Some((*request, *value, *index)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_word_run_keeps_the_latest_value_per_address() {
        let mut run = WordSegment::default();
        run.push_word(0x1000, 1, true);
        run.push_word(0x1004, 2, true);
        run.push_word(0x1000, 3, true);

        assert_eq!(run.words(), vec![(0x1000, 3), (0x1004, 2)]);
    }

    #[test]
    fn a_fader_record_keeps_the_level_and_pan_adjacent() {
        let mut run = WordSegment::default();
        run.push_fader(0x12e0, 0xfc40, 0x0008, true);
        assert_eq!(run.words(), vec![(0x12e0, 0xfc40), (0x12e0, 0x0008)]);
    }

    #[test]
    fn a_repeated_fader_record_replaces_the_whole_pair() {
        let mut run = WordSegment::default();
        run.push_fader(0x12e0, 0xfc40, 0x0008, true);
        run.push_fader(0x12e0, 0xf000, 0x0010, true);
        assert_eq!(
            run.words(),
            vec![(0x12e0, 0xf000), (0x12e0, 0x0010)],
            "a repeated record must not leave the old pan behind"
        );
    }

    #[test]
    fn fader_records_share_one_large_burst_and_never_straddle_a_boundary() {
        let mut run = WordSegment::default();
        let records = IF1_WRITE_CHUNK / 2 + 4;
        for index in 0..records {
            run.push_fader(0x1000 + index as u16, 0xfc40, 0x0008, true);
        }
        let entries = &run.entries;
        let mut chunk: Vec<(u16, u16)> = Vec::new();
        let mut bursts = 0;
        for entry in entries {
            if !chunk.is_empty() && chunk.len() + entry.len() > IF1_WRITE_CHUNK {
                assert!(chunk.len() <= IF1_WRITE_CHUNK);
                bursts += 1;
                chunk.clear();
            }
            entry.append(&mut chunk);
        }
        if !chunk.is_empty() {
            bursts += 1;
        }
        assert_eq!(
            bursts,
            (entries.len() * 2).div_ceil(IF1_WRITE_CHUNK),
            "fader records must fill whole bursts, not one burst each"
        );
        assert!(
            bursts < records,
            "the run must batch multiple records into one burst"
        );
    }

    #[test]
    fn a_word_merges_into_the_pending_run_at_the_back() {
        // The writer can take the open run before popping it from the queue.
        // A later word still merges into that pending run instead of forming
        // a second backlog entry.
        let mut run = WordSegment::default();
        run.push_word(0x1000, 1, true);
        let mut state = QueueState {
            segments: VecDeque::from([Segment::Words(run)]),
            current: None,
        };
        WorkerQueue::push_word(&mut state, 0x1000, 2, true);

        assert!(state.current.is_none());
        assert_eq!(state.segments.len(), 1);
        match &state.segments[0] {
            Segment::Words(run) => assert_eq!(run.words(), vec![(0x1000, 2)]),
            _ => panic!("the word run stays at the back"),
        }
    }

    #[test]
    fn a_barrier_prevents_merging_a_word_before_it() {
        let mut run = WordSegment::default();
        run.push_word(0x1000, 1, true);
        let (tx, _rx) = mpsc::channel();
        let mut state = QueueState {
            segments: VecDeque::from([
                Segment::Words(run),
                Segment::Barrier(WriterCommand::Flush(tx)),
            ]),
            current: None,
        };
        WorkerQueue::push_word(&mut state, 0x1000, 2, true);

        // The later word starts a new run after the barrier.
        assert_eq!(state.segments.len(), 2);
        match state.current.as_ref().expect("a new open run") {
            Segment::Words(run) => assert_eq!(run.words(), vec![(0x1000, 2)]),
            _ => panic!("the later word starts a new run"),
        }
    }

    #[test]
    fn a_vendor_run_keeps_the_latest_value_per_request_and_index() {
        let mut run = VendorSegment::default();
        run.push(0x12, 4, 7);
        run.push(0x12, 5, 7);
        run.push(0x13, 6, 8);

        assert_eq!(run.writes, vec![(0x12, 5, 7), (0x13, 6, 8)]);
    }

    #[test]
    fn a_slow_sink_does_not_block_state_writes_and_the_latest_value_wins() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let gate = Arc::new(Gate {
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(release_rx),
        });
        let writer = writer_with(&log, Some(Arc::clone(&gate)));

        // The first write takes the sink and blocks inside it.
        writer
            .send_words(vec![(0x2000, 0)])
            .expect("first state write");
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the sink started");

        // While the sink is blocked, a fast producer keeps submitting. Every
        // write targets the same key, so the segment stays bounded by one
        // entry and the producer never waits for the device.
        let started = Instant::now();
        for value in 0..10_000u16 {
            writer
                .send_words(vec![(0x1000, value)])
                .expect("state write");
        }
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "state writes waited for the sink: {:?}",
            started.elapsed()
        );

        // The gate applies to each sink call; release the first write and
        // the coalesced run that follows it.
        for _ in 0..4 {
            release_tx.send(()).expect("release the sink");
        }
        writer.flush().expect("flush");
        let words = observed_words(&log);
        assert!(words.contains(&(0x2000, 0)));
        assert_eq!(
            words.iter().filter(|(addr, _)| *addr == 0x1000).count(),
            1,
            "the backlogged writes must coalesce to one value"
        );
        assert_eq!(words.iter().rev().find(|(addr, _)| *addr == 0x1000), Some(&(0x1000, 9999)));
    }

    /// A status read keys on a write being queued OR still being paced out.
    /// The queue can be empty while the writer is inside a slow burst; the
    /// busy flag must keep `has_pending` true until the burst finishes.
    #[test]
    fn has_pending_covers_an_in_flight_burst() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let gate = Arc::new(Gate {
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(release_rx),
        });
        let writer = writer_with(&log, Some(gate));

        assert!(!writer.has_pending(), "an idle writer has nothing pending");

        writer.send_words(vec![(0x2000, 0)]).expect("state write");
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the sink started");
        // The writer is inside the burst; the queue itself is empty.
        assert!(writer.has_pending(), "an in-flight burst is pending");

        release_tx.send(()).expect("release the sink");
        writer.flush().expect("flush");
        assert!(!writer.has_pending(), "a drained writer is idle");
    }

    #[test]
    fn a_flush_barrier_splits_state_at_its_position() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let writer = writer_with(&log, None);

        writer.send_words(vec![(0x1000, 1)]).expect("first");
        writer.flush().expect("first barrier");
        writer.send_words(vec![(0x1000, 2)]).expect("second");
        writer.flush().expect("second barrier");

        assert_eq!(observed_words(&log), vec![(0x1000, 1), (0x1000, 2)]);
    }

    #[test]
    fn a_control_read_is_a_barrier_after_pending_state() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let writer = writer_with(&log, None);

        writer.send_words(vec![(0x1000, 1)]).expect("state write");
        let reply = writer
            .request_vendor(0x11, Direction::In, 0, 0, &[0u8; 4])
            .expect("control read");
        assert!(reply.is_empty());

        assert_eq!(
            *log.lock().unwrap(),
            vec![
                Observed::Words(vec![(0x1000, 1)]),
                Observed::Vendor(0x11, 0, 0),
            ]
        );
    }

    #[test]
    fn vendor_state_coalesces_by_request_and_index() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let writer = writer_with(&log, None);

        writer
            .send_vendor(0x12, Direction::Out, 1, 5, &[])
            .expect("first vendor state");
        writer
            .send_vendor(0x12, Direction::Out, 2, 5, &[])
            .expect("second vendor state");
        writer.flush().expect("flush");

        assert_eq!(observed_vendors(&log), vec![(0x12, 2, 5)]);
    }

    #[test]
    fn a_batch_preserves_the_order_of_word_and_vendor_runs() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let writer = writer_with(&log, None);

        writer
            .send_batch(vec![
                BatchOp::Word(0x1000, 1),
                BatchOp::Vendor {
                    request: 0x12,
                    value: 3,
                    index: 7,
                },
                BatchOp::Word(0x1000, 2),
            ])
            .expect("batch");
        writer.flush().expect("flush");

        assert_eq!(
            *log.lock().unwrap(),
            vec![
                Observed::Words(vec![(0x1000, 1)]),
                Observed::Vendor(0x12, 3, 7),
                Observed::Words(vec![(0x1000, 2)]),
            ]
        );
    }

    #[test]
    fn a_fader_record_batch_keeps_the_level_and_pan() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let writer = writer_with(&log, None);
        writer
            .send_batch(vec![BatchOp::Fader(0x12e0, 0xfc40, 0x0008)])
            .expect("fader record");
        writer.flush().expect("flush");
        assert_eq!(
            observed_words(&log),
            vec![(0x12e0, 0xfc40), (0x12e0, 0x0008)]
        );
    }

    #[test]
    fn a_large_fader_batch_stays_one_word_run() {
        let queue = WorkerQueue::new();
        let ops: Vec<BatchOp> = (0..700u16)
            .map(|index| BatchOp::Fader(0x2000 + index, 0xfc40, 0x0008))
            .collect();
        queue.push_batch(ops).expect("batch");
        let state = queue.state.lock().unwrap();
        assert!(state.segments.is_empty(), "a fader record must not seal a run");
        match state.current.as_ref().expect("one open run") {
            Segment::Words(run) => assert_eq!(run.entries.len(), 700),
            _ => panic!("the batch is one word run"),
        }
    }

    #[test]
    fn many_fader_records_share_large_bursts() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let writer = writer_with(&log, None);
        let records = 300u16;
        let ops: Vec<BatchOp> = (0..records)
            .map(|index| BatchOp::Fader(0x2000 + index, 0xfc40, 0x0008))
            .collect();
        writer.send_batch(ops).expect("fader records");
        writer.flush().expect("flush");

        let bursts: Vec<Vec<(u16, u16)>> = log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                Observed::Words(words) => Some(words.clone()),
                _ => None,
            })
            .collect();
        assert!(
            bursts.len() < records as usize / 4,
            "fader records must batch into large bursts, got {} bursts",
            bursts.len()
        );
        for burst in &bursts {
            assert!(burst.len() <= IF1_WRITE_CHUNK);
            for pair in burst.chunks_exact(2) {
                assert_eq!(pair[0].0, pair[1].0, "a fader pair was split");
            }
        }
        assert_eq!(observed_words(&log).len(), records as usize * 2);
        // Every record keeps its level and pan in that order.
        let words = observed_words(&log);
        for (index, pair) in words.chunks_exact(2).enumerate() {
            assert_eq!(pair[0], (0x2000 + index as u16, 0xfc40));
            assert_eq!(pair[1], (0x2000 + index as u16, 0x0008));
        }
    }

    #[test]
    fn a_later_batch_coalesces_with_the_open_run() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let writer = writer_with(&log, None);

        writer
            .send_batch(vec![BatchOp::Word(0x1000, 1), BatchOp::Word(0x1004, 4)])
            .expect("first batch");
        writer
            .send_batch(vec![BatchOp::Word(0x1000, 2)])
            .expect("second batch");
        writer.flush().expect("flush");

        assert_eq!(
            *log.lock().unwrap(),
            vec![Observed::Words(vec![(0x1000, 2), (0x1004, 4)])]
        );
    }

    #[test]
    fn the_frame_log_records_executed_frames_in_order() {
        let sink_log = Arc::new(Mutex::new(Vec::new()));
        let frames: FrameLog = Arc::new(Mutex::new(Vec::new()));
        let writer = AsyncWriter::new_with_frame_log(
            Arc::new(Mutex::new(Box::new(RecordingSink {
                log: Arc::clone(&sink_log),
                gate: None,
            }))),
            Arc::clone(&frames),
        )
        .expect("worker starts");

        writer.send_words(vec![(0x1000, 7)]).expect("words");
        writer
            .send_vendor(0x12, Direction::Out, 0x4000, 3, &[])
            .expect("vendor state");
        writer.flush().expect("flush");

        assert_eq!(
            *frames.lock().unwrap(),
            vec![
                WireFrame::Words(vec![(0x1000, 7)]),
                WireFrame::Vendor {
                    request: 0x12,
                    direction: Direction::Out,
                    value: 0x4000,
                    index: 3,
                    data: Vec::new(),
                },
                WireFrame::Flush,
            ]
        );
    }
}
