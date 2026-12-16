use std::{
    error::Error,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
};

use pyglot::{lexer::GlobalScannerPlan, parser::ParserPlan, syntax::lexer as lexer_source};

use crate::structural_query::{
    StructuralQuerySession, StructuralQueryStatus, StructuralQueryViewModel,
};

const MAX_DEFINITION_BYTES: usize = 64 * 1024;
const MAX_INPUT_BYTES: usize = 64 * 1024;

struct RebuildRequest {
    document_revision: u64,
    query_revision: u64,
    grammar: String,
    lexer: String,
    input: String,
    query: String,
}

struct QueryRequest {
    document_revision: u64,
    query_revision: u64,
    query: String,
}

#[derive(Default)]
struct PendingWork {
    /// A single replaceable rebuild slot prevents rapid source edits from
    /// accumulating parser jobs behind an older parse.
    rebuild: Option<RebuildRequest>,
    /// A single replaceable query slot coalesces typing to the latest revision.
    query: Option<QueryRequest>,
    shutdown: bool,
}

/// What the worker has published, and which publications were verdicts.
///
/// A retained snapshot on its own cannot tell a real explanation apart from a
/// superseded placeholder: both travel as `StructuralQueryStatus::DocumentUnavailable`,
/// so the placeholder text is indistinguishable from the reason a document genuinely
/// cannot be viewed. `substantive_revisions` records the revisions of the newest
/// snapshot the worker reached by actually deciding an outcome, and it survives the
/// host taking the snapshot, so a later orphan cannot refill a slot an explanation
/// already filled.
struct PublishedState {
    /// At most one result snapshot is retained; newer complete results replace
    /// stale ones if the UI has not polled between frames.
    snapshot: Option<StructuralQueryViewModel>,
    /// Revisions of the most recent substantive verdict ever published, if any.
    substantive_revisions: Option<(u64, u64)>,
}

impl PublishedState {
    /// Whether a substantive verdict exists for exactly these revisions.
    fn has_substantive_verdict_for(&self, document_revision: u64, query_revision: u64) -> bool {
        self.substantive_revisions == Some((document_revision, query_revision))
    }
}

/// Mailbox between the host and the single worker thread that owns the plans.
///
/// Contract: a document revision is a monotonic identifier of a grammar snapshot
/// and a query revision is a monotonic identifier of a query snapshot. Rebuild work
/// for a document revision lower than the newest one this mailbox has accepted is
/// stale by definition, and query work is meaningful only against the document
/// revision the mailbox holds now: a query is evaluated against the document
/// snapshot loaded by the rebuild that raised that revision, and a query naming a
/// revision the worker has not loaded can never be evaluated. So
/// `publish_rebuild` rejects a lower document revision, while `publish_query` and
/// `invalidate_query` accept only the document revision the mailbox currently
/// holds; a rejected request is not stored in the mailbox and advances no revision
/// counter, not even the query counter. That makes the ordering a property the
/// mailbox enforces rather than a habit of the current host, and it is what the
/// staleness arms in `run_document` and `next_action` already assume when they
/// compare revisions.
///
/// Rejection is silent to the caller because these entry points are not polled: the
/// host learns outcomes only by polling the published state, and a rejected request
/// stores nothing and publishes nothing of its own, and it moves no counter, so the
/// revisions a later result is attributed to stay exactly as the last accepted
/// request left them. A rejected query names a document revision the worker has not
/// loaded, and the host does re-issue it: the rebuild published for the newer
/// document carries the current query text, which is what raises the revision the
/// mailbox holds.
///
/// `shutdown` is exempt from the rule and still advances the newest document
/// revision past the last accepted one, which leaves every later request stale
/// under this rule as well; that matches a shut-down mailbox evaluating nothing.
/// Shutdown is terminal for this shared state, never a state to recover from.
struct WorkerShared {
    pending: Mutex<PendingWork>,
    work_ready: Condvar,
    latest_document_revision: AtomicU64,
    latest_query_revision: AtomicU64,
    published: Mutex<PublishedState>,
}

impl WorkerShared {
    /// Whether a request naming `document_revision` may enter the mailbox.
    ///
    /// A revision equal to the newest accepted one is current and accepted; only a
    /// lower revision is stale. Side-effect free on purpose, so a rejection cannot
    /// have stored anything or advanced a counter by the time it returns false.
    fn accepts_document_revision(&self, document_revision: u64) -> bool {
        document_revision >= self.latest_document_revision.load(Ordering::Acquire)
    }

    /// Whether `document_revision` names the document revision this mailbox holds
    /// now, the snapshot the worker loads or has loaded, raised by `publish_rebuild`
    /// and pushed one step past the last accepted one by `shutdown`.
    ///
    /// A query answer only exists against that snapshot, so query entry points use
    /// this instead of the monotonic rule above. The equality also carries the
    /// shutdown step: after a shutdown no document revision, including the last one
    /// ever accepted, is current for query work any more. Side-effect free on
    /// purpose, so a rejection cannot have stored anything or advanced a counter.
    fn holds_document_revision(&self, document_revision: u64) -> bool {
        document_revision == self.latest_document_revision.load(Ordering::Acquire)
    }

    /// Queue a rebuild of a grammar snapshot, or reject it as stale; see the
    /// `WorkerShared` contract. A rejected request reaches the mailbox as nothing
    /// and advances neither the document nor the query counter.
    fn publish_rebuild(&self, request: RebuildRequest) {
        if !self.accepts_document_revision(request.document_revision) {
            return;
        }
        self.latest_document_revision
            .store(request.document_revision, Ordering::Release);
        self.latest_query_revision
            .store(request.query_revision, Ordering::Release);
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        pending.rebuild = Some(request);
        pending.query = None;
        drop(pending);
        self.work_ready.notify_one();
    }

    /// Queue a query snapshot for the document revision the mailbox currently holds,
    /// or reject it when it names any other document revision, a lower one the
    /// mailbox replaced or a newer one it has not loaded; see the `WorkerShared`
    /// contract. A rejected request is not queued and does not advance the document
    /// or the query counter, so it cannot become the revisions of a published
    /// snapshot: it is taken, dropped and never evaluated, which would leave the
    /// interface pending forever because nothing re-notifies and the host only polls
    /// published state. The host re-issues the query when it publishes the newer
    /// document.
    fn publish_query(&self, request: QueryRequest) {
        if !self.holds_document_revision(request.document_revision) {
            return;
        }
        self.latest_query_revision
            .store(request.query_revision, Ordering::Release);
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        pending.query = Some(request);
        drop(pending);
        self.work_ready.notify_one();
    }

    /// Clear queued query work for the document revision the mailbox currently
    /// holds, or reject the request when it names any other document revision, for
    /// the same reason as `publish_query`; see the `WorkerShared` contract. Reports
    /// whether the
    /// request was accepted, so in-process callers can tell a stale revision from
    /// a mailbox with nothing to clear; the host sees neither, because it only
    /// polls published state. A rejected request clears nothing and advances no
    /// counter.
    fn invalidate_query(&self, document_revision: u64, query_revision: u64) -> bool {
        if !self.holds_document_revision(document_revision) {
            return false;
        }
        self.latest_query_revision
            .store(query_revision, Ordering::Release);
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if pending
            .query
            .as_ref()
            .is_some_and(|request| request.document_revision == document_revision)
        {
            pending.query = None;
        }
        drop(pending);
        self.work_ready.notify_one();
        true
    }

    fn take_latest_result(&self) -> Option<StructuralQueryViewModel> {
        self.published
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .snapshot
            .take()
    }

    /// Publish a verdict the worker actually reached, a result set or a refusal,
    /// and record the revisions it answers.
    fn publish_result(&self, result: StructuralQueryViewModel) {
        let mut published = self
            .published
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        published.substantive_revisions = Some((result.document_revision, result.query_revision));
        published.snapshot = Some(result);
    }

    /// Fill the silence an abandoned query leaves behind, and only that silence.
    ///
    /// Invariant: a placeholder may fill a silence, never displace an explanation.
    /// A substantive verdict already published for these revisions is kept, so an
    /// orphaned query cannot overwrite, say, "target input exceeds the 64 KiB
    /// structural-view limit" with "query superseded before evaluation".
    fn publish_superseded_placeholder(&self, document_revision: u64, query_revision: u64) {
        let mut published = self
            .published
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if published.has_substantive_verdict_for(document_revision, query_revision) {
            return;
        }
        published.snapshot = Some(StructuralQueryViewModel::unavailable(
            document_revision,
            query_revision,
            "query superseded before evaluation".into(),
        ));
    }

    fn shutdown(&self) {
        self.latest_document_revision.fetch_add(1, Ordering::AcqRel);
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        pending.shutdown = true;
        drop(pending);
        self.work_ready.notify_one();
    }

    fn wait_for_rebuild(&self) -> Option<RebuildRequest> {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if pending.shutdown {
                return None;
            }
            if let Some(mut rebuild) = pending.rebuild.take() {
                if let Some(query) = pending.query.take() {
                    if query.document_revision == rebuild.document_revision {
                        rebuild.query_revision = query.query_revision;
                        rebuild.query = query.query;
                    }
                }
                return Some(rebuild);
            }
            pending.query = None;
            pending = self
                .work_ready
                .wait(pending)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    fn next_action(
        &self,
        document_revision: u64,
        initial_query: Option<QueryRequest>,
    ) -> NextAction {
        let mut pending_query = initial_query;
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if pending.shutdown {
                return NextAction::Shutdown;
            }
            if let Some(mut rebuild) = pending.rebuild.take() {
                if let Some(query) = pending.query.take() {
                    if query.document_revision == rebuild.document_revision {
                        rebuild.query_revision = query.query_revision;
                        rebuild.query = query.query;
                    }
                }
                return NextAction::Rebuild(rebuild);
            }
            if let Some(query) = pending.query.take() {
                if query.document_revision == document_revision
                    && self.latest_document_revision.load(Ordering::Acquire) == document_revision
                    && self.latest_query_revision.load(Ordering::Acquire) == query.query_revision
                {
                    return NextAction::Evaluate(query);
                }
                // Taking the query above destroyed the only copy of it, so no
                // later step can evaluate or republish that revision. Leaving it
                // unresolved keeps the interface reporting a pending state until
                // the next keystroke happens to enqueue fresh work.
                self.resolve_orphaned_revision(&pending, document_revision);
            }
            if let Some(query) = pending_query.take() {
                if query.document_revision == document_revision
                    && self.latest_document_revision.load(Ordering::Acquire) == document_revision
                    && self.latest_query_revision.load(Ordering::Acquire) == query.query_revision
                {
                    return NextAction::Evaluate(query);
                }
                self.resolve_orphaned_revision(&pending, document_revision);
            }
            pending = self
                .work_ready
                .wait(pending)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    fn is_current(&self, document_revision: u64, query_revision: u64) -> bool {
        self.latest_document_revision.load(Ordering::Acquire) == document_revision
            && self.latest_query_revision.load(Ordering::Acquire) == query_revision
    }

    /// Hand off work that a newer revision superseded before it was evaluated.
    ///
    /// Invariant these hand-offs used to assume: this worker is entered only with
    /// the rebuild it just dequeued and never with an initial query, so a document
    /// revision the mailbox has moved past could only be followed by another
    /// rebuild or by shutdown, which made an evaluation arm look unreachable. That
    /// invariant describes the current call sites, not a property the mailbox
    /// enforces, and this thread belongs to a host process: a panic on a worker thread
    /// aborts the host process over work that merely became stale, so the
    /// unexpected arm now degrades into the failure outcome the surrounding code
    /// already uses for work it could not evaluate.
    ///
    /// The `Evaluate` arm below is reachable when this helper runs for a document
    /// revision the mailbox no longer holds while a newer queued query is waiting,
    /// because that query cannot be evaluated against the stale revision. What
    /// today's call sites never supply is an initial query, so the arm cannot be
    /// reached with work handed in from outside the mailbox. It stays because the condition is one this mailbox does not
    /// enforce, and a worker-thread panic over merely stale work aborts the host
    /// process, so the arm degrades into a published unavailable result attributed to
    /// that query instead of a panic, and the thread then parks on `work_ready`
    /// waiting for the next published rebuild or for shutdown. Nothing is obliged to
    /// signal that condition, which
    /// matches the pre-existing idle behaviour of `wait_for_rebuild` and of the
    /// worker loop: if no rebuild and no shutdown ever arrives, this thread stays
    /// idle rather than producing a result. It holds no lock while parked, so the
    /// mailbox stays reachable and a later publish or shutdown still wakes it.
    fn superseded_action(&self, document_revision: u64) -> WorkerExit {
        match self.next_action(document_revision, None) {
            NextAction::Rebuild(request) => WorkerExit::Rebuild(request),
            NextAction::Shutdown => WorkerExit::Shutdown,
            NextAction::Evaluate(request) => {
                // The mailbox offered a query against a document revision this
                // thread no longer evaluates. Attribute the failure to that query so
                // the pending state it opened is closed, then idle until the next
                // published rebuild or shutdown; see the method contract, because
                // that idle wait has no guaranteed wake-up.
                self.publish_result(StructuralQueryViewModel::unavailable(
                    request.document_revision,
                    request.query_revision,
                    "structural query targets a document revision the worker no longer holds"
                        .into(),
                ));
                match self.wait_for_rebuild() {
                    Some(request) => WorkerExit::Rebuild(request),
                    None => WorkerExit::Shutdown,
                }
            }
        }
    }

    /// Close the pending state a discarded query leaves behind.
    ///
    /// A query taken from the mailbox and dropped because its revisions no longer
    /// describe current work can never be evaluated, and only a published result
    /// ends the hosts waiting state. The interface waits on the newest revisions,
    /// not on the abandoned ones, so this resolves the newest document and query
    /// revisions, and only when the newest document revision is the one this worker
    /// still holds and the mailbox has no rebuild and no query left to evaluate: at
    /// the call site in `next_action` the taken query is already gone from the
    /// mailbox, because the take destroyed the only copy of it, so the queued-query
    /// arm there is reached from the initial-query arm and from
    /// `superseded_action`, not from the query that was just dropped. Queued work
    /// publishes its own result, a document the worker no longer holds cannot answer
    /// the host, and a substantive verdict already published for those revisions is
    /// an explanation this safety net must not displace; see
    /// `publish_superseded_placeholder`.
    /// Re-evaluating the abandoned query against the snapshot
    /// still loaded was rejected because its text belongs to a document revision the
    /// mailbox already replaced, and awaiting a rebuild here was rejected because
    /// shutdown enqueues none.
    fn resolve_orphaned_revision(&self, queued: &PendingWork, worker_document_revision: u64) {
        let document_revision = self.latest_document_revision.load(Ordering::Acquire);
        let query_revision = self.latest_query_revision.load(Ordering::Acquire);
        if document_revision != worker_document_revision
            || queued.query.is_some()
            || queued.rebuild.is_some()
        {
            return;
        }
        self.publish_superseded_placeholder(document_revision, query_revision);
    }
}

enum NextAction {
    Evaluate(QueryRequest),
    Rebuild(RebuildRequest),
    Shutdown,
}

enum WorkerExit {
    Rebuild(RebuildRequest),
    Shutdown,
}

/// Ceiling on structurally live query workers for this process.
///
/// One worker serves the pane the user is looking at. The remaining slots absorb
/// activations whose thread had not left its engine call yet when the host dropped
/// that worker; see `WorkerCapacity`. An activation rate above what that covers
/// reaches the ceiling, which is the designed outcome rather than a defect: a
/// further activation is refused and says so instead of adding a thread this
/// process cannot stop. A larger ceiling only raises how many abandoned engine
/// calls may run at once, which is the cost the bound exists to cap.
const MAX_LIVE_WORKERS: usize = 4;

/// The population of live workers for this process. Kept as a plain counter rather
/// than a registry of worker identities: nothing in the host has to address a
/// specific live worker, it only has to know whether another one may start, so the
/// counter has no lock to hold while a worker is inside an engine call and no
/// entries left behind by a thread that unwound.
static LIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// Serializes the tests that share this process-global population.
///
/// The ceiling is a property of the process rather than of one workbench, so a test
/// that fills the population to the ceiling races with every test that lets a
/// workbench activate a real worker: the ceiling test then claims fewer slots than it
/// asserts, and the pane test can be refused an activation it does not expect. Each
/// test that can reach `StructuralQueryWorker::new` holds this guard for its whole
/// body. A test of the claim mechanism on its own counter needs no guard, which is
/// why `WorkerCapacity::claim` takes the limit and the counter as arguments.
#[cfg(test)]
static WORKER_POPULATION_TEST_GUARD: Mutex<()> = Mutex::new(());

/// Holds the population guard for one test. Poisoning is discarded rather than
/// propagated: a test that fails while holding the guard must not surface as a
/// second, unrelated failure in the test that waits behind it.
#[cfg(test)]
pub(crate) fn exclusive_worker_population_for_test() -> std::sync::MutexGuard<'static, ()> {
    WORKER_POPULATION_TEST_GUARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The live population, read for the drain a ceiling test has to wait for. A slot is
/// retired by the worker thread, not by the handle's owner, so the test that last
/// held a worker can have returned from its own body while its slot is still claimed.
#[cfg(test)]
pub(crate) fn live_worker_count() -> usize {
    LIVE_WORKERS.load(Ordering::Acquire)
}

/// A claimed slot in that population, released when `release` is called or when the
/// guard is dropped.
///
/// Invariant: a slot covers a worker from the moment `StructuralQueryWorker::new`
/// decides to start its thread until that thread's entry point has run to
/// completion or unwound. It is deliberately *not* released by
/// `StructuralQueryWorker::drop`, which detaches the thread precisely because its
/// engine call cannot be interrupted. A worker still inside `ParserPlan::build` or
/// inside a query evaluation is alive and holds a thread, a parser plan and a
/// structural document, so it still holds its slot. Releasing in the destructor was
/// rejected because the ceiling would then count how many workers were started
/// recently instead of how many are live, and rapid activations would leak threads
/// while the counter read as free.
///
/// A panic is the reason the release is the guard destructor and not a statement
/// after the engine call: an unwinding worker thread would retire no slot, so a few
/// failures would spend the whole population for the rest of the session. The guard
/// lives on the worker thread alone and the destructor of the handle never touches
/// it, so one path retires one slot, and `release` is idempotent so a thread that
/// knows it is finished can retire early without its guard counting it a second
/// time.
struct WorkerCapacity<'a> {
    live: &'a AtomicUsize,
    released: bool,
}

impl<'a> WorkerCapacity<'a> {
    /// Claim one of `limit` slots without blocking, or report that the ceiling is
    /// reached. Only the counter is touched here, so a caller can hold the slot
    /// before attempting anything that could fail.
    fn claim(limit: usize, live: &'a AtomicUsize) -> Option<Self> {
        // The guard is handed out only when the compare-exchange itself moved the
        // counter from a value below the limit to that value plus one, so the
        // counter always counts every live guard and no release can drive it below
        // zero. A provisional fetch_add given back on refusal was rejected: a
        // release racing the give-back let this loop hand out a guard after a
        // decrement, so the counter under-counted that worker, the ceiling was
        // exceeded, and the guard later released a slot it did not own. The
        // unsigned counter wrapped to usize::MAX and refused every activation for
        // the rest of the session with zero live workers.
        let mut held = live.load(Ordering::Acquire);
        loop {
            if held >= limit {
                return None;
            }
            match live.compare_exchange_weak(held, held + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    return Some(Self {
                        live,
                        released: false,
                    })
                }
                Err(current) => held = current,
            }
        }
    }

    /// Retire this slot early, so the only owner of the guard can be the thread
    /// entry point that is about to return. Idempotent, because a release from a
    /// panic unwinding and a release from the normal path must count once.
    fn release(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        self.live.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for WorkerCapacity<'_> {
    fn drop(&mut self) {
        self.release();
    }
}

/// Why an activation was refused.
#[derive(Debug)]
pub(crate) struct WorkerActivationRefused {
    live_limit: usize,
}

impl WorkerActivationRefused {
    /// The text the host publishes for a refused activation. It names the ceiling
    /// and the action that frees a slot, because the host cannot read the
    /// population and has no other way to tell its user what to do next.
    pub(crate) fn message(&self) -> String {
        format!(
            "structural-query worker limit reached: {limit} structural query workers are \
             still running their engine calls; wait for one to finish, or switch to \
             another pane and back, and send the query again",
            limit = self.live_limit
        )
    }
}

impl core::fmt::Display for WorkerActivationRefused {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(&self.message())
    }
}

impl Error for WorkerActivationRefused {}

/// One opt-in worker owns the borrowed plan and its document on the same thread.
/// Its mailbox coalesces pending edits, and no UI callback waits for parser
/// construction, document parsing, query execution, or worker shutdown.
///
/// Population invariant: at most `MAX_LIVE_WORKERS` workers of this process are live
/// at once, where live means its thread has not finished running. An activation
/// that finds the ceiling reached is refused without starting a thread, and it
/// leaves the worker the pane already has untouched; the refusal is published as
/// `StructuralQueryStatus::DocumentUnavailable`, so the user reads why this
/// activation has no result instead of watching a pane wait forever, and every
/// other pane and selection the workbench holds stays as it was. Refusing is better
/// than an unbounded population because each live worker holds an OS thread, a
/// parser plan and a structural document that nothing can interrupt or free early:
/// unbounded growth trades the whole process, and every other pane in it, for
/// activations the user already abandoned. The ceiling cannot stall an activation,
/// because a refusal returns immediately and a worker finishing its engine call
/// retires its slot, so a later activation succeeds as soon as the population
/// shrinks.
pub(crate) struct StructuralQueryWorker {
    shared: Arc<WorkerShared>,
    _thread: Option<JoinHandle<()>>,
}

impl StructuralQueryWorker {
    /// Start a worker, or refuse the activation because the live population already
    /// stands at `MAX_LIVE_WORKERS`; see the type invariant. A refusal is an error
    /// and not a wait, and hosts already publish errors as an unavailable document,
    /// so the calling frame returns with its state intact either way.
    pub(crate) fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let Some(slot) = WorkerCapacity::claim(MAX_LIVE_WORKERS, &LIVE_WORKERS) else {
            return Err(Box::new(WorkerActivationRefused {
                live_limit: MAX_LIVE_WORKERS,
            }));
        };
        let shared = Arc::new(WorkerShared {
            pending: Mutex::new(PendingWork::default()),
            work_ready: Condvar::new(),
            latest_document_revision: AtomicU64::new(0),
            latest_query_revision: AtomicU64::new(0),
            published: Mutex::new(PublishedState {
                snapshot: None,
                substantive_revisions: None,
            }),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("pyglot-structural-query".into())
            .spawn(move || run_worker(worker_shared, slot))
            .map_err(|error| -> Box<dyn Error + Send + Sync> {
                // The slot is retired here and not by unwinding: `slot` moved into
                // the closure that never ran, so dropping it in this frame is the
                // only release this failed start can have.
                format!("could not start structural-query worker: {error}").into()
            })?;
        Ok(Self {
            shared,
            _thread: Some(thread),
        })
    }

    pub(crate) fn rebuild(
        &self,
        document_revision: u64,
        query_revision: u64,
        grammar: String,
        lexer: String,
        input: String,
        query: String,
    ) {
        self.shared.publish_rebuild(RebuildRequest {
            document_revision,
            query_revision,
            grammar,
            lexer,
            input,
            query,
        });
    }

    pub(crate) fn set_query(&self, document_revision: u64, query_revision: u64, query: String) {
        self.shared.publish_query(QueryRequest {
            document_revision,
            query_revision,
            query,
        });
    }

    /// Forwards an invalidation; a stale document revision is rejected and its
    /// result is discarded here, because the host polls published state instead of
    /// reading a return value. See the `WorkerShared` contract.
    pub(crate) fn invalidate_query(&self, document_revision: u64, query_revision: u64) {
        self.shared
            .invalidate_query(document_revision, query_revision);
    }

    pub(crate) fn take_latest(&self) -> Option<StructuralQueryViewModel> {
        self.shared.take_latest_result()
    }
}

impl Drop for StructuralQueryWorker {
    fn drop(&mut self) {
        // Releasing the slot here was rejected twice over: the thread is still
        // running, so the population would be under-counted for exactly the window
        // the bound exists to cover, and the release would then be the only owner of
        // a guard the worker thread also retires, which is a double decrement
        // waiting for a worker that unwinds instead of returning.
        self.shared.shutdown();
        // Dropping the handle detaches; the UI never joins behind in-flight
        // bounded query work or a source rebuild. The detached thread retires its
        // own slot from its capacity guard once its engine call returns or unwinds,
        // so detaching releases capacity without the UI waiting for it.
        self._thread.take();
    }
}

fn run_worker(shared: Arc<WorkerShared>, _capacity: WorkerCapacity<'_>) {
    // The capacity guard is owned by this entry point, not by the handle the host
    // drops, so the live population covers the engine work this thread may still be
    // doing after its host let it go. It retires as this frame ends, which is the
    // one moment that is both immediately after the last engine call and reached by
    // an unwind as well as by a return.
    let mut next_rebuild = None;
    loop {
        let request = match next_rebuild.take() {
            Some(request) => request,
            None => match shared.wait_for_rebuild() {
                Some(request) => request,
                None => return,
            },
        };
        match run_document(request, &shared) {
            WorkerExit::Rebuild(request) => next_rebuild = Some(request),
            WorkerExit::Shutdown => return,
        }
    }
}

fn run_document(request: RebuildRequest, shared: &WorkerShared) -> WorkerExit {
    if request.grammar.len() > MAX_DEFINITION_BYTES || request.lexer.len() > MAX_DEFINITION_BYTES {
        return run_unavailable(
            request,
            "grammar and lexical definitions exceed the 64 KiB structural-view limit".into(),
            shared,
        );
    }
    if request.input.len() > MAX_INPUT_BYTES {
        return run_unavailable(
            request,
            "target input exceeds the 64 KiB structural-view limit".into(),
            shared,
        );
    }
    if shared.latest_document_revision.load(Ordering::Acquire) != request.document_revision {
        return shared.superseded_action(request.document_revision);
    }
    let parser = match ParserPlan::build(&request.grammar) {
        Ok(parser) => parser,
        Err(error) => {
            return run_unavailable(
                request,
                format!("grammar could not build a parser: {error:?}"),
                shared,
            );
        }
    };
    let spec = match lexer_source::parse(&request.lexer) {
        Ok(spec) => spec,
        Err(error) => {
            return run_unavailable(
                request,
                format!("lexical rules could not be parsed: {error:?}"),
                shared,
            );
        }
    };
    let scanner_plan = match GlobalScannerPlan::build_default(&spec) {
        Ok(plan) => plan,
        Err(error) => {
            return run_unavailable(
                request,
                format!("scanner could not be built: {error:?}"),
                shared,
            );
        }
    };
    if shared.latest_document_revision.load(Ordering::Acquire) != request.document_revision {
        return shared.superseded_action(request.document_revision);
    }
    let session = match StructuralQuerySession::new(
        &parser,
        &scanner_plan,
        request.input.clone(),
        request.document_revision,
    ) {
        Ok(session) => session,
        Err(error) => {
            return run_unavailable(
                request,
                format!("structural document could not be built: {error}"),
                shared,
            );
        }
    };
    run_query_loop(request, &session, shared)
}

fn run_query_loop(
    initial: RebuildRequest,
    session: &StructuralQuerySession<'_>,
    shared: &WorkerShared,
) -> WorkerExit {
    run_result_loop(initial, shared, |request| {
        session.evaluate_query(&request.query, request.query_revision)
    })
}

fn run_unavailable(initial: RebuildRequest, message: String, shared: &WorkerShared) -> WorkerExit {
    run_result_loop(initial, shared, |request| StructuralQueryViewModel {
        document_revision: request.document_revision,
        query_revision: request.query_revision,
        status: StructuralQueryStatus::DocumentUnavailable(message.clone()),
        embeddings: Vec::new(),
        display_order: Vec::new(),
    })
}

fn run_result_loop<F>(initial: RebuildRequest, shared: &WorkerShared, mut evaluate: F) -> WorkerExit
where
    F: FnMut(&QueryRequest) -> StructuralQueryViewModel,
{
    let mut pending = Some(QueryRequest {
        document_revision: initial.document_revision,
        query_revision: initial.query_revision,
        query: initial.query,
    });
    loop {
        let request = match shared.next_action(initial.document_revision, pending.take()) {
            NextAction::Evaluate(request) => request,
            NextAction::Rebuild(request) => return WorkerExit::Rebuild(request),
            NextAction::Shutdown => return WorkerExit::Shutdown,
        };
        let result = evaluate(&request);
        if shared.is_current(request.document_revision, request.query_revision) {
            shared.publish_result(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn shared() -> WorkerShared {
        WorkerShared {
            pending: Mutex::new(PendingWork::default()),
            work_ready: Condvar::new(),
            latest_document_revision: AtomicU64::new(0),
            latest_query_revision: AtomicU64::new(0),
            published: Mutex::new(PublishedState {
                snapshot: None,
                substantive_revisions: None,
            }),
        }
    }

    fn rebuild(document_revision: u64, query_revision: u64) -> RebuildRequest {
        RebuildRequest {
            document_revision,
            query_revision,
            grammar: format!("grammar-{document_revision}"),
            lexer: format!("lexer-{document_revision}"),
            input: format!("input-{document_revision}"),
            query: format!("query-{query_revision}"),
        }
    }

    fn query(document_revision: u64, query_revision: u64) -> QueryRequest {
        QueryRequest {
            document_revision,
            query_revision,
            query: format!("query-{query_revision}"),
        }
    }

    #[test]
    fn invalidating_an_oversized_query_clears_queued_work_and_rejects_stale_results() {
        let shared = shared();
        shared.latest_document_revision.store(1, Ordering::Release);
        shared.publish_query(query(1, 3));
        shared.invalidate_query(1, 4);
        assert!(shared.pending.lock().unwrap().query.is_none());
        assert!(shared.is_current(1, 4));
        assert!(!shared.is_current(1, 3));
    }

    #[test]
    fn pending_rebuilds_queries_and_results_are_coalesced_to_latest() {
        let shared = shared();
        shared.publish_rebuild(rebuild(1, 1));
        shared.publish_rebuild(rebuild(2, 2));
        shared.publish_query(query(2, 3));
        shared.publish_query(query(2, 4));

        let pending = shared.pending.lock().unwrap();
        assert_eq!(pending.rebuild.as_ref().unwrap().document_revision, 2);
        assert_eq!(pending.query.as_ref().unwrap().query_revision, 4);
        drop(pending);

        let rebuild = shared.wait_for_rebuild().unwrap();
        assert_eq!(rebuild.document_revision, 2);
        assert_eq!(rebuild.query_revision, 4);
        assert_eq!(rebuild.query, "query-4");
        assert!(!shared.is_current(2, 3));
        assert!(shared.is_current(2, 4));

        let stale = StructuralQueryViewModel::pending(2, 3);
        let latest = StructuralQueryViewModel::unavailable(2, 4, "latest".into());
        shared.publish_result(stale);
        shared.publish_result(latest.clone());
        assert_eq!(shared.take_latest_result(), Some(latest));
        assert_eq!(shared.take_latest_result(), None);
    }

    /// Pinned property: after work is superseded the host can still reach a
    /// terminal published state. The interface leaves its pending state only when a
    /// snapshot carrying the revisions it waits on is published, so superseded work
    /// has to close that state itself whenever no queued step owns those revisions.
    #[test]
    fn a_superseded_query_still_publishes_a_terminal_result() {
        let shared = shared();
        shared.publish_rebuild(rebuild(1, 1));
        shared.publish_query(query(1, 2));
        // The worker already dequeued the rebuild, so only the query is in flight.
        shared
            .pending
            .lock()
            .unwrap()
            .rebuild
            .take()
            .expect("queued rebuild");
        let taken = shared
            .pending
            .lock()
            .unwrap()
            .query
            .take()
            .expect("queued query");
        // The revision that superseded the taken query is then withdrawn, so the
        // newest revisions belong to nobody and no evaluation can follow.
        shared.invalidate_query(1, 3);
        shared.resolve_orphaned_revision(&shared.pending.lock().unwrap(), 1);

        let resolved = shared
            .take_latest_result()
            .expect("superseded work closes its pending state");
        assert_eq!(resolved.document_revision, 1);
        assert_eq!(resolved.query_revision, 3);
        assert_eq!(taken.query_revision, 2);
        assert!(!matches!(resolved.status, StructuralQueryStatus::Pending));

        // Queued work owns the newest revisions and publishes them itself, so the
        // safety net stays silent instead of pre-empting a real verdict.
        shared.publish_query(query(1, 4));
        shared.resolve_orphaned_revision(&shared.pending.lock().unwrap(), 1);
        assert!(shared.take_latest_result().is_none());
        shared
            .pending
            .lock()
            .unwrap()
            .query
            .take()
            .expect("queued query");

        // A document the worker no longer holds cannot answer the host, and a
        // rebuild in the mailbox publishes the newer document itself.
        shared.publish_rebuild(rebuild(2, 5));
        shared.resolve_orphaned_revision(&shared.pending.lock().unwrap(), 1);
        assert!(shared.take_latest_result().is_none());

        // A substantive verdict already published for the newest revisions is not
        // overwritten. The two DocumentUnavailable variants are indistinguishable in
        // the snapshot itself, so the published state carries the distinction.
        let published = StructuralQueryViewModel::unavailable(2, 5, "real verdict".into());
        shared.publish_result(published.clone());
        shared
            .pending
            .lock()
            .unwrap()
            .rebuild
            .take()
            .expect("queued rebuild");
        shared.resolve_orphaned_revision(&shared.pending.lock().unwrap(), 2);
        assert_eq!(shared.take_latest_result(), Some(published));

        // The clobbering scenario, end to end: the target input exceeds the input
        // byte limit, so the real reason is published and shown; an orphaned query
        // for those very same revisions then runs and must leave the explanation of
        // the limit intact. Under the previous suppression condition this assertion
        // fails: the host had already polled the verdict, so no snapshot matched the
        // revisions, and the placeholder "query superseded before evaluation"
        // replaced the limit message in the interface.
        let limit = StructuralQueryStatus::DocumentUnavailable(
            "target input exceeds the 64 KiB structural-view limit".into(),
        );
        shared.publish_result(StructuralQueryViewModel {
            document_revision: 3,
            query_revision: 6,
            status: limit.clone(),
            embeddings: Vec::new(),
            display_order: Vec::new(),
        });
        assert!(shared.take_latest_result().is_some());
        // A query is now taken and dropped: the newest revisions belong to nobody
        // and nothing queued owns them, so the safety net runs. Query work is only
        // meaningful against the document snapshot the mailbox holds, so establish
        // that the mailbox holds revision 3 before queueing the query.
        shared
            .latest_document_revision
            .store(3, std::sync::atomic::Ordering::Release);
        shared.publish_query(query(3, 6));
        let orphaned = shared
            .pending
            .lock()
            .unwrap()
            .query
            .take()
            .expect("queued query");
        assert_eq!(orphaned.query_revision, 6);
        shared.resolve_orphaned_revision(&shared.pending.lock().unwrap(), 3);
        // The mailbox holds one result slot and taking it clears it, so the
        // evidence that the verdict survived is the attribution it left behind,
        // not a second poll.
        assert_eq!(
            shared.published.lock().unwrap().substantive_revisions,
            Some((3, 6))
        );
        assert!(
            shared.published.lock().unwrap().snapshot.is_none(),
            "the placeholder must not be published over a substantive verdict"
        );
    }

    /// Pinned property: document revisions entering the mailbox are monotonic.
    /// Every earlier setup only ever raised the revision it passed, so the arm
    /// where a lower revision arrives was unreachable in tests while the
    /// staleness comparisons in `run_document` and `next_action` already treated
    /// revisions as ordered. Here a newer rebuild is accepted first, then query
    /// and rebuild work for a lower document revision is attempted: it is neither
    /// queued nor able to publish a snapshot attributed to those lower revisions,
    /// while work at the newest revision still queues and publishes.
    #[test]
    fn a_lower_document_revision_is_rejected_without_advancing_any_counter() {
        let shared = shared();
        shared.publish_rebuild(rebuild(4, 1));

        shared.publish_query(query(3, 9));
        shared.publish_rebuild(rebuild(3, 8));

        let pending = shared.pending.lock().unwrap();
        let queued = pending.rebuild.as_ref().expect("newest rebuild queued");
        assert_eq!(queued.document_revision, 4);
        assert_eq!(queued.query_revision, 1);
        assert!(
            pending.query.is_none(),
            "a stale query must not replace the queued work"
        );
        drop(pending);
        assert!(
            shared.is_current(4, 1),
            "a rejected request must not advance the document or the query counter"
        );
        assert!(!shared.is_current(3, 9));
        assert!(!shared.is_current(3, 8));
        assert!(
            !shared.invalidate_query(3, 10),
            "an invalidation of a lower document revision is rejected"
        );
        assert!(
            shared.is_current(4, 1),
            "a rejected invalidation must not advance the query counter"
        );
        assert!(
            shared.invalidate_query(4, 2),
            "the newest document revision is still invalidable"
        );
        assert!(shared.is_current(4, 2));

        // Current work still flows end to end: the newest rebuild dequeues, a
        // query at that document revision is accepted, and its verdict publishes
        // attributed to the revisions the host waits on.
        let dequeued = shared.wait_for_rebuild().expect("queued rebuild");
        assert_eq!(dequeued.document_revision, 4);
        shared.publish_query(query(4, 3));
        let queued = shared
            .pending
            .lock()
            .unwrap()
            .query
            .take()
            .expect("query at the newest document revision is queued");
        assert_eq!(queued.query_revision, 3);
        shared.publish_result(StructuralQueryViewModel::unavailable(
            4,
            3,
            "current verdict".into(),
        ));
        let published = shared
            .take_latest_result()
            .expect("current work publishes its verdict");
        assert_eq!(published.document_revision, 4);
        assert_eq!(published.query_revision, 3);

        // The rejected lower revisions never became current at any point, so a
        // worker thread still holding them cannot publish for them either.
        assert!(!shared.is_current(3, 8));
        assert!(!shared.is_current(3, 9));
        assert!(!shared.is_current(3, 10));
        assert!(shared.is_current(4, 3));
    }

    /// Pinned property: a query only has an answer against the document snapshot the
    /// mailbox holds. A query naming a newer document revision can never be evaluated,
    /// because evaluation requires equality with the loaded snapshot, so accepting it
    /// would advance the newest query revision and leave the host waiting for a result
    /// for revisions nothing can publish. Rejecting it is recoverable because the host
    /// re-issues its query when it publishes the newer document.
    #[test]
    fn a_query_for_a_document_revision_the_mailbox_does_not_hold_is_rejected() {
        let shared = shared();
        shared.publish_rebuild(rebuild(4, 1));
        shared.publish_query(query(5, 2));
        assert!(
            shared.pending.lock().unwrap().query.is_none(),
            "query work for a document snapshot the worker does not hold must not queue"
        );
        assert_eq!(
            shared.latest_query_revision.load(Ordering::Acquire),
            1,
            "a rejected query must not advance the newest query revision"
        );
        assert!(
            !shared.is_current(5, 2),
            "rejected revisions must never become current"
        );
        shared.publish_query(query(4, 3));
        let queued = shared
            .pending
            .lock()
            .unwrap()
            .query
            .take()
            .expect("query for the held document revision queues");
        assert_eq!(queued.query_revision, 3);
        assert!(
            !shared.invalidate_query(5, 7),
            "invalidation for a document revision the mailbox does not hold is rejected"
        );
        assert_eq!(
            shared.latest_query_revision.load(Ordering::Acquire),
            3,
            "a rejected invalidation must not advance the newest query revision, \
             because a published snapshot could otherwise be attributed to a query \
             revision nobody supplied"
        );
    }

    /// Pinned property: the population of live workers is bounded, and the slot an
    /// activation claimed comes back when that worker's thread finishes, not when
    /// its host drops the handle.
    ///
    /// Workers are real ones and are parked, never dropped, so each holds a slot and
    /// the ceiling is reached by activations alone rather than by poking a counter.
    /// Because the ceiling is process-global, this test holds the population guard:
    /// the pane tests in `main` activate real workers too, and a slot any of them
    /// still holds would read as a ceiling reached early. The drain below is what the
    /// guard cannot provide on its own - a slot is retired by the worker thread, so a
    /// pane test can finish its body before its slot comes back - and reaching the
    /// ceiling with fewer than `MAX_LIVE_WORKERS` workers held here still means slots
    /// leaked by an earlier exit rather than a bound.
    #[test]
    fn live_workers_are_bounded_and_a_finished_worker_frees_capacity() {
        let _population = exclusive_worker_population_for_test();
        let drain = Instant::now() + Duration::from_secs(5);
        while live_worker_count() != 0 && Instant::now() < drain {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            live_worker_count(),
            0,
            "the population has to start empty for the ceiling to be measurable"
        );
        let mut held: Vec<StructuralQueryWorker> = Vec::new();
        let mut refused = None;
        for _ in 0..MAX_LIVE_WORKERS + 1 {
            match StructuralQueryWorker::new() {
                Ok(worker) => held.push(worker),
                Err(error) => {
                    refused = Some(error);
                    break;
                }
            }
        }
        let refused = refused.expect(
            "an activation past the ceiling is refused; this expect is the assertion that \
             fails when the ceiling is removed, because every activation then starts \
             another thread and none is refused",
        );
        assert!(
            held.len() <= MAX_LIVE_WORKERS,
            "the constructor accepted {} activations while the ceiling is {MAX_LIVE_WORKERS}",
            held.len()
        );
        assert_eq!(
            held.len(),
            MAX_LIVE_WORKERS,
            "the population has to fill to the ceiling before an activation is refused"
        );
        let message = refused.to_string();
        assert!(
            message.contains(&MAX_LIVE_WORKERS.to_string()),
            "a refusal publishes the ceiling it hit, so the user learns to wait for a \
             worker instead of retrying blindly; got {message}"
        );

        // A refusal degrades one activation only. The worker that serves the pane
        // keeps its mailbox, still accepts work, and is not shut down by an
        // activation that never started a thread.
        let serving = held.pop().expect("the first slot is claimed");
        serving.rebuild(
            1,
            1,
            "grammar".into(),
            "lexer".into(),
            "input".into(),
            "query".into(),
        );
        assert!(
            serving.shared.is_current(1, 1),
            "a refused activation must not disturb the worker the pane is using"
        );
        serving.invalidate_query(1, 2);
        assert!(serving.shared.is_current(1, 2));

        // Release the handle without joining, the way the host does when the pane
        // changes. The thread wakes from its parked wait, returns, and retires its
        // slot from the capacity guard it owns, so capacity comes back on its own.
        held.pop().expect("a second slot is claimed");
        let mut revived = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match StructuralQueryWorker::new() {
                Ok(worker) => {
                    revived = Some(worker);
                    break;
                }
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        let revived = revived
            .expect("a worker whose engine call finished releases capacity for a later activation");
        revived.rebuild(
            7,
            1,
            "grammar".into(),
            "lexer".into(),
            "input".into(),
            "query".into(),
        );
        assert!(
            revived.shared.is_current(7, 1),
            "an activation that got capacity back has to be usable, not merely constructed"
        );
        drop(held);
        drop(revived);
    }

    /// Pinned property of the mechanism the bound rests on: a claim is refused once
    /// the ceiling is reached, a release makes the slot claimable again, and one
    /// worker retires exactly one slot however many paths reach the release. With
    /// the ceiling removed the first refusal below never happens and that assertion
    /// fails; with a release in the worker destructor instead of on the worker
    /// thread, the population would count starts rather than live workers.
    #[test]
    fn a_capacity_slot_is_refused_at_the_ceiling_and_reclaimed_once() {
        let live = AtomicUsize::new(0);
        let mut first = WorkerCapacity::claim(1, &live).expect("an empty population claims");
        assert!(
            WorkerCapacity::claim(1, &live).is_none(),
            "a population at its ceiling is detected, not exceeded"
        );
        first.release();
        let mut second = WorkerCapacity::claim(1, &live).expect("a released slot is claimable");
        assert_eq!(live.load(Ordering::Acquire), 1);
        second.release();
        drop(second);
        assert_eq!(
            live.load(Ordering::Acquire),
            0,
            "the entry point and the guard destructor must retire one worker once, so a \
             dropped guard after an explicit release cannot return a slot twice"
        );
    }

    /// The ceiling must hold under real contention, not only under the sequential
    /// probe above. Claims run on the UI thread and releases on detached worker
    /// threads, so the racing pair this test reproduces is a refused claim and a
    /// release landing while it is being refused. Every successful claim below
    /// checks that the counter still covers it, because a guard handed out after a
    /// decrement leaves the counter under-counting, and each such guard later
    /// releases a slot it does not own: the unsigned counter wraps to usize::MAX
    /// and refuses every activation for the rest of the session with zero live
    /// workers. The final zero check is the one that fires first on that defect;
    /// the per-claim ceiling check fires on any transient overshoot.
    #[test]
    fn contended_claims_never_exceed_the_ceiling_and_all_slots_return() {
        const LIMIT: usize = 3;
        const THREADS: usize = 8;
        const ROUNDS: usize = 4000;
        let live = AtomicUsize::new(0);
        let start = std::sync::Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                let live = &live;
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    for round in 0..ROUNDS {
                        if let Some(mut slot) = WorkerCapacity::claim(LIMIT, live) {
                            assert!(
                                live.load(Ordering::Acquire) <= LIMIT,
                                "a live guard is always counted, so the population \
                                 never exceeds its ceiling"
                            );
                            if round % 3 == 0 {
                                slot.release();
                            }
                        } else if round % 5 == 0 {
                            thread::yield_now();
                        }
                    }
                });
            }
        });
        assert_eq!(
            live.load(Ordering::Acquire),
            0,
            "every guard released exactly the slot it counted, so the population is \
             empty after the last thread joins and never wrapped below zero"
        );
    }

    /// A release that lands while a claim is being refused must be seen as a free
    /// slot by a later claim, and the guard that later claim hands out must be
    /// counted by the counter at once. A claim loop that hands the slot back and
    /// then returns a guard passes the refusal and the later success but leaves the
    /// counter at zero while the guard is held. Observed under the reintroduced
    /// give-back loop: this test passed there, because that loop only miscounts when
    /// a release lands inside a single claim, so the contended test above carries
    /// the detection and this one pins the handoff the ceiling relies on.
    #[test]
    fn a_release_during_a_refused_claim_leaves_a_counted_slot_for_the_next_claim() {
        let live = AtomicUsize::new(0);
        let holder = WorkerCapacity::claim(1, &live).expect("an empty population claims");
        assert!(
            WorkerCapacity::claim(1, &live).is_none(),
            "the population is at its ceiling before the release"
        );
        drop(holder);
        let mut reclaimer = WorkerCapacity::claim(1, &live)
            .expect("a release that landed during the refusal frees the slot");
        assert_eq!(
            live.load(Ordering::Acquire),
            1,
            "the guard handed out after a refused claim is counted by the counter, \
             not claimed after its own give-back"
        );
        reclaimer.release();
        assert_eq!(live.load(Ordering::Acquire), 0);
    }
}
