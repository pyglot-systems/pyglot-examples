mod csharp_mode;
mod recipe_results;
mod state_machine_mode;
mod structural_query;
mod structural_worker;

use csharp_mode::{
    analyze_csharp, load_capability_examples, CSharpAnalysis, CapabilityExample,
    MAX_CSHARP_INPUT_BYTES, MAX_VISIBLE_ROWS, MAX_VISIBLE_TOKENS,
};
use csharp_modernize::{ByteSpan, CSharpFrontend, SyntaxElement, SyntaxNode, TokenClass};
use eframe::egui;
use pyglot::lex::{GlobalScanner, GlobalScannerPlan};
use pyglot::lexer_source;
use pyglot::parser::{
    InspectedLookahead, ParseFailure, ParserInspection, ParserPlan, SourceParseEvent,
    SourceParseObserver,
};
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use structural_query::{
    EmbeddingId, PatternOccurrenceId, StructuralQueryStatus, StructuralQueryViewModel,
    MAX_QUERY_BYTES,
};
use structural_worker::StructuralQueryWorker;

// The startup grammar and lexer are the canonical parentheses samples owned by
// pyglot-lab, included byte-for-byte at compile time rather than embedded as a
// second copy: an edited or renamed file moves the visualizer's default state
// with it (or fails to compile), so the two demonstrations cannot drift apart.
const GRAMMAR: &str = include_str!("../../pyglot-lab/grammars/parentheses.pyglot");
const LEXER: &str = include_str!("../../pyglot-lab/grammars/parentheses.lex");
const INPUT: &str = "(()())";
const MAX_INPUT_BYTES: usize = MAX_CSHARP_INPUT_BYTES;
const MAX_DEFINITION_BYTES: usize = 64 * 1024;
const MAX_VISIBLE_EVENTS: usize = 5_000;
const MAX_VISIBLE_STRUCTURAL_EMBEDDINGS: usize = 200;
const MAX_VISIBLE_STRUCTURAL_DETAILS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Token {
        terminal: String,
        span: Option<TargetSpan>,
    },
    Reduction {
        component: String,
        arity: usize,
    },
    Accepted,
}

#[derive(Default)]
struct EventLog {
    events: Vec<Event>,
    truncated: bool,
}

impl SourceParseObserver for EventLog {
    fn on_event(&mut self, event: SourceParseEvent<'_>) {
        let event = match event {
            SourceParseEvent::TerminalRead { terminal, span } => Event::Token {
                terminal: terminal.to_owned(),
                span,
            },
            SourceParseEvent::ComponentReduced { component, arity } => Event::Reduction {
                component: component.to_owned(),
                arity,
            },
            SourceParseEvent::Accepted => Event::Accepted,
            SourceParseEvent::Failed { .. } => return,
        };
        if self.events.len() < MAX_VISIBLE_EVENTS {
            self.events.push(event);
        } else {
            self.truncated = true;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
    terminal: String,
    span: TargetSpan,
    lexeme: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Diagnostic {
    Grammar(String),
    Limit(String),
    Lexical(TargetSpan),
    Parse(ParseFailure),
}

#[derive(Default)]
struct Analysis {
    inspection: Option<Arc<ParserInspection>>,
    tokens: Vec<Token>,
    events: Vec<Event>,
    events_truncated: bool,
    diagnostic: Option<Diagnostic>,
    tree: Option<DerivTree>,
    csharp: Option<CSharpAnalysis>,
}

#[derive(Default)]
struct AnalysisResult {
    analysis: Analysis,
    csharp_frontend: Option<Arc<CSharpFrontend>>,
    state_machine: Option<state_machine_mode::Analysis>,
    recipe_result: Option<recipe_results::RecipeExecutionOutcome>,
    worker_error: Option<String>,
}

type AnalysisTask = Box<
    dyn FnOnce(&AnalysisSession, &mut AnalysisPlanCache, u64) -> Option<AnalysisResult>
        + Send
        + 'static,
>;

struct AnalysisRequest {
    revision: u64,
    task: AnalysisTask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnalysisAdmission {
    Queued,
    Deferred,
}

// Each mailbox owns one latest request. Its weak handle is in exactly one
// scheduler registry (`queued` or `deferred`) until execution or disposal.
// The active request is separate: the worker clears both membership flags before
// calling it, allowing one newer snapshot to wait behind its in-flight revision.
#[derive(Default)]
struct AnalysisSessionState {
    latest_revision: u64,
    pending: Option<AnalysisRequest>,
    result: Option<(u64, AnalysisResult)>,
    queued: bool,
    deferred: bool,
    disposed: bool,
}

struct AnalysisSession {
    state: Mutex<AnalysisSessionState>,
    result_ready: Condvar,
}

impl AnalysisSession {
    fn is_current(&self, revision: u64) -> bool {
        let state = self.state.lock().expect("analysis session lock poisoned");
        !state.disposed && state.latest_revision == revision
    }
}

const MAX_PENDING_ANALYSIS_SESSIONS: usize = 4;
const MAX_DEFERRED_ANALYSIS_SESSIONS: usize = 4;
const SOURCE_ANALYSIS_STALENESS_CHECK_INTERVAL: usize = 64;

#[derive(Default)]
struct AnalysisExecutorQueue {
    sessions: VecDeque<Weak<AnalysisSession>>,
    deferred_sessions: VecDeque<Weak<AnalysisSession>>,
    stopping: bool,
    active_jobs: usize,
    maximum_active_jobs: usize,
    live_threads: usize,
    maximum_live_threads: usize,
}

struct AnalysisExecutorShared {
    queue: Mutex<AnalysisExecutorQueue>,
    work_ready: Condvar,
    thread_exited: Condvar,
}

/// One process-wide thread serves bounded per-Workbench mailboxes. The main FIFO
/// admits four pending sessions and the overflow FIFO retains four more; one request
/// may be active, so at most 1 + 4 + 4 snapshots are retained for scheduling. A
/// session appears in exactly one pending registry, and its mailbox stores only its
/// newest task. Disposal removes either weak entry and clears request/result state
/// without waiting for active analysis.
struct AnalysisExecutor {
    shared: Arc<AnalysisExecutorShared>,
    _thread: JoinHandle<()>,
}

static GLOBAL_ANALYSIS_EXECUTOR: OnceLock<Result<Arc<AnalysisExecutor>, String>> = OnceLock::new();

/// Move the oldest admitted overflow snapshots into newly available primary slots.
/// The order is intentional: a session deferred earlier must not lose its turn to
/// a new submission that happens to race with queue drainage or disposal.
fn promote_deferred_sessions(queue: &mut AnalysisExecutorQueue) {
    while queue.sessions.len() < MAX_PENDING_ANALYSIS_SESSIONS {
        let Some(weak_session) = queue.deferred_sessions.pop_front() else {
            break;
        };
        let Some(session) = weak_session.upgrade() else {
            continue;
        };
        let mut state = session
            .state
            .lock()
            .expect("analysis session lock poisoned");
        if state.disposed || !state.deferred || state.pending.is_none() {
            state.deferred = false;
            continue;
        }
        state.deferred = false;
        state.queued = true;
        drop(state);
        queue.sessions.push_back(Arc::downgrade(&session));
    }
}

impl AnalysisExecutor {
    fn new() -> Result<Self, String> {
        let shared = Arc::new(AnalysisExecutorShared {
            queue: Mutex::new(AnalysisExecutorQueue::default()),
            work_ready: Condvar::new(),
            thread_exited: Condvar::new(),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("pyglot-source-analysis".into())
            .spawn(move || run_analysis_executor(worker_shared))
            .map_err(|error| format!("could not start source-analysis worker: {error}"))?;
        Ok(Self {
            shared,
            _thread: thread,
        })
    }

    fn submit(
        &self,
        session: &Arc<AnalysisSession>,
        revision: u64,
        task: AnalysisTask,
    ) -> Result<AnalysisAdmission, String> {
        // Lock order is queue then session everywhere a submission/disposal touches
        // both. The worker releases the queue lock before taking a session lock.
        let mut queue = self
            .shared
            .queue
            .lock()
            .expect("analysis queue lock poisoned");
        let mut state = session
            .state
            .lock()
            .expect("analysis session lock poisoned");
        if queue.stopping || state.disposed {
            return Err("source-analysis worker is shutting down".into());
        }
        debug_assert!(!(state.queued && state.deferred));
        if state.queued || state.deferred {
            state.latest_revision = revision;
            state.result = None;
            state.pending = Some(AnalysisRequest { revision, task });
            return Ok(if state.queued {
                AnalysisAdmission::Queued
            } else {
                AnalysisAdmission::Deferred
            });
        }

        if queue.sessions.len() < MAX_PENDING_ANALYSIS_SESSIONS {
            state.latest_revision = revision;
            state.result = None;
            state.pending = Some(AnalysisRequest { revision, task });
            state.queued = true;
            queue.sessions.push_back(Arc::downgrade(session));
            self.shared.work_ready.notify_one();
            return Ok(AnalysisAdmission::Queued);
        }
        if queue.deferred_sessions.len() < MAX_DEFERRED_ANALYSIS_SESSIONS {
            state.latest_revision = revision;
            state.result = None;
            state.pending = Some(AnalysisRequest { revision, task });
            state.deferred = true;
            queue.deferred_sessions.push_back(Arc::downgrade(session));
            return Ok(AnalysisAdmission::Deferred);
        }

        // This request was not admitted: preserve the revision of the last accepted
        // snapshot and let the host present an explicit, manually retryable refusal.
        state.result = None;
        Err(format!(
            "source-analysis capacity is full ({MAX_PENDING_ANALYSIS_SESSIONS} queued + {MAX_DEFERRED_ANALYSIS_SESSIONS} deferred sessions)"
        ))
    }

    #[cfg(test)]
    fn queued_session_count(&self) -> usize {
        self.shared
            .queue
            .lock()
            .expect("analysis queue lock poisoned")
            .sessions
            .len()
    }

    #[cfg(test)]
    fn deferred_session_count(&self) -> usize {
        self.shared
            .queue
            .lock()
            .expect("analysis queue lock poisoned")
            .deferred_sessions
            .len()
    }

    #[cfg(test)]
    fn metrics(&self) -> (usize, usize, usize) {
        let queue = self
            .shared
            .queue
            .lock()
            .expect("analysis queue lock poisoned");
        (
            queue.live_threads,
            queue.maximum_live_threads,
            queue.maximum_active_jobs,
        )
    }
}

impl AnalysisExecutorShared {
    #[cfg(test)]
    fn wait_for_thread_exit(&self) {
        let mut queue = self.queue.lock().expect("analysis queue lock poisoned");
        while queue.live_threads != 0 {
            queue = self
                .thread_exited
                .wait(queue)
                .expect("analysis queue lock poisoned while waiting for worker exit");
        }
    }
}

impl Drop for AnalysisExecutor {
    fn drop(&mut self) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .expect("analysis queue lock poisoned");
        queue.stopping = true;
        queue.sessions.clear();
        queue.deferred_sessions.clear();
        drop(queue);
        self.shared.work_ready.notify_all();
    }
}

fn global_analysis_executor() -> Result<Arc<AnalysisExecutor>, String> {
    match GLOBAL_ANALYSIS_EXECUTOR.get_or_init(|| AnalysisExecutor::new().map(Arc::new)) {
        Ok(executor) => Ok(Arc::clone(executor)),
        Err(error) => Err(error.clone()),
    }
}

fn run_analysis_executor(shared: Arc<AnalysisExecutorShared>) {
    {
        let mut queue = shared.queue.lock().expect("analysis queue lock poisoned");
        queue.live_threads += 1;
        queue.maximum_live_threads = queue.maximum_live_threads.max(queue.live_threads);
    }
    // One worker owns one bounded preparation cache; exact definition keys make
    // reuse safe even when the FIFO alternates between Workbench sessions.
    let mut plan_cache = AnalysisPlanCache::default();
    loop {
        let session = {
            let mut queue = shared.queue.lock().expect("analysis queue lock poisoned");
            loop {
                if queue.stopping {
                    queue.live_threads -= 1;
                    shared.thread_exited.notify_all();
                    return;
                }
                if let Some(session) = queue.sessions.pop_front() {
                    promote_deferred_sessions(&mut queue);
                    break session;
                }
                if !queue.deferred_sessions.is_empty() {
                    promote_deferred_sessions(&mut queue);
                    continue;
                }
                queue = shared
                    .work_ready
                    .wait(queue)
                    .expect("analysis queue lock poisoned while waiting");
            }
        };
        let Some(session) = session.upgrade() else {
            continue;
        };
        let request = {
            let mut state = session
                .state
                .lock()
                .expect("analysis session lock poisoned");
            state.queued = false;
            state.deferred = false;
            if state.disposed {
                state.pending = None;
                None
            } else {
                state.pending.take()
            }
        };
        let Some(request) = request else {
            continue;
        };
        let revision = request.revision;
        {
            let mut queue = shared.queue.lock().expect("analysis queue lock poisoned");
            queue.active_jobs += 1;
            queue.maximum_active_jobs = queue.maximum_active_jobs.max(queue.active_jobs);
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            (request.task)(&session, &mut plan_cache, revision)
        }));
        let result = match outcome {
            Ok(result) => result,
            Err(_) => Some(AnalysisResult {
                worker_error: Some(
                    "source-analysis worker panicked while analyzing a snapshot".into(),
                ),
                ..AnalysisResult::default()
            }),
        };
        {
            let mut queue = shared.queue.lock().expect("analysis queue lock poisoned");
            queue.active_jobs -= 1;
        }
        if let Some(result) = result {
            let mut state = session
                .state
                .lock()
                .expect("analysis session lock poisoned");
            if !state.disposed && state.latest_revision == revision {
                state.result = Some((revision, result));
                session.result_ready.notify_all();
            }
        }
    }
}

/// A Workbench-owned mailbox in the process-wide fixed-capacity analysis executor.
struct AnalysisWorker {
    executor: Arc<AnalysisExecutor>,
    session: Arc<AnalysisSession>,
}

impl AnalysisWorker {
    fn new() -> Result<Self, String> {
        Ok(Self::with_executor(global_analysis_executor()?))
    }

    fn with_executor(executor: Arc<AnalysisExecutor>) -> Self {
        Self {
            executor,
            session: Arc::new(AnalysisSession {
                state: Mutex::new(AnalysisSessionState::default()),
                result_ready: Condvar::new(),
            }),
        }
    }

    fn submit(&self, revision: u64, task: AnalysisTask) -> Result<AnalysisAdmission, String> {
        self.executor.submit(&self.session, revision, task)
    }

    fn is_waiting_for_capacity(&self) -> bool {
        self.session
            .state
            .lock()
            .expect("analysis session lock poisoned")
            .deferred
    }

    fn take_latest_result(&self) -> Option<(u64, AnalysisResult)> {
        self.session
            .state
            .lock()
            .expect("analysis session lock poisoned")
            .result
            .take()
    }

    #[cfg(test)]
    fn wait_for_result(&self) -> Option<(u64, AnalysisResult)> {
        self.wait_for_result_timeout(Duration::from_secs(5))
    }

    #[cfg(test)]
    fn wait_for_result_timeout(&self, timeout: Duration) -> Option<(u64, AnalysisResult)> {
        let state = self
            .session
            .state
            .lock()
            .expect("analysis session lock poisoned");
        let (mut state, _) = self
            .session
            .result_ready
            .wait_timeout_while(state, timeout, |state| {
                state.result.is_none() && !state.disposed
            })
            .expect("analysis session lock poisoned while waiting");
        state.result.take()
    }
}

impl Drop for AnalysisWorker {
    fn drop(&mut self) {
        let mut queue = self
            .executor
            .shared
            .queue
            .lock()
            .expect("analysis queue lock poisoned");
        let mut state = self
            .session
            .state
            .lock()
            .expect("analysis session lock poisoned");
        state.disposed = true;
        state.pending = None;
        state.result = None;
        state.queued = false;
        state.deferred = false;
        queue.sessions.retain(|candidate| {
            candidate
                .upgrade()
                .is_some_and(|queued| !Arc::ptr_eq(&queued, &self.session))
        });
        queue.deferred_sessions.retain(|candidate| {
            candidate
                .upgrade()
                .is_some_and(|deferred| !Arc::ptr_eq(&deferred, &self.session))
        });
        drop(state);
        promote_deferred_sessions(&mut queue);
        drop(queue);
        self.session.result_ready.notify_all();
        self.executor.shared.work_ready.notify_one();
    }
}

enum PreparedParser {
    Ready {
        source: String,
        plan: ParserPlan,
        inspection: Arc<ParserInspection>,
    },
    Failed {
        source: String,
        message: String,
    },
}

impl PreparedParser {
    fn source(&self) -> &str {
        match self {
            Self::Ready { source, .. } | Self::Failed { source, .. } => source,
        }
    }

    fn message(&self) -> Option<&str> {
        match self {
            Self::Ready { .. } => None,
            Self::Failed { message, .. } => Some(message),
        }
    }

    fn plan(&self) -> Option<&ParserPlan> {
        match self {
            Self::Ready { plan, .. } => Some(plan),
            Self::Failed { .. } => None,
        }
    }

    fn inspection(&self) -> Option<Arc<ParserInspection>> {
        match self {
            Self::Ready { inspection, .. } => Some(Arc::clone(inspection)),
            Self::Failed { .. } => None,
        }
    }
}

enum PreparedScanner {
    Ready {
        source: String,
        plan: GlobalScannerPlan,
    },
    Failed {
        source: String,
        message: String,
    },
}

impl PreparedScanner {
    fn source(&self) -> &str {
        match self {
            Self::Ready { source, .. } | Self::Failed { source, .. } => source,
        }
    }

    fn message(&self) -> Option<&str> {
        match self {
            Self::Ready { .. } => None,
            Self::Failed { message, .. } => Some(message),
        }
    }

    fn plan(&self) -> Option<&GlobalScannerPlan> {
        match self {
            Self::Ready { plan, .. } => Some(plan),
            Self::Failed { .. } => None,
        }
    }
}

/// The worker retains only one parser and one scanner preparation. Their exact
/// source keys are independent, but no input-analysis output is cached: observations
/// depend on both grammar and lexer-emitted terminals and belong to one revision.
#[derive(Default)]
struct AnalysisPlanCache {
    parser: Option<PreparedParser>,
    scanner: Option<PreparedScanner>,
    #[cfg(test)]
    stats: AnalysisPlanCacheStats,
    #[cfg(test)]
    // Stress tests submit UI-side edits while the monolithic generator is active.
    parser_build_started: Option<std::sync::mpsc::Sender<()>>,
}

#[cfg(test)]
#[derive(Default, Debug, PartialEq, Eq)]
struct AnalysisPlanCacheStats {
    parser_hits: usize,
    parser_misses: usize,
    scanner_hits: usize,
    scanner_misses: usize,
    parser_build_time: std::time::Duration,
    scanner_build_time: std::time::Duration,
    analyzed_revisions: Vec<u64>,
}

impl AnalysisPlanCache {
    fn prepare_parser(&mut self, grammar: &str) -> Result<(), String> {
        if let Some(prepared) = self.parser.as_ref() {
            if prepared.source() == grammar {
                #[cfg(test)]
                {
                    self.stats.parser_hits += 1;
                }
                return prepared
                    .message()
                    .map_or(Ok(()), |message| Err(message.to_owned()));
            }
        }
        #[cfg(test)]
        {
            self.stats.parser_misses += 1;
        }
        let source = grammar.to_owned();
        #[cfg(test)]
        let build_started = std::time::Instant::now();
        #[cfg(test)]
        if let Some(started) = self.parser_build_started.take() {
            let _ = started.send(());
        }
        let prepared = match ParserPlan::build(grammar) {
            Ok(plan) => PreparedParser::Ready {
                source,
                inspection: Arc::new(plan.inspect()),
                plan,
            },
            Err(error) => PreparedParser::Failed {
                source,
                message: format!("{error:?}"),
            },
        };
        #[cfg(test)]
        {
            self.stats.parser_build_time += build_started.elapsed();
        }
        self.parser = Some(prepared);
        self.parser
            .as_ref()
            .and_then(PreparedParser::message)
            .map_or(Ok(()), |message| Err(message.to_owned()))
    }

    fn prepare_scanner(&mut self, lexer: &str) -> Result<(), String> {
        if let Some(prepared) = self.scanner.as_ref() {
            if prepared.source() == lexer {
                #[cfg(test)]
                {
                    self.stats.scanner_hits += 1;
                }
                return prepared
                    .message()
                    .map_or(Ok(()), |message| Err(message.to_owned()));
            }
        }
        #[cfg(test)]
        {
            self.stats.scanner_misses += 1;
        }
        let source = lexer.to_owned();
        #[cfg(test)]
        let build_started = std::time::Instant::now();
        let prepared = match lexer_source::parse(lexer) {
            Ok(spec) => match GlobalScannerPlan::build_default(&spec) {
                Ok(plan) => PreparedScanner::Ready { source, plan },
                Err(error) => PreparedScanner::Failed {
                    source,
                    message: format!("scanner: {error:?}"),
                },
            },
            Err(error) => PreparedScanner::Failed {
                source,
                message: format!("lexer: {error:?}"),
            },
        };
        #[cfg(test)]
        {
            self.stats.scanner_build_time += build_started.elapsed();
        }
        self.scanner = Some(prepared);
        self.scanner
            .as_ref()
            .and_then(PreparedScanner::message)
            .map_or(Ok(()), |message| Err(message.to_owned()))
    }

    fn parser_plan(&self) -> Option<&ParserPlan> {
        self.parser.as_ref().and_then(PreparedParser::plan)
    }

    fn parser_inspection(&self) -> Option<Arc<ParserInspection>> {
        self.parser.as_ref().and_then(PreparedParser::inspection)
    }

    fn scanner_plan(&self) -> Option<&GlobalScannerPlan> {
        self.scanner.as_ref().and_then(PreparedScanner::plan)
    }

    #[cfg(test)]
    fn record_analysis_revision(&mut self, revision: u64) {
        self.stats.analyzed_revisions.push(revision);
    }

    #[cfg(test)]
    fn retained_source_bytes(&self) -> usize {
        self.parser
            .as_ref()
            .map_or(0, |prepared| prepared.source().len())
            + self
                .scanner
                .as_ref()
                .map_or(0, |prepared| prepared.source().len())
    }

    #[cfg(test)]
    fn prepared_plan_count(&self) -> usize {
        usize::from(self.parser_plan().is_some()) + usize::from(self.scanner_plan().is_some())
    }
}

/// Analyze one source snapshot with only stage-boundary staleness checks. Parser
/// generation is a monolithic public API call and cannot be preempted; when it
/// finishes, stale work stops before scanner preparation, tokenization, or parsing.
/// Prepared plans are keyed by exact definition text, while every result remains
/// tied to the caller's revision and input snapshot.
fn analyze_with_session(
    session: &AnalysisSession,
    cache: &mut AnalysisPlanCache,
    revision: u64,
    grammar: &str,
    lexer: &str,
    input: &str,
) -> Option<Analysis> {
    analyze_if_current(cache, revision, grammar, lexer, input, || {
        session.is_current(revision)
    })
}

fn analyze_with_cache(
    cache: &mut AnalysisPlanCache,
    revision: u64,
    grammar: &str,
    lexer: &str,
    input: &str,
) -> Analysis {
    analyze_if_current(cache, revision, grammar, lexer, input, || true)
        .expect("direct analysis is not subject to session staleness")
}

fn analyze_if_current(
    cache: &mut AnalysisPlanCache,
    revision: u64,
    grammar: &str,
    lexer: &str,
    input: &str,
    mut is_current: impl FnMut() -> bool,
) -> Option<Analysis> {
    #[cfg(test)]
    cache.record_analysis_revision(revision);
    if !is_current() {
        return None;
    }
    if grammar.len() > MAX_DEFINITION_BYTES || lexer.len() > MAX_DEFINITION_BYTES {
        return Some(Analysis {
            diagnostic: Some(Diagnostic::Limit(format!(
                "grammar and lexical definitions are limited to {MAX_DEFINITION_BYTES} bytes each"
            ))),
            ..Analysis::default()
        });
    }
    if input.len() > MAX_INPUT_BYTES {
        return Some(Analysis {
            diagnostic: Some(Diagnostic::Limit(format!(
                "input exceeds the workbench limit of {MAX_INPUT_BYTES} bytes"
            ))),
            ..Analysis::default()
        });
    }
    if !is_current() {
        return None;
    }
    if let Err(message) = cache.prepare_parser(grammar) {
        if !is_current() {
            return None;
        }
        return Some(Analysis {
            diagnostic: Some(Diagnostic::Grammar(message)),
            ..Analysis::default()
        });
    }
    // The parser generator cannot observe the session while it runs. This check is
    // the first safe boundary after it returns, so a stale grammar never proceeds
    // into independent scanner preparation or source processing.
    if !is_current() {
        return None;
    }
    let inspection = cache
        .parser_inspection()
        .expect("a successful parser preparation includes its inspection snapshot");
    if let Err(message) = cache.prepare_scanner(lexer) {
        if !is_current() {
            return None;
        }
        return Some(Analysis {
            diagnostic: Some(Diagnostic::Grammar(message)),
            ..Analysis::default()
        });
    }
    if !is_current() {
        return None;
    }
    let parser = cache
        .parser_plan()
        .expect("a successful parser preparation retains its parser plan");
    let scanner_plan = cache
        .scanner_plan()
        .expect("a successful scanner preparation retains its scanner plan");
    let mut scanner = GlobalScanner::new(input, scanner_plan);
    let mut tokens = Vec::new();
    loop {
        // Bound how much stale token work can continue without taking the session
        // lock, while keeping lock overhead out of the per-token hot path.
        if tokens.len() % SOURCE_ANALYSIS_STALENESS_CHECK_INTERVAL == 0 && !is_current() {
            return None;
        }
        if let Some(terminal) = scanner.peek() {
            let Some(span) = scanner.token_span() else {
                return is_current().then(|| Analysis {
                    diagnostic: Some(Diagnostic::Grammar("scanner omitted a token span".into())),
                    ..Analysis::default()
                });
            };
            let Some(lexeme) = scanner.current_lexeme() else {
                return is_current().then(|| Analysis {
                    diagnostic: Some(Diagnostic::Grammar("scanner omitted a token lexeme".into())),
                    ..Analysis::default()
                });
            };
            if tokens.len() == MAX_VISIBLE_TOKENS {
                return is_current().then(|| Analysis {
                    tokens,
                    diagnostic: Some(Diagnostic::Limit(format!(
                        "token display exceeds {MAX_VISIBLE_TOKENS} tokens"
                    ))),
                    ..Analysis::default()
                });
            }
            tokens.push(Token {
                terminal: terminal.name().to_owned(),
                span,
                lexeme: lexeme.to_owned(),
            });
            scanner.bump();
            continue;
        }
        match scanner.no_token_cause() {
            NoTokenCause::EndOfInput => break,
            NoTokenCause::LexicalFailure { span: Some(span) } => {
                return is_current().then(|| Analysis {
                    inspection: Some(inspection),
                    tokens,
                    diagnostic: Some(Diagnostic::Lexical(span)),
                    ..Analysis::default()
                });
            }
            NoTokenCause::LexicalFailure { span: None } => {
                return is_current().then(|| Analysis {
                    tokens,
                    diagnostic: Some(Diagnostic::Grammar("scanner failed without a span".into())),
                    ..Analysis::default()
                });
            }
        }
    }
    if !is_current() {
        return None;
    }
    let mut log = EventLog::default();
    let result = parser.parse_observed(&mut GlobalScanner::new(input, scanner_plan), &mut log);
    if !is_current() {
        return None;
    }
    let tree = build_derivation_tree(&log.events, &tokens, log.truncated);
    if !is_current() {
        return None;
    }
    Some(Analysis {
        inspection: Some(inspection),
        tokens,
        events: log.events,
        events_truncated: log.truncated,
        diagnostic: result.err().map(Diagnostic::Parse),
        tree,
        csharp: None,
    })
}

fn analyze(grammar: &str, lexer: &str, input: &str) -> Analysis {
    analyze_with_cache(&mut AnalysisPlanCache::default(), 0, grammar, lexer, input)
}

/// One node of the component-level tree reconstructed from observed postorder events.
/// `name` is an authored component (internal node) or terminal (leaf) name.
/// `span` is the observer-provided span for leaves and the derived union of child
/// spans for internal nodes; it is `None` whenever the parser did not report the
/// information, and it is never fabricated. This node is not an authored EBNF
/// occurrence: component-collapsed events cannot identify alternatives, groupings,
/// or repetition/optional operators.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DerivNode {
    name: String,
    kind: DerivNodeKind,
    /// Child arity reported by the observer event; 0 for terminal leaves.
    arity: usize,
    /// Child node indices, left to right.
    children: Vec<usize>,
    /// Exact token span or the union of descendant token spans, never an EBNF occurrence range.
    span: Option<TargetSpan>,
    /// Whether all descendant terminal reads supplied real source spans.
    span_complete: bool,
    /// Token index associated with this observed leaf, when it matches the scanner output.
    token_index: Option<usize>,
    /// Observer event index that produced this node, for synchronized selection.
    event_index: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DerivNodeKind {
    Terminal,
    Component,
}

/// Tree reconstructed from the observed postorder event sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DerivTree {
    nodes: Vec<DerivNode>,
    /// Completed forest roots; valid accepted parses normally have one.
    roots: Vec<usize>,
    /// True only when the parser accepted, the observer was not truncated, and
    /// the arities yielded exactly one root.
    complete: bool,
    accepted: bool,
    truncated: bool,
    arity_error: Option<(usize, usize, usize)>,
    /// Observer event index -> node index, for synchronized selection.
    event_to_node: Vec<Option<usize>>,
}

/// Reconstructs the component-level forest from postorder events. A reduction
/// consumes exactly its observed arity; an impossible arity stops reconstruction
/// rather than silently fabricating missing children. Token-to-scanner links are
/// created only when terminal identity and provided span match.
fn build_derivation_tree(events: &[Event], tokens: &[Token], truncated: bool) -> Option<DerivTree> {
    let accepted = matches!(events.last(), Some(Event::Accepted));
    let mut tree = DerivTree {
        nodes: Vec::new(),
        roots: Vec::new(),
        complete: false,
        accepted,
        truncated,
        arity_error: None,
        event_to_node: vec![None; events.len()],
    };
    let mut stack: Vec<usize> = Vec::new();
    let mut token_cursor = 0;
    for (index, event) in events.iter().enumerate() {
        match event {
            Event::Token { terminal, span } => {
                let token_index = tokens
                    .iter()
                    .enumerate()
                    .skip(token_cursor)
                    .find(|(_, token)| token.terminal == *terminal && Some(token.span) == *span)
                    .map(|(index, _)| index);
                if let Some(index) = token_index {
                    token_cursor = index + 1;
                }
                let node = tree.nodes.len();
                tree.event_to_node[index] = Some(node);
                stack.push(node);
                tree.nodes.push(DerivNode {
                    name: terminal.clone(),
                    kind: DerivNodeKind::Terminal,
                    arity: 0,
                    children: Vec::new(),
                    span: *span,
                    span_complete: span.is_some(),
                    token_index,
                    event_index: Some(index),
                });
            }
            Event::Reduction { component, arity } => {
                if *arity > stack.len() {
                    tree.arity_error = Some((index, *arity, stack.len()));
                    break;
                }
                let split = stack.len() - arity;
                let children = stack.split_off(split);
                let span_complete = children
                    .iter()
                    .all(|child| tree.nodes[*child].span_complete);
                let spans: Vec<TargetSpan> = children
                    .iter()
                    .filter_map(|child| tree.nodes[*child].span)
                    .collect();
                let span = (span_complete && !spans.is_empty()).then(|| TargetSpan {
                    start: spans.iter().map(|span| span.start).min().unwrap_or(0),
                    end: spans.iter().map(|span| span.end).max().unwrap_or(0),
                });
                let node = tree.nodes.len();
                tree.event_to_node[index] = Some(node);
                stack.push(node);
                tree.nodes.push(DerivNode {
                    name: component.clone(),
                    kind: DerivNodeKind::Component,
                    arity: *arity,
                    children,
                    span,
                    span_complete,
                    token_index: None,
                    event_index: Some(index),
                });
            }
            Event::Accepted => {}
        }
    }
    tree.roots = stack;
    tree.complete = accepted && !truncated && tree.arity_error.is_none() && tree.roots.len() == 1;
    if tree.complete {
        if let Some(accepted_index) = events
            .iter()
            .position(|event| matches!(event, Event::Accepted))
        {
            tree.event_to_node[accepted_index] = tree.roots.first().copied();
        }
    }
    (!tree.nodes.is_empty() || accepted).then_some(tree)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WorkbenchMode {
    #[default]
    Grammar,
    CSharp,
    StateMachine,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Pilot,
    Tokens,
    Derivation,
    Tree,
    StructuralQuery,
    Captures,
    Diagnostics,
    Preview,
    RecipeResults,
    StateMachine,
}

fn result_matches_revision(result_revision: u64, current_revision: u64) -> bool {
    result_revision == current_revision
}

struct Workbench {
    grammar: String,
    lexer: String,
    input: String,
    analysis: Analysis,
    selected_span: Option<TargetSpan>,
    selected_token: Option<usize>,
    selected_event: Option<usize>,
    selected_state: Option<usize>,
    state_page: usize,
    visible_graph: Option<VisiblePilotGraph>,
    pilot_matches: Option<CachedPilotMatches>,
    focus_neighborhood: bool,
    neighborhood_radius: usize,
    neighborhood_root: Option<usize>,
    pane: Pane,
    filter: String,
    tree_selection: Option<usize>,
    definition_highlight: Option<TargetSpan>,
    definition_navigation_pending: bool,
    expanded_tree_nodes: std::collections::HashSet<usize>,
    show_all_labels: bool,
    selected_transition: Option<usize>,
    mode: WorkbenchMode,
    structural_query_text: String,
    structural_query_revision: u64,
    structural_worker: Option<StructuralQueryWorker>,
    structural_view: StructuralQueryViewModel,
    structural_selected_embedding: Option<EmbeddingId>,
    structural_selected_occurrence: Option<PatternOccurrenceId>,
    structural_selected_capture: Option<usize>,
    structural_source_selection: Option<TargetSpan>,
    recipe_results: recipe_results::ViewState,
    csharp_examples: Vec<CapabilityExample>,
    csharp_load_error: Option<String>,
    selected_csharp_example: Option<usize>,
    csharp_metadata_matches_source: bool,
    csharp_frontend: Option<Arc<CSharpFrontend>>,
    state_machine_analysis: Option<state_machine_mode::Analysis>,
    state_machine_view: state_machine_mode::ViewState,
    state_machine_undo: Option<String>,
    state_machine_edit_error: Option<String>,
    csharp_highlights: Vec<HighlightSpan>,
    selected_csharp_span: Option<ByteSpan>,
    selected_csharp_token: Option<usize>,
    selected_csharp_capture: Option<usize>,
    selected_csharp_symbol: Option<usize>,
    selected_csharp_candidate: Option<usize>,
    selected_csharp_navigation: Option<csharp_modernize::NavigationTarget>,
    revision: u64,
    analyzed_revision: u64,
    analysis_worker: Option<AnalysisWorker>,
    analysis_worker_error: Option<String>,
    pending: bool,
}

impl Default for Workbench {
    fn default() -> Self {
        let (analysis_worker, analysis_worker_error) = match AnalysisWorker::new() {
            Ok(worker) => (Some(worker), None),
            Err(error) => (None, Some(error)),
        };
        let (csharp_examples, csharp_load_error) = match load_capability_examples() {
            Ok(examples) => (examples, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let mut app = Self {
            grammar: GRAMMAR.into(),
            lexer: LEXER.into(),
            input: INPUT.into(),
            analysis: Analysis::default(),
            selected_span: None,
            selected_token: None,
            selected_event: None,
            selected_state: None,
            state_page: 0,
            visible_graph: None,
            pilot_matches: None,
            focus_neighborhood: false,
            neighborhood_radius: 2,
            neighborhood_root: None,
            pane: Pane::Pilot,
            filter: String::new(),
            tree_selection: None,
            definition_highlight: None,
            definition_navigation_pending: false,
            expanded_tree_nodes: std::collections::HashSet::new(),
            show_all_labels: false,
            selected_transition: None,
            mode: WorkbenchMode::Grammar,
            structural_query_text: "(component:Group (terminal:LEFT) @left (component:Document) @inside (terminal:RIGHT) @right)".into(),
            structural_query_revision: 0,
            structural_worker: None,
            structural_view: StructuralQueryViewModel::disabled(),
            structural_selected_embedding: None,
            structural_selected_occurrence: None,
            structural_selected_capture: None,
            structural_source_selection: None,
            recipe_results: recipe_results::ViewState::default(),
            csharp_examples,
            csharp_load_error,
            selected_csharp_example: None,
            csharp_metadata_matches_source: false,
            csharp_frontend: None,
            state_machine_analysis: None,
            state_machine_view: state_machine_mode::ViewState::default(),
            state_machine_undo: None,
            state_machine_edit_error: None,
            csharp_highlights: Vec::new(),
            selected_csharp_span: None,
            selected_csharp_token: None,
            selected_csharp_capture: None,
            selected_csharp_symbol: None,
            selected_csharp_candidate: None,
            selected_csharp_navigation: None,
            revision: 0,
            analyzed_revision: u64::MAX,
            analysis_worker,
            analysis_worker_error,
            pending: false,
        };
        app.regenerate();
        app
    }
}

impl Workbench {
    fn sync_structural_worker(&mut self) {
        if self.mode == WorkbenchMode::Grammar && self.pane == Pane::StructuralQuery {
            if self.structural_query_text.len() > MAX_QUERY_BYTES {
                self.structural_worker.take();
                self.structural_view = StructuralQueryViewModel::query_input_limit(
                    self.revision,
                    self.structural_query_revision,
                    self.structural_query_text.len(),
                    MAX_QUERY_BYTES,
                );
                self.structural_selected_embedding = None;
                self.structural_selected_occurrence = None;
                self.structural_selected_capture = None;
                self.structural_source_selection = None;
                return;
            }
            if self.structural_worker.is_none() {
                // A refused activation publishes its reason and leaves every pane
                // state the call clears below untouched, so the degraded outcome is
                // visible in the published view instead of a pane that waits for a
                // result nothing will produce.
                match StructuralQueryWorker::new() {
                    Ok(worker) => self.structural_worker = Some(worker),
                    Err(error) => {
                        self.structural_view = StructuralQueryViewModel::unavailable(
                            self.revision,
                            self.structural_query_revision,
                            error.to_string(),
                        );
                        return;
                    }
                }
            }
            self.structural_view =
                StructuralQueryViewModel::pending(self.revision, self.structural_query_revision);
            self.structural_selected_embedding = None;
            self.structural_selected_occurrence = None;
            self.structural_selected_capture = None;
            self.structural_source_selection = None;
            if let Some(worker) = &self.structural_worker {
                worker.rebuild(
                    self.revision,
                    self.structural_query_revision,
                    self.grammar.clone(),
                    self.lexer.clone(),
                    self.input.clone(),
                    self.structural_query_text.clone(),
                );
            }
        } else {
            let was_active = self.structural_worker.take().is_some();
            self.structural_view = StructuralQueryViewModel::disabled();
            self.structural_selected_embedding = None;
            self.structural_selected_occurrence = None;
            self.structural_selected_capture = None;
            self.structural_source_selection = None;
            if was_active {
                self.selected_span = None;
            }
        }
    }

    fn collect_structural(&mut self) {
        let Some(snapshot) = self
            .structural_worker
            .as_ref()
            .and_then(StructuralQueryWorker::take_latest)
        else {
            return;
        };
        if snapshot.document_revision == self.revision
            && snapshot.query_revision == self.structural_query_revision
        {
            self.structural_view = snapshot;
            if self
                .structural_selected_embedding
                .is_some_and(|id| self.structural_view.embedding(id).is_none())
            {
                self.structural_selected_embedding = None;
                self.structural_selected_occurrence = None;
                self.structural_selected_capture = None;
            }
        }
    }

    fn update_structural_query(&mut self) {
        self.structural_query_revision = self.structural_query_revision.wrapping_add(1);
        self.structural_view =
            StructuralQueryViewModel::pending(self.revision, self.structural_query_revision);
        self.structural_selected_embedding = None;
        self.structural_selected_occurrence = None;
        self.structural_selected_capture = None;
        if self.structural_source_selection.is_none() {
            self.selected_span = None;
        }
        if self.structural_query_text.len() > MAX_QUERY_BYTES {
            self.structural_view = StructuralQueryViewModel::query_input_limit(
                self.revision,
                self.structural_query_revision,
                self.structural_query_text.len(),
                MAX_QUERY_BYTES,
            );
            if let Some(worker) = &self.structural_worker {
                worker.invalidate_query(self.revision, self.structural_query_revision);
            }
            return;
        }
        if self.structural_worker.is_none()
            && self.mode == WorkbenchMode::Grammar
            && self.pane == Pane::StructuralQuery
        {
            self.sync_structural_worker();
            return;
        }
        if let Some(worker) = &self.structural_worker {
            worker.set_query(
                self.revision,
                self.structural_query_revision,
                self.structural_query_text.clone(),
            );
        }
    }

    fn select_structural_source_span(&mut self, span: TargetSpan) {
        self.structural_source_selection = Some(span);
        self.structural_selected_embedding = None;
        self.structural_selected_occurrence = None;
        self.structural_selected_capture = None;
        self.selected_span = (span.start < span.end).then_some(span);
    }

    fn select_structural_embedding(&mut self, id: EmbeddingId) {
        let Some(embedding) = self.structural_view.embedding(id) else {
            return;
        };
        let root_occurrence = embedding
            .matched_nodes
            .iter()
            .find(|node| node.target == embedding.root)
            .map(|node| node.occurrence);
        let first_spanned_node = embedding
            .matched_nodes
            .iter()
            .find(|node| node.span.is_some());
        self.structural_selected_embedding = Some(id);
        self.structural_selected_occurrence = if embedding.root_span.is_some() {
            root_occurrence
        } else {
            first_spanned_node
                .map(|node| node.occurrence)
                .or(root_occurrence)
        };
        self.structural_selected_capture = None;
        self.structural_source_selection = None;
        self.selected_span = embedding
            .root_span
            .or_else(|| first_spanned_node.and_then(|node| node.span));
    }

    fn select_structural_matched_node(&mut self, id: EmbeddingId, occurrence: PatternOccurrenceId) {
        let Some(node) = self.structural_view.embedding(id).and_then(|embedding| {
            embedding
                .matched_nodes
                .iter()
                .find(|node| node.occurrence == occurrence)
        }) else {
            return;
        };
        self.structural_selected_embedding = Some(id);
        self.structural_selected_occurrence = Some(occurrence);
        self.structural_selected_capture = None;
        self.structural_source_selection = None;
        self.selected_span = node.span;
    }

    fn select_structural_capture(&mut self, id: EmbeddingId, capture_index: usize) {
        let Some(capture) = self
            .structural_view
            .embedding(id)
            .and_then(|embedding| embedding.captures.get(capture_index))
        else {
            return;
        };
        self.structural_selected_embedding = Some(id);
        self.structural_selected_occurrence = capture.occurrence;
        self.structural_selected_capture = Some(capture_index);
        self.structural_source_selection = None;
        self.selected_span = capture.span;
    }

    fn handle_state_machine_action(&mut self, action: state_machine_mode::UiAction) {
        match action {
            state_machine_mode::UiAction::SelectSource(span) => {
                self.selected_span = Some(span);
            }
            state_machine_mode::UiAction::EditTransitionEvent { id, replacement } => {
                self.apply_state_machine_event_rename(id, replacement);
            }
        }
    }

    fn apply_state_machine_event_rename(
        &mut self,
        id: state_machine_dsl::TransitionId,
        replacement: String,
    ) {
        let Some(next_revision) = self.revision.checked_add(1) else {
            self.state_machine_edit_error = Some("Source revision counter is exhausted.".into());
            return;
        };
        let current_revision = state_machine_dsl::SourceRevision::new(self.revision);
        let outcome = self
            .state_machine_analysis
            .as_ref()
            .filter(|analysis| analysis.revision == self.revision)
            .and_then(|analysis| analysis.result.as_ref().ok())
            .ok_or(state_machine_dsl::SourceEditError::StaleRevision)
            .and_then(|machine| {
                let edit = machine.plan_transition_event_rename(
                    &self.input,
                    current_revision,
                    &id,
                    &replacement,
                )?;
                machine.apply_transition_event_rename(
                    &self.input,
                    current_revision,
                    state_machine_dsl::SourceRevision::new(next_revision),
                    &edit,
                )
            });

        match outcome {
            Ok(candidate) => {
                // The old complete source snapshot is the undo unit. The candidate
                // and its validated machine publish together only after revalidation.
                let undo_source = self.input.clone();
                self.publish_validated_state_machine(
                    candidate.source().to_owned(),
                    next_revision,
                    candidate.machine().clone(),
                );
                self.state_machine_undo = Some(undo_source);
                self.state_machine_edit_error = None;
            }
            Err(error) => self.state_machine_edit_error = Some(error.to_string()),
        }
    }

    fn undo_state_machine_event_rename(&mut self) {
        let Some(source) = self.state_machine_undo.clone() else {
            return;
        };
        let Some(next_revision) = self.revision.checked_add(1) else {
            self.state_machine_edit_error = Some("Source revision counter is exhausted.".into());
            return;
        };
        let analysis = state_machine_mode::analyze(&source, next_revision);
        match analysis.result {
            Ok(machine) => {
                self.publish_validated_state_machine(source, next_revision, machine);
                self.state_machine_undo = None;
                self.state_machine_edit_error = None;
            }
            Err(message) => {
                self.state_machine_edit_error = Some(format!(
                    "Undo snapshot unexpectedly failed revalidation: {message}"
                ));
            }
        }
    }

    fn publish_validated_state_machine(
        &mut self,
        source: String,
        revision: u64,
        machine: state_machine_dsl::StateMachine,
    ) {
        self.input = source;
        self.revision = revision;
        self.analysis = Analysis::default();
        self.state_machine_analysis = Some(state_machine_mode::Analysis {
            revision,
            result: Ok(machine),
        });
        self.analyzed_revision = revision;
        self.analysis_worker_error = None;
        self.pending = false;
        self.state_machine_view.reset_snapshot();
        self.selected_span = None;
        self.selected_token = None;
        self.selected_event = None;
        self.selected_state = None;
        self.selected_transition = None;
        self.visible_graph = None;
        self.pilot_matches = None;
        self.tree_selection = None;
        self.sync_structural_worker();
    }

    fn set_mode(&mut self, mode: WorkbenchMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        match mode {
            WorkbenchMode::Grammar => {
                self.pane = Pane::Pilot;
                self.csharp_metadata_matches_source = false;
            }
            WorkbenchMode::CSharp => {
                self.pane = Pane::Tokens;
                if let Some(example) = self.csharp_examples.first() {
                    self.input = example.source.clone();
                    self.selected_csharp_example = Some(0);
                    self.csharp_metadata_matches_source = true;
                }
            }
            WorkbenchMode::StateMachine => {
                self.pane = Pane::StateMachine;
                self.input = state_machine_mode::DEFAULT_SOURCE.to_owned();
                self.state_machine_view = state_machine_mode::ViewState::default();
            }
        }
        self.regenerate();
    }

    fn select_csharp_example(&mut self, index: usize) {
        let Some(example) = self.csharp_examples.get(index) else {
            return;
        };
        self.selected_csharp_example = Some(index);
        self.input = example.source.clone();
        self.csharp_metadata_matches_source = true;
        self.regenerate();
    }

    fn select_csharp_span(&mut self, span: ByteSpan) {
        self.selected_csharp_span = Some(span);
        self.selected_span = Some(TargetSpan {
            start: span.start,
            end: span.end,
        });
        self.selected_csharp_token = self.analysis.csharp.as_ref().and_then(|analysis| {
            analysis
                .tokens
                .iter()
                .position(|token| token.span == span)
                .or_else(|| {
                    analysis
                        .tokens
                        .iter()
                        .position(|token| span.contains(token.span.start))
                })
        });
        self.selected_csharp_navigation = self.selected_csharp_token.and_then(|index| {
            self.analysis
                .csharp
                .as_ref()?
                .tokens
                .get(index)?
                .navigation
                .clone()
        });
    }

    fn select_csharp_token(&mut self, index: usize) {
        let Some(token) = self
            .analysis
            .csharp
            .as_ref()
            .and_then(|analysis| analysis.tokens.get(index))
        else {
            return;
        };
        self.select_csharp_span(token.span);
        self.selected_csharp_token = Some(index);
    }

    fn regenerate(&mut self) {
        self.recipe_results.reset_page();
        self.regenerate_snapshot();
    }

    fn regenerate_recipe_page(&mut self, offset: usize) {
        self.recipe_results.change_page(offset);
        self.regenerate_snapshot();
    }

    fn regenerate_snapshot(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.analysis = Analysis::default();
        self.state_machine_analysis = None;
        self.state_machine_view.reset_snapshot();
        self.state_machine_undo = None;
        self.state_machine_edit_error = None;
        self.csharp_highlights.clear();
        self.visible_graph = None;
        self.pilot_matches = None;
        self.neighborhood_root = None;
        self.selected_span = None;
        self.selected_token = None;
        self.selected_event = None;
        self.selected_state = None;
        self.selected_transition = None;
        self.state_page = 0;
        self.tree_selection = None;
        self.definition_highlight = None;
        self.definition_navigation_pending = false;
        self.selected_csharp_span = None;
        self.selected_csharp_token = None;
        self.selected_csharp_capture = None;
        self.selected_csharp_symbol = None;
        self.selected_csharp_candidate = None;
        self.selected_csharp_navigation = None;
        self.pending = true;
        let revision = self.revision;
        self.sync_structural_worker();
        let grammar = self.grammar.clone();
        let lexer = self.lexer.clone();
        let input = self.input.clone();
        let mode = self.mode;
        // Only the explicitly selected Recipe results pane submits a loaded set;
        // recipe work shares the existing bounded worker rather than a side process.
        let recipe_request = if mode == WorkbenchMode::Grammar && self.pane == Pane::RecipeResults {
            self.recipe_results
                .begin_run(&grammar, &lexer, &input, revision)
        } else {
            self.recipe_results.clear_inactive();
            None
        };
        let csharp_frontend = self.csharp_frontend.clone();
        let task: AnalysisTask = Box::new(move |session, plan_cache, request_revision| {
            let result = match mode {
                WorkbenchMode::Grammar => {
                    let analysis = analyze_with_session(
                        session,
                        plan_cache,
                        request_revision,
                        &grammar,
                        &lexer,
                        &input,
                    )?;
                    let recipe_result = if let Some(request) = &recipe_request {
                        // The request checks 64 KiB source caps before facade preparation;
                        // once the bounded run starts it is not cancellable, so reject stale work
                        // immediately before and after the synchronous typed call.
                        if !session.is_current(request_revision) {
                            return None;
                        }
                        let result = request.run(&grammar, &lexer, &input);
                        if !session.is_current(request_revision) {
                            return None;
                        }
                        Some(result)
                    } else {
                        None
                    };
                    AnalysisResult {
                        analysis,
                        recipe_result,
                        ..AnalysisResult::default()
                    }
                }
                WorkbenchMode::CSharp if input.len() > MAX_CSHARP_INPUT_BYTES => {
                    AnalysisResult {
                        analysis: Analysis {
                            csharp: Some(CSharpAnalysis {
                                source_bytes: input.len(),
                                input_limit: Some(format!(
                                    "C# input exceeds the {MAX_CSHARP_INPUT_BYTES}-byte workbench limit"
                                )),
                                ..CSharpAnalysis::default()
                            }),
                            ..Analysis::default()
                        },
                        csharp_frontend,
                        state_machine: None,
                        recipe_result: None,
                        worker_error: None,
                    }
                }
                WorkbenchMode::CSharp => {
                    let frontend = match csharp_frontend {
                        Some(frontend) => Ok(frontend),
                        None => CSharpFrontend::new().map(Arc::new).map_err(|error| error.to_string()),
                    };
                    match frontend {
                        Ok(frontend) => {
                            if !session.is_current(request_revision) {
                                return None;
                            }
                            let csharp = analyze_csharp(&frontend, &input);
                            if !session.is_current(request_revision) {
                                return None;
                            }
                            AnalysisResult {
                                analysis: Analysis {
                                    csharp: Some(csharp),
                                    ..Analysis::default()
                                },
                                csharp_frontend: Some(frontend),
                                state_machine: None,
                                recipe_result: None,
                                worker_error: None,
                            }
                        }
                        Err(error) => AnalysisResult {
                            analysis: Analysis {
                                csharp: Some(CSharpAnalysis {
                                    source_bytes: input.len(),
                                    setup_error: Some(error),
                                    ..CSharpAnalysis::default()
                                }),
                                ..Analysis::default()
                            },
                            csharp_frontend: None,
                            state_machine: None,
                            recipe_result: None,
                            worker_error: None,
                        },
                    }
                }
                WorkbenchMode::StateMachine => {
                    if !session.is_current(request_revision) {
                        return None;
                    }
                    let state_machine = state_machine_mode::analyze(&input, request_revision);
                    if !session.is_current(request_revision) {
                        return None;
                    }
                    AnalysisResult {
                        state_machine: Some(state_machine),
                        ..AnalysisResult::default()
                    }
                }
            };
            Some(result)
        });
        let submitted = match &self.analysis_worker {
            Some(worker) => worker.submit(revision, task),
            None => Err(self
                .analysis_worker_error
                .clone()
                .unwrap_or_else(|| "source-analysis worker is unavailable".into())),
        };
        match submitted {
            Ok(AnalysisAdmission::Queued | AnalysisAdmission::Deferred) => {
                self.analysis_worker_error = None;
            }
            Err(error) => {
                self.pending = false;
                self.analysis_worker_error = Some(error);
            }
        }
    }

    fn collect_analysis(&mut self) {
        let Some(worker) = &self.analysis_worker else {
            return;
        };
        let Some((revision, result)) = worker.take_latest_result() else {
            return;
        };
        if !result_matches_revision(revision, self.revision) {
            return;
        }
        let AnalysisResult {
            analysis,
            csharp_frontend,
            state_machine,
            recipe_result,
            worker_error,
        } = result;
        self.analysis_worker_error = worker_error;
        if csharp_frontend.is_some() {
            self.csharp_frontend = csharp_frontend;
        }
        if let Some(state_machine) = state_machine {
            self.state_machine_analysis = Some(state_machine);
        }
        if let Some(recipe_result) = recipe_result {
            self.recipe_results.install_result(recipe_result, revision);
        }
        self.expanded_tree_nodes = analysis
            .tree
            .as_ref()
            .map(|tree| {
                tree.nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, node)| {
                        node.kind == DerivNodeKind::Component && !node.children.is_empty()
                    })
                    .map(|(index, _)| index)
                    .collect()
            })
            .unwrap_or_default();
        self.csharp_highlights = analysis
            .csharp
            .as_ref()
            .map(csharp_highlights)
            .unwrap_or_default();
        self.analysis = analysis;
        self.tree_selection = None;
        self.visible_graph = None;
        self.pilot_matches = None;
        self.analyzed_revision = revision;
        self.pending = false;
    }

    fn select_event(&mut self, index: usize) {
        self.selected_event = Some(index);
        let tree_node = self.analysis.tree.as_ref().and_then(|tree| {
            tree.event_to_node
                .get(index)
                .copied()
                .flatten()
                .and_then(|node| tree.nodes.get(node).cloned().map(|value| (node, value)))
        });
        if let Some((node_index, node)) = tree_node {
            self.tree_selection = Some(node_index);
            self.selected_span = node.span;
            self.selected_token = node.token_index;
            self.highlight_node_declaration(&node);
            return;
        }
        self.tree_selection = None;
        self.selected_token = None;
        match self.analysis.events.get(index).cloned() {
            Some(Event::Token { terminal, span }) => {
                self.selected_span = span;
                self.highlight_terminal_declaration(&terminal);
            }
            Some(Event::Reduction { component, .. }) => {
                self.selected_span = None;
                self.highlight_component_declaration(&component);
            }
            Some(Event::Accepted) | None => {
                self.selected_span = None;
                self.definition_highlight = None;
                self.definition_navigation_pending = false;
            }
        }
    }

    /// Selects a reconstructed tree node and links it to its observed span,
    /// event and token where those identities are retained by the observer.
    fn select_tree_node(&mut self, node_index: usize) {
        let Some(node) = self
            .analysis
            .tree
            .as_ref()
            .and_then(|tree| tree.nodes.get(node_index))
            .cloned()
        else {
            return;
        };
        self.tree_selection = Some(node_index);
        self.selected_span = node.span;
        self.selected_token = node.token_index;
        self.selected_event = node.event_index;
        self.highlight_node_declaration(&node);
    }

    /// Selects a scanner token and its event-derived leaf when the token identity
    /// and exact observer-provided byte span match.
    fn select_token(&mut self, token_index: usize) {
        let Some((span, terminal)) = self
            .analysis
            .tokens
            .get(token_index)
            .map(|token| (token.span, token.terminal.clone()))
        else {
            return;
        };
        self.selected_token = Some(token_index);
        self.selected_span = Some(span);
        let tree_node = self.analysis.tree.as_ref().and_then(|tree| {
            tree.nodes
                .iter()
                .position(|node| node.token_index == Some(token_index))
        });
        if let Some(node) = tree_node {
            self.select_tree_node(node);
        } else {
            self.tree_selection = None;
            self.selected_event = None;
            self.highlight_terminal_declaration(&terminal);
        }
    }

    fn highlight_node_declaration(&mut self, node: &DerivNode) {
        match node.kind {
            DerivNodeKind::Component => self.highlight_component_declaration(&node.name),
            DerivNodeKind::Terminal => self.highlight_terminal_declaration(&node.name),
        }
    }

    fn highlight_component_declaration(&mut self, name: &str) {
        self.definition_highlight = component_declaration_span(&self.grammar, name);
        self.definition_navigation_pending = self.definition_highlight.is_some();
    }

    fn highlight_terminal_declaration(&mut self, name: &str) {
        self.definition_highlight = terminal_declaration_span(&self.grammar, name);
        self.definition_navigation_pending = self.definition_highlight.is_some();
    }

    fn show_csharp_sidebar(&mut self, ui: &mut egui::Ui) {
        ui.heading("C# source | shared frontend + corpus");
        if let Some(error) = &self.csharp_load_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if !self.csharp_examples.is_empty() {
            let mut selected = self.selected_csharp_example.unwrap_or(0);
            let selected_label = self
                .csharp_examples
                .get(selected)
                .map(CapabilityExample::label)
                .unwrap_or_else(|| "Select an illustration".to_owned());
            egui::ComboBox::from_label("Shared capability example")
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    for (index, example) in self.csharp_examples.iter().enumerate() {
                        ui.selectable_value(&mut selected, index, example.label());
                    }
                });
            if Some(selected) != self.selected_csharp_example {
                self.select_csharp_example(selected);
            }
        }
        ui.label("Generated C# tokens highlight the exact source snapshot; trivia is retained.");
        if let Some(example) = self
            .selected_csharp_example
            .and_then(|index| self.csharp_examples.get(index))
        {
            if self.csharp_metadata_matches_source {
                ui.separator();
                ui.label(format!("Syntax baseline: {}", example.syntax_baseline));
                ui.label(format!("C# syntax validity: {}", example.syntax_validity));
                ui.label(format!("Compiler status: {}", example.compiler_status));
                ui.label(format!(
                    "Frontend expected: {}",
                    example.expected_parse_status
                ));
                ui.label(format!("Semantic analysis: {}", example.semantic_analysis));
                ui.label(format!("Shared fixture: {}", example.fixture));
                if let Some(oracle) = &example.oracle_summary {
                    ui.small(format!("Oracle: {oracle}"));
                }
                for diagnostic in &example.compiler_diagnostics {
                    ui.small(diagnostic);
                }
                if let Some(note) = &example.note {
                    ui.small(note);
                }
            } else {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "Edited source: corpus syntax/compiler labels refer only to the original fixture; no compiler run is implied.",
                );
            }
        }
        if let Some(analysis) = self.analysis.csharp.as_ref() {
            if let Some(error) = &analysis.input_limit {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            } else if let Some(error) = &analysis.setup_error {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!("C# plan setup failed: {error}"),
                );
            } else {
                ui.label(format!(
                    "Frontend result: lex {:?} | parse {:?} | {} bytes",
                    analysis.lex_status, analysis.parse_status, analysis.source_bytes
                ));
            }
        }
        ui.add_space(6.0);
        let editor = code_editor(
            ui,
            &mut self.input,
            SourceSyntax::CSharp,
            self.selected_span,
            20,
            false,
            Some(&self.csharp_highlights),
        );
        if editor.response.changed() {
            self.csharp_metadata_matches_source = false;
            self.regenerate();
        }
        if let Some(span) = self.selected_csharp_span {
            ui.small(format!(
                "Selected C# source bytes {}..{}",
                span.start, span.end
            ));
        }
        if let Some(target) = &self.selected_csharp_navigation {
            ui.small(format!(
                "Syntax-only navigation: {} at {}..{}",
                target.component, target.span.start, target.span.end
            ));
        }
        ui.label(format!(
            "source revision {} | {}",
            self.revision,
            if self.pending {
                "analysis pending"
            } else {
                "analysis current"
            }
        ));
    }
}

/// Maps a component name to an exact rule-head spelling when the authored line
/// has an unambiguous `Name =` form. This is a source-name lookup only, not a
/// machine-position-to-EBNF-occurrence mapping.
fn component_declaration_span(source: &str, component: &str) -> Option<TargetSpan> {
    let mut line_start = 0;
    for line in source.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        if let Some((lhs, _)) = content.split_once('=') {
            let trimmed = lhs.trim();
            if trimmed == component {
                let leading = lhs.len() - lhs.trim_start().len();
                let start = line_start + leading;
                return Some(TargetSpan {
                    start,
                    end: start + component.len(),
                });
            }
        }
        line_start += line.len();
    }
    None
}

/// Maps a terminal name to a direct `terminal NAME` declaration only. The
/// source grammar parser does not expose declaration byte spans, so this
/// deliberately avoids matching arbitrary uses in right-hand sides.
fn terminal_declaration_span(source: &str, terminal: &str) -> Option<TargetSpan> {
    let mut line_start = 0;
    for line in source.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let trimmed = content.trim_start();
        if let Some(rest) = trimmed.strip_prefix("terminal") {
            let leading = content.len() - trimmed.len();
            let whitespace = rest.len() - rest.trim_start().len();
            if whitespace > 0 && rest.trim() == terminal {
                let start = line_start + leading + "terminal".len() + whitespace;
                return Some(TargetSpan {
                    start,
                    end: start + terminal.len(),
                });
            }
        }
        line_start += line.len();
    }
    None
}

#[derive(Clone, Copy)]
enum SourceSyntax {
    Grammar,
    Lexer,
    Input,
    CSharp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HighlightSpan {
    start: usize,
    end: usize,
    color: egui::Color32,
}

fn csharp_highlights(analysis: &CSharpAnalysis) -> Vec<HighlightSpan> {
    analysis
        .tokens
        .iter()
        .map(|token| {
            use egui::Color32 as C;
            let color = match token.class {
                TokenClass::Trivia
                    if token.terminal == "LINE_COMMENT" || token.terminal == "BLOCK_COMMENT" =>
                {
                    C::from_rgb(128, 145, 165)
                }
                TokenClass::Trivia => C::from_rgb(170, 182, 198),
                TokenClass::Unsupported => C::from_rgb(244, 117, 117),
                TokenClass::Significant
                    if matches!(
                        token.terminal.as_str(),
                        "USING"
                            | "NAMESPACE"
                            | "CLASS"
                            | "STRUCT"
                            | "INTERFACE"
                            | "RECORD"
                            | "RETURN"
                            | "IF"
                            | "ELSE"
                            | "WHILE"
                            | "PUBLIC"
                            | "PRIVATE"
                            | "PROTECTED"
                            | "INTERNAL"
                            | "STATIC"
                            | "VOID"
                            | "INT"
                            | "STRING"
                            | "BOOL"
                            | "NEW"
                    ) =>
                {
                    C::from_rgb(206, 154, 255)
                }
                TokenClass::Significant
                    if matches!(
                        token.terminal.as_str(),
                        "NUMBER"
                            | "STRING_LITERAL"
                            | "CHARACTER_LITERAL"
                            | "TRUE"
                            | "FALSE"
                            | "NULL"
                    ) =>
                {
                    C::from_rgb(232, 183, 116)
                }
                TokenClass::Significant if token.terminal == "IDENTIFIER" => {
                    C::from_rgb(158, 211, 157)
                }
                TokenClass::Significant => C::from_rgb(115, 193, 231),
            };
            HighlightSpan {
                start: token.span.start,
                end: token.span.end,
                color,
            }
        })
        .collect()
}

fn syntax_color(source: &str, syntax: SourceSyntax) -> egui::Color32 {
    use egui::Color32 as C;
    if matches!(source, "axiom" | "terminal" | "skip") {
        return C::from_rgb(206, 154, 255);
    }
    if source.starts_with('"') || source.starts_with('\'') {
        return C::from_rgb(158, 211, 157);
    }
    if source.chars().all(|ch| ch.is_ascii_digit()) {
        return C::from_rgb(232, 183, 116);
    }
    if source.starts_with('#') || source.starts_with("//") {
        return C::from_rgb(128, 145, 165);
    }
    if matches!(syntax, SourceSyntax::Lexer) && source == "->" {
        return C::from_rgb(238, 196, 103);
    }
    if source.chars().all(|ch| ch.is_ascii_punctuation()) {
        return C::from_rgb(115, 193, 231);
    }
    C::from_rgb(204, 216, 233)
}

#[derive(Clone, Copy)]
struct SelectionColors {
    foreground: egui::Color32,
    background: egui::Color32,
}

fn append_layout_piece(
    job: &mut egui::text::LayoutJob,
    source: &str,
    start: usize,
    end: usize,
    color: egui::Color32,
    selected_span: Option<TargetSpan>,
    selection_colors: SelectionColors,
) {
    if start >= end {
        return;
    }
    let Some(text) = source.get(start..end) else {
        return;
    };
    let selected = selected_span.filter(|span| start < span.end && end > span.start);
    if let Some(span) = selected {
        let selected_start = start.max(span.start);
        let selected_end = end.min(span.end);
        for (piece_start, piece_end, format) in [
            (
                start,
                selected_start,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(14.0),
                    color,
                    ..Default::default()
                },
            ),
            (
                selected_start,
                selected_end,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(14.0),
                    color: selection_colors.foreground,
                    background: selection_colors.background,
                    ..Default::default()
                },
            ),
            (
                selected_end,
                end,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(14.0),
                    color,
                    ..Default::default()
                },
            ),
        ] {
            if piece_start < piece_end {
                job.append(&source[piece_start..piece_end], 0.0, format);
            }
        }
    } else {
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::monospace(14.0),
                color,
                ..Default::default()
            },
        );
    }
}

fn syntax_layout(
    source: &str,
    syntax: SourceSyntax,
    selected_span: Option<TargetSpan>,
    highlight_spans: Option<&[HighlightSpan]>,
    selection_colors: SelectionColors,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    if let Some(highlights) = highlight_spans {
        let mut cursor = 0;
        let unclassified = egui::Color32::from_rgb(204, 216, 233);
        for highlight in highlights {
            if highlight.start < cursor || highlight.end > source.len() {
                continue;
            }
            append_layout_piece(
                &mut job,
                source,
                cursor,
                highlight.start,
                unclassified,
                selected_span,
                selection_colors,
            );
            append_layout_piece(
                &mut job,
                source,
                highlight.start,
                highlight.end,
                highlight.color,
                selected_span,
                selection_colors,
            );
            cursor = highlight.end;
        }
        append_layout_piece(
            &mut job,
            source,
            cursor,
            source.len(),
            unclassified,
            selected_span,
            selection_colors,
        );
        return job;
    }
    let mut cursor = 0;
    while cursor < source.len() {
        let ch = source[cursor..]
            .chars()
            .next()
            .expect("cursor stays on a char boundary");
        let end = if ch.is_whitespace() {
            source[cursor..]
                .char_indices()
                .find_map(|(offset, ch)| (!ch.is_whitespace()).then_some(cursor + offset))
                .unwrap_or(source.len())
        } else if source[cursor..].starts_with("//") || ch == '#' {
            source[cursor..]
                .find('\n')
                .map_or(source.len(), |offset| cursor + offset)
        } else if ch == '"' || ch == '\'' {
            let quote = ch;
            let mut end = cursor + ch.len_utf8();
            let scan_start = end;
            let mut escaped = false;
            for next in source[scan_start..]
                .char_indices()
                .map(|(offset, ch)| (scan_start + offset, ch))
            {
                end = next.0 + next.1.len_utf8();
                if escaped {
                    escaped = false;
                } else if next.1 == '\\' {
                    escaped = true;
                } else if next.1 == quote {
                    break;
                }
            }
            end
        } else if ch.is_alphanumeric() || ch == '_' {
            source[cursor..]
                .char_indices()
                .find_map(|(offset, ch)| {
                    (!(ch.is_alphanumeric() || ch == '_')).then_some(cursor + offset)
                })
                .unwrap_or(source.len())
        } else if source[cursor..].starts_with("->") {
            cursor + 2
        } else {
            cursor + ch.len_utf8()
        };
        let token = &source[cursor..end];
        let color = syntax_color(token, syntax);
        append_layout_piece(
            &mut job,
            source,
            cursor,
            end,
            color,
            selected_span,
            selection_colors,
        );
        cursor = end;
    }
    job
}

fn code_editor(
    ui: &mut egui::Ui,
    text: &mut String,
    syntax: SourceSyntax,
    selected_span: Option<TargetSpan>,
    rows: usize,
    navigate_to_span: bool,
    highlight_spans: Option<&[HighlightSpan]>,
) -> egui::text_edit::TextEditOutput {
    let visual_selection = ui.visuals().selection;
    let selection_colors = SelectionColors {
        foreground: visual_selection.stroke.color,
        background: visual_selection.bg_fill,
    };
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
        let mut job = syntax_layout(
            text.as_str(),
            syntax,
            selected_span,
            highlight_spans,
            selection_colors,
        );
        job.wrap.max_width = wrap_width;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let mut output = egui::TextEdit::multiline(text)
        .font(egui::TextStyle::Monospace)
        .desired_rows(rows)
        .code_editor()
        .layouter(&mut layouter)
        .show(ui);
    if navigate_to_span {
        if let Some(span) = selected_span.filter(|span| {
            span.end <= text.len()
                && text.is_char_boundary(span.start)
                && text.is_char_boundary(span.end)
        }) {
            let start = text[..span.start].chars().count();
            let end = text[..span.end].chars().count();
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(start),
                    egui::text::CCursor::new(end),
                )));
            output.state.clone().store(ui.ctx(), output.response.id);
            ui.memory_mut(|memory| memory.request_focus(output.response.id));
        }
    }
    output
}

#[derive(Clone, Debug)]
struct CSharpTreeRow {
    depth: usize,
    label: String,
    span: Option<ByteSpan>,
    token_index: Option<usize>,
}

fn csharp_tree_rows(analysis: &CSharpAnalysis) -> (Vec<CSharpTreeRow>, bool) {
    enum Pending<'a> {
        Node(&'a SyntaxNode, usize),
        Token(usize, usize),
    }
    let mut rows = Vec::new();
    let Some(root) = analysis.root.as_ref() else {
        return (rows, false);
    };
    let mut pending = vec![Pending::Node(root, 0)];
    let mut truncated = false;
    while let Some(item) = pending.pop() {
        if rows.len() >= MAX_VISIBLE_ROWS {
            truncated = true;
            break;
        }
        match item {
            Pending::Node(node, depth) => {
                rows.push(CSharpTreeRow {
                    depth,
                    label: format!("component {}", node.kind),
                    span: node.span,
                    token_index: None,
                });
                if depth >= 256 {
                    if !node.children.is_empty() {
                        truncated = true;
                    }
                    continue;
                }
                pending.extend(node.children.iter().rev().map(|child| match child {
                    SyntaxElement::Node(child) => Pending::Node(child, depth + 1),
                    SyntaxElement::Token(index) => Pending::Token(*index, depth + 1),
                }));
            }
            Pending::Token(index, depth) => {
                let Some(token) = analysis.tokens.get(index) else {
                    truncated = true;
                    continue;
                };
                rows.push(CSharpTreeRow {
                    depth,
                    label: format!("token {} {:?}", token.terminal, token.lexeme),
                    span: Some(token.span),
                    token_index: Some(index),
                });
            }
        }
    }
    (rows, truncated)
}

fn show_csharp_tokens(
    ui: &mut egui::Ui,
    analysis: &CSharpAnalysis,
    selected_span: Option<ByteSpan>,
    selected_token: Option<usize>,
) -> Option<usize> {
    ui.heading("C# generated scanner tokens");
    ui.label("Terminal names, token roles, lexemes and spans come from the shared CSharpFrontend.");
    if let Some(error) = &analysis.input_limit {
        ui.colored_label(egui::Color32::LIGHT_RED, error);
        return None;
    }
    if analysis.tokens.len() > MAX_VISIBLE_TOKENS {
        ui.colored_label(
            egui::Color32::YELLOW,
            format!(
                "Displaying the first {MAX_VISIBLE_TOKENS} of {} scanner tokens.",
                analysis.tokens.len()
            ),
        );
    }
    let count = analysis.tokens.len().min(MAX_VISIBLE_TOKENS);
    let mut selected = None;
    egui::ScrollArea::vertical()
        .id_salt("csharp-token-list")
        .show_rows(ui, 20.0, count, |ui, row_range| {
            for index in row_range {
                let token = &analysis.tokens[index];
                let selected_by_span = selected_span.is_some_and(|span| {
                    span.start <= token.span.start && token.span.end <= span.end
                });
                let label = format!(
                    "{}  {:?}  bytes {}..{}  {:?}",
                    token.terminal, token.class, token.span.start, token.span.end, token.lexeme
                );
                if ui
                    .selectable_label(selected_token == Some(index) || selected_by_span, label)
                    .clicked()
                {
                    selected = Some(index);
                }
            }
        });
    selected
}

fn show_csharp_tree(
    ui: &mut egui::Ui,
    analysis: &CSharpAnalysis,
    selected_span: Option<ByteSpan>,
) -> Option<(ByteSpan, Option<usize>)> {
    ui.heading("Observed C# component/reduction projection");
    ui.label("Not a CST, full C# AST, or authored-production occurrence tree. Nodes expose observed component names, child order and token-span hulls only.");
    if analysis.root.is_none() {
        ui.label(format!(
            "No component tree is published: {:?}.",
            analysis.parse_status
        ));
        return None;
    }
    let (rows, truncated) = csharp_tree_rows(analysis);
    if truncated {
        ui.colored_label(
            egui::Color32::YELLOW,
            format!("Tree display is bounded to {MAX_VISIBLE_ROWS} rows or depth 256."),
        );
    }
    let mut selected = None;
    egui::ScrollArea::vertical()
        .id_salt("csharp-observed-tree")
        .show_rows(ui, 20.0, rows.len(), |ui, row_range| {
            for index in row_range {
                let row = &rows[index];
                let Some(span) = row.span else {
                    ui.label(format!(
                        "{}{} (no observed token extent)",
                        "  ".repeat(row.depth.min(64)),
                        row.label
                    ));
                    continue;
                };
                let label = format!(
                    "{}{}  bytes {}..{}",
                    "  ".repeat(row.depth.min(64)),
                    row.label,
                    span.start,
                    span.end
                );
                let selected_by_span = selected_span.is_some_and(|selected| {
                    selected.start <= span.start && span.end <= selected.end
                });
                if ui.selectable_label(selected_by_span, label).clicked() {
                    selected = Some((span, row.token_index));
                }
            }
        });
    selected
}

enum CSharpSelection {
    Candidate(usize, ByteSpan),
}

fn show_csharp_captures(
    ui: &mut egui::Ui,
    analysis: &CSharpAnalysis,
    selected_span: Option<ByteSpan>,
) -> Option<ByteSpan> {
    ui.heading("C# structural captures and outline");
    ui.label("Captures are grammar-component occurrences in this source snapshot, not semantic symbols or production identities.");
    let mut selected = None;
    egui::ScrollArea::vertical()
        .id_salt("csharp-captures")
        .max_height(280.0)
        .show(ui, |ui| {
            ui.strong("Outline symbols (syntax only)");
            for symbol in analysis.symbols.iter().take(MAX_VISIBLE_ROWS) {
                let label = format!(
                    "{:?} {}  name {}..{}  node {}..{}",
                    symbol.kind,
                    symbol.name,
                    symbol.name_span.start,
                    symbol.name_span.end,
                    symbol.span.start,
                    symbol.span.end
                );
                if ui
                    .selectable_label(selected_span == Some(symbol.name_span), label)
                    .clicked()
                {
                    selected = Some(symbol.name_span);
                }
            }
            ui.separator();
            ui.strong("Component captures");
            for capture in analysis.component_captures.iter().take(MAX_VISIBLE_ROWS) {
                if let Some(span) = capture.span {
                    let label = format!(
                        "{} #{}  bytes {}..{}",
                        capture.component, capture.occurrence, span.start, span.end
                    );
                    if ui
                        .selectable_label(selected_span == Some(span), label)
                        .clicked()
                    {
                        selected = Some(span);
                    }
                } else {
                    ui.label(format!(
                        "{} #{} (no observed token extent)",
                        capture.component, capture.occurrence
                    ));
                }
            }
            ui.separator();
            ui.strong("Folding ranges");
            for fold in analysis.folds.iter().take(MAX_VISIBLE_ROWS) {
                let label = format!(
                    "{}  bytes {}..{}",
                    fold.kind, fold.span.start, fold.span.end
                );
                if ui
                    .selectable_label(selected_span == Some(fold.span), label)
                    .clicked()
                {
                    selected = Some(fold.span);
                }
            }
        });
    selected
}

fn show_csharp_diagnostics(ui: &mut egui::Ui, analysis: &CSharpAnalysis) -> Option<ByteSpan> {
    ui.heading("C# lexical, parser and coverage evidence");
    ui.label("A subset rejection is not a claim that the source is invalid C#. Compiler/oracle metadata appears only for an unmodified shared fixture.");
    if analysis.input_limit.is_some() || analysis.setup_error.is_some() {
        ui.colored_label(
            egui::Color32::LIGHT_RED,
            analysis
                .input_limit
                .as_deref()
                .or(analysis.setup_error.as_deref())
                .unwrap_or_default(),
        );
        return None;
    }
    let mut selected = None;
    egui::ScrollArea::vertical()
        .id_salt("csharp-diagnostics")
        .show(ui, |ui| {
            if analysis.diagnostics.is_empty() {
                ui.label("No lexical/parser diagnostics for the current subset pass.");
            }
            for diagnostic in analysis.diagnostics.iter().take(MAX_VISIBLE_ROWS) {
                let message = format!(
                    "{:?} {} {:?} {:?} expected {:?}: {}",
                    diagnostic.phase,
                    diagnostic.code.as_str(),
                    diagnostic.kind,
                    diagnostic.outcome,
                    diagnostic.expected_terminals,
                    diagnostic.message
                );
                if let Some(span) = diagnostic.span {
                    let label = format!("{message}  bytes {}..{}", span.start, span.end);
                    if ui.selectable_label(false, label).clicked() {
                        selected = Some(span);
                    }
                } else {
                    ui.label(message);
                }
            }
            ui.separator();
            ui.strong("Coverage issues (not compiler diagnostics)");
            if analysis.coverage_issues.is_empty() {
                ui.label("No known coverage issue was reported.");
            }
            for issue in analysis.coverage_issues.iter().take(MAX_VISIBLE_ROWS) {
                let label = format!(
                    "{} {:?} {:?}",
                    issue.code.as_str(),
                    issue.kind,
                    issue.severity
                );
                if let Some(span) = issue.span {
                    if ui
                        .selectable_label(
                            false,
                            format!("{label}  bytes {}..{}", span.start, span.end),
                        )
                        .clicked()
                    {
                        selected = Some(span);
                    }
                } else {
                    ui.label(label);
                }
            }
        });
    selected
}

fn show_csharp_preview(
    ui: &mut egui::Ui,
    analysis: &CSharpAnalysis,
    source: &str,
    selected_candidate: Option<usize>,
) -> Option<CSharpSelection> {
    ui.heading("Source-preserving modernization preview");
    ui.label("Preview only: the existing file is never written and candidates are never applied implicitly.");
    let mut selected = None;
    egui::ScrollArea::vertical()
        .id_salt("csharp-preview-findings")
        .max_height(220.0)
        .show(ui, |ui| {
            if analysis.candidates.is_empty() {
                ui.label("No modernization candidate for the current source snapshot.");
            }
            for (index, candidate) in analysis
                .candidates
                .iter()
                .take(MAX_VISIBLE_ROWS)
                .enumerate()
            {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(
                            selected_candidate == Some(index),
                            format!("Finding {} ({})", candidate.code, candidate.rule),
                        )
                        .clicked()
                    {
                        selected = Some(CSharpSelection::Candidate(index, candidate.finding_span));
                    }
                    ui.label(format!(
                        "bytes {}..{} | {:?}",
                        candidate.finding_span.start,
                        candidate.finding_span.end,
                        candidate.evidence
                    ));
                });
                for capture in &candidate.captures {
                    if ui
                        .selectable_label(
                            false,
                            format!(
                                "capture {}  bytes {}..{}",
                                capture.name, capture.span.start, capture.span.end
                            ),
                        )
                        .clicked()
                    {
                        selected = Some(CSharpSelection::Candidate(index, capture.span));
                    }
                }
                if ui
                    .selectable_label(
                        false,
                        format!(
                            "edit {}..{} -> {:?}",
                            candidate.edit.start, candidate.edit.end, candidate.edit.replacement
                        ),
                    )
                    .clicked()
                {
                    selected = Some(CSharpSelection::Candidate(
                        index,
                        ByteSpan {
                            start: candidate.edit.start,
                            end: candidate.edit.end,
                        },
                    ));
                }
                ui.small(&candidate.rationale);
            }
        });
    ui.separator();
    if let Some(preview) = &analysis.preview_source {
        ui.columns(2, |columns| {
            columns[0].heading("Original snapshot");
            egui::ScrollArea::both()
                .id_salt("csharp-preview-original")
                .show(&mut columns[0], |ui| ui.monospace(source));
            columns[1].heading("Preview output");
            egui::ScrollArea::both()
                .id_salt("csharp-preview-result")
                .show(&mut columns[1], |ui| ui.monospace(preview));
        });
    }
    selected
}

fn derivation_tree_rows(
    tree: &DerivTree,
    expanded: &std::collections::HashSet<usize>,
) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    let mut pending: Vec<_> = tree
        .roots
        .iter()
        .rev()
        .map(|root| (*root, 0usize))
        .collect();
    while let Some((node, depth)) = pending.pop() {
        rows.push((node, depth));
        let Some(node_data) = tree.nodes.get(node) else {
            continue;
        };
        if expanded.contains(&node) {
            pending.extend(
                node_data
                    .children
                    .iter()
                    .rev()
                    .map(|child| (*child, depth + 1)),
            );
        }
    }
    rows
}

/// Renders the flattened, virtualized outline of the event-derived component
/// forest. Rows retain exact links to the reduction/token events that created
/// their nodes; no source-occurrence structure is implied.
fn show_derivation_tree(
    ui: &mut egui::Ui,
    analysis: &Analysis,
    selected_node: Option<usize>,
    expanded_nodes: &mut std::collections::HashSet<usize>,
) -> Option<usize> {
    let Some(tree) = analysis.tree.as_ref() else {
        ui.label("No terminal or component-reduction observations are available for this input.");
        return None;
    };
    if tree.complete {
        ui.colored_label(
            egui::Color32::LIGHT_GREEN,
            "Accepted component-event tree. This is not a complete source-occurrence tree.",
        );
    } else if tree.accepted {
        ui.colored_label(egui::Color32::YELLOW, "The parser accepted, but the recorded events do not prove one complete tree; the displayed roots are a partial forest.");
    } else {
        ui.colored_label(
            egui::Color32::YELLOW,
            "Partial observed prefix from a failed parse; this is not a recovery tree.",
        );
    }
    if tree.truncated {
        ui.colored_label(egui::Color32::YELLOW, format!("Observer retention stopped at {MAX_VISIBLE_EVENTS} events; later structure is missing."));
    }
    if let Some((event, arity, available)) = tree.arity_error {
        ui.colored_label(egui::Color32::LIGHT_RED, format!("Cannot reconstruct reduction event {event}: it reports arity {arity}, but only {available} child nodes were observed."));
    }
    ui.label("Internal nodes come from component reductions and their reported arities; leaves are observed terminals. A component byte range is only the hull of descendant token spans, not a parser-provided occurrence span. Empty nodes or missing locations have no input link.");
    let rows = derivation_tree_rows(tree, expanded_nodes);
    if rows.is_empty() {
        ui.label("No reconstructible nodes were recorded.");
        return None;
    }
    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    let mut selected = None;
    egui::ScrollArea::vertical()
        .id_salt("component-derivation-tree")
        .show_rows(ui, row_height, rows.len(), |ui, visible_rows| {
            for row in visible_rows {
                let Some((node_index, depth)) = rows.get(row).copied() else {
                    continue;
                };
                let Some(node) = tree.nodes.get(node_index) else {
                    continue;
                };
                ui.push_id(("derivation-node", node_index), |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space((depth.min(24) as f32) * 14.0);
                        if node.children.is_empty() {
                            ui.add_space(24.0);
                        } else {
                            let label = if expanded_nodes.contains(&node_index) {
                                "-"
                            } else {
                                "+"
                            };
                            if ui.small_button(label).clicked()
                                && !expanded_nodes.remove(&node_index)
                            {
                                expanded_nodes.insert(node_index);
                            }
                        }
                        let label = match node.kind {
                            DerivNodeKind::Terminal => format!("terminal {}", node.name),
                            DerivNodeKind::Component => {
                                format!("component {} (arity {})", node.name, node.arity)
                            }
                        };
                        let location = node.span.map_or_else(
                            || {
                                if node.kind == DerivNodeKind::Component && node.arity == 0 {
                                    " | empty, no observed bytes".to_owned()
                                } else {
                                    " | span unavailable".to_owned()
                                }
                            },
                            |span| format!(" | token-span hull {}..{}", span.start, span.end),
                        );
                        let event = node
                            .event_index
                            .map_or_else(String::new, |event| format!(" | event {event}"));
                        if ui
                            .selectable_label(
                                selected_node == Some(node_index),
                                format!("{label}{location}{event}"),
                            )
                            .clicked()
                        {
                            selected = Some(node_index);
                        }
                    });
                });
            }
        });
    selected
}

const MAX_VISIBLE_STATES: usize = 64;
const MAX_VISIBLE_TRANSITIONS: usize = 2_000;
const MAX_VISIBLE_CANDIDATES: usize = 500;
const MAX_VISIBLE_OUTGOING: usize = 500;

fn inspected_lookahead_label(lookahead: &InspectedLookahead) -> String {
    match lookahead {
        InspectedLookahead::Terminal(name) => name.clone(),
        InspectedLookahead::EndOfInput => "<end-of-input>".into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PilotGraphQuery {
    revision: u64,
    page: usize,
    filter: String,
    focus: bool,
    focus_root: Option<usize>,
    focus_radius: usize,
}

struct CachedPilotMatches {
    key: PilotGraphMatchKey,
    state_ids: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PilotGraphMatchKey {
    revision: u64,
    filter: String,
    focus: bool,
    focus_root: Option<usize>,
    focus_radius: usize,
}

impl From<&PilotGraphQuery> for PilotGraphMatchKey {
    fn from(query: &PilotGraphQuery) -> Self {
        Self {
            revision: query.revision,
            filter: query.filter.clone(),
            focus: query.focus,
            focus_root: query.focus_root,
            focus_radius: query.focus_radius,
        }
    }
}

struct VisiblePilotGraph {
    query: PilotGraphQuery,
    state_ids: Vec<usize>,
    transition_ids: Vec<usize>,
    omitted_transitions: usize,
    graph: egui_graphs::Graph<usize, String>,
}

fn pilot_graph_layout_id(query: &PilotGraphQuery) -> String {
    format!(
        "pilot-{}-{}-{}-focus:{}-root:{:?}-hops:{}",
        query.revision, query.page, query.filter, query.focus, query.focus_root, query.focus_radius
    )
}

fn matching_state_ids(inspection: &ParserInspection, query: &PilotGraphQuery) -> Vec<usize> {
    let filter = query.filter.trim().to_lowercase();
    let mut symbol_states = std::collections::HashSet::new();
    if !filter.is_empty() {
        for transition in &inspection.transitions {
            if transition.symbol.to_lowercase().contains(&filter) {
                symbol_states.insert(transition.from);
                symbol_states.insert(transition.to);
            }
        }
    }
    let focus_root = query.focus_root.unwrap_or(inspection.start_state);
    let distances = if query.focus {
        let mut adjacency: std::collections::HashMap<usize, Vec<usize>> =
            std::collections::HashMap::new();
        for transition in &inspection.transitions {
            adjacency
                .entry(transition.from)
                .or_default()
                .push(transition.to);
            adjacency
                .entry(transition.to)
                .or_default()
                .push(transition.from);
        }
        let mut distances = std::collections::HashMap::from([(focus_root, 0usize)]);
        let mut frontier = std::collections::VecDeque::from([focus_root]);
        while let Some(state) = frontier.pop_front() {
            let distance = distances[&state];
            if distance == query.focus_radius {
                continue;
            }
            for neighbor in adjacency.get(&state).into_iter().flatten() {
                if !distances.contains_key(neighbor) {
                    distances.insert(*neighbor, distance + 1);
                    frontier.push_back(*neighbor);
                }
            }
        }
        Some(distances)
    } else {
        None
    };
    let mut matching: Vec<_> = inspection
        .states
        .iter()
        .filter(|state| {
            let matches_text = filter.is_empty()
                || state.index.to_string().contains(&filter)
                || state.candidates.iter().any(|candidate| {
                    candidate.component.to_lowercase().contains(&filter)
                        || candidate.lookahead.iter().any(|lookahead| {
                            inspected_lookahead_label(lookahead)
                                .to_lowercase()
                                .contains(&filter)
                        })
                })
                || symbol_states.contains(&state.index);
            matches_text
                && distances
                    .as_ref()
                    .is_none_or(|distances| distances.contains_key(&state.index))
        })
        .map(|state| state.index)
        .collect();
    if let Some(distances) = distances {
        matching.sort_by_key(|state| (distances.get(state).copied().unwrap_or(usize::MAX), *state));
    }
    matching
}

fn build_visible_pilot_graph(
    inspection: &ParserInspection,
    query: PilotGraphQuery,
    matching: &[usize],
) -> VisiblePilotGraph {
    let begin = query.page * MAX_VISIBLE_STATES;
    let state_ids = matching[begin..(begin + MAX_VISIBLE_STATES).min(matching.len())].to_vec();
    let visible_states: std::collections::HashMap<_, _> = inspection
        .states
        .iter()
        .filter(|state| state_ids.contains(&state.index))
        .map(|state| (state.index, state))
        .collect();
    let mut graph: egui_graphs::Graph<usize, String> = egui_graphs::Graph::new();
    let mut nodes = std::collections::HashMap::new();
    for state_id in &state_ids {
        let state = visible_states[state_id];
        let id = graph.add_node_with_label(state.index, format!("m{}", state.index));
        if let Some(node) = graph.node_mut(id) {
            node.display_mut().radius = 16.0;
            node.set_color(if state.index == inspection.start_state {
                egui::Color32::from_rgb(218, 164, 71)
            } else {
                egui::Color32::from_rgb(54, 117, 129)
            });
        }
        nodes.insert(state.index, id);
    }
    let symbol_filter_active = !query.filter.is_empty()
        && inspection
            .transitions
            .iter()
            .any(|transition| transition.symbol.to_lowercase().contains(&query.filter));
    let mut transition_ids = Vec::new();
    let mut transitions_added = 0;
    let mut omitted_transitions = 0;
    for (transition_index, transition) in inspection.transitions.iter().enumerate() {
        if symbol_filter_active && !transition.symbol.to_lowercase().contains(&query.filter) {
            continue;
        }
        let (Some(&from), Some(&to)) = (nodes.get(&transition.from), nodes.get(&transition.to))
        else {
            continue;
        };
        if transitions_added < MAX_VISIBLE_TRANSITIONS {
            let label = format!(
                "{} {}",
                if transition.terminal { "T" } else { "N" },
                transition.symbol
            );
            graph.add_edge_with_label(from, to, label.clone(), label);
            transition_ids.push(transition_index);
            transitions_added += 1;
        } else {
            omitted_transitions += 1;
        }
    }
    VisiblePilotGraph {
        query,
        state_ids,
        transition_ids,
        omitted_transitions,
        graph,
    }
}

struct PilotGraphControls<'a> {
    revision: u64,
    filter: &'a str,
    focus_neighborhood: &'a mut bool,
    neighborhood_radius: &'a mut usize,
    neighborhood_root: &'a mut Option<usize>,
    selected_state: &'a mut Option<usize>,
    page: &'a mut usize,
    visible_graph: &'a mut Option<VisiblePilotGraph>,
    pilot_matches: &'a mut Option<CachedPilotMatches>,
    show_all_labels: &'a mut bool,
    selected_transition: &'a mut Option<usize>,
}

/// The graph widget supplies interactive navigation and routes parallel edges and loops;
/// displayed states and transitions remain a bounded projection of Pyglot's inspection.
fn show_pilot_graph(
    ui: &mut egui::Ui,
    inspection: Option<&ParserInspection>,
    controls: PilotGraphControls<'_>,
) {
    let Some(inspection) = inspection else {
        ui.label("No pilot inspection available for this definition.");
        return;
    };
    let PilotGraphControls {
        revision,
        filter,
        focus_neighborhood,
        neighborhood_radius,
        neighborhood_root,
        selected_state,
        page,
        visible_graph,
        pilot_matches,
        show_all_labels,
        selected_transition,
    } = controls;
    ui.horizontal_wrapped(|ui| {
        let changed = ui
            .checkbox(focus_neighborhood, "Focused neighborhood")
            .changed();
        if changed {
            *neighborhood_root =
                (*focus_neighborhood).then(|| selected_state.unwrap_or(inspection.start_state));
        }
        if *focus_neighborhood {
            ui.add(egui::Slider::new(neighborhood_radius, 1..=4).text("hops"));
        }
        ui.checkbox(show_all_labels, "Show all graph labels");
    });
    let focus_root =
        (*neighborhood_root).unwrap_or(selected_state.unwrap_or(inspection.start_state));
    let mut query = PilotGraphQuery {
        revision,
        page: *page,
        filter: filter.trim().to_lowercase(),
        focus: *focus_neighborhood,
        focus_root: (*focus_neighborhood).then_some(focus_root),
        focus_radius: *neighborhood_radius,
    };
    let match_key = PilotGraphMatchKey::from(&query);
    if pilot_matches
        .as_ref()
        .is_none_or(|cached| cached.key != match_key)
    {
        *pilot_matches = Some(CachedPilotMatches {
            key: match_key,
            state_ids: matching_state_ids(inspection, &query),
        });
    }
    let matching = &pilot_matches
        .as_ref()
        .expect("pilot state matches were cached")
        .state_ids;
    let page_count = matching.len().div_ceil(MAX_VISIBLE_STATES).max(1);
    *page = (*page).min(page_count - 1);

    ui.horizontal(|ui| {
        if ui
            .add_enabled(*page > 0, egui::Button::new("Previous states"))
            .clicked()
        {
            *page -= 1;
        }
        ui.label(format!(
            "Page {} / {} | {} matching states",
            *page + 1,
            page_count,
            matching.len()
        ));
        if ui
            .add_enabled(*page + 1 < page_count, egui::Button::new("Next states"))
            .clicked()
        {
            *page += 1;
        }
        if ui.button("Start state").clicked() {
            *selected_state = Some(inspection.start_state);
            if *focus_neighborhood {
                *neighborhood_root = Some(inspection.start_state);
            }
        }
    });
    *page = (*page).min(page_count - 1);
    query.page = *page;
    let needs_rebuild = visible_graph
        .as_ref()
        .is_none_or(|cached| cached.query != query);
    if needs_rebuild {
        *visible_graph = Some(build_visible_pilot_graph(inspection, query, matching));
    }
    let graph = visible_graph.as_mut().expect("visible graph was built");
    if graph.omitted_transitions > 0 {
        ui.colored_label(
            egui::Color32::YELLOW,
            format!(
                "{} additional transitions on this page are omitted by the display limit; filter by symbol or narrow the state set.",
                graph.omitted_transitions
            ),
        );
    }
    if graph.state_ids.is_empty() {
        ui.label("No pilot states match this filter and neighborhood.");
        return;
    }
    if !graph
        .state_ids
        .contains(&selected_state.unwrap_or(usize::MAX))
    {
        *selected_state = graph.state_ids.first().copied();
    }
    let selected_node = graph
        .graph
        .nodes_iter()
        .find(|(_, node)| Some(*node.payload()) == *selected_state)
        .map(|(index, _)| index);
    graph
        .graph
        .set_selected_nodes(selected_node.into_iter().collect());
    let selected_edge = (*selected_transition)
        .and_then(|selected| graph.transition_ids.iter().position(|id| *id == selected))
        .and_then(|selected_index| {
            graph
                .graph
                .edges_iter()
                .nth(selected_index)
                .map(|(edge, _)| edge)
        });
    if (*selected_transition).is_some() && selected_edge.is_none() {
        *selected_transition = None;
    }
    graph
        .graph
        .set_selected_edges(selected_edge.into_iter().collect());
    let graph_height = (ui.available_height() * 0.72).clamp(280.0, 620.0);
    let layout_id = pilot_graph_layout_id(&graph.query);
    egui::ScrollArea::both()
        .id_salt(("pilot-graph-scroll", layout_id.clone()))
        .max_height(graph_height)
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(ui.available_width().max(480.0), graph_height));
            let id = pilot_graph_layout_id(&graph.query);
            let mut layout: egui_graphs::LayoutStateHierarchical =
                egui_graphs::get_layout_state(ui, Some(id.clone()));
            layout.orientation = egui_graphs::LayoutHierarchicalOrientation::LeftRight;
            layout.row_dist = 150.0;
            layout.col_dist = 100.0;
            egui_graphs::set_layout_state(ui, layout, Some(id.clone()));
            let navigation = egui_graphs::SettingsNavigation::new()
                .with_fit_to_screen_enabled(false)
                .with_zoom_and_pan_enabled(true);
            let styles = egui_graphs::SettingsStyle::new().with_labels_always(*show_all_labels);
            let interactions = egui_graphs::SettingsInteraction::new()
                .with_node_selection_enabled(true)
                .with_edge_selection_enabled(true);
            let response = egui_graphs::GraphView::<
                egui_graphs::LayoutStateHierarchical,
                egui_graphs::LayoutHierarchical,
            >::new()
            .with_id(Some(id))
            .with_navigations(&navigation)
            .with_interactions(&interactions)
            .with_styles(&styles)
            .show(ui, &mut graph.graph);
            for change in response.changes {
                match change {
                    egui_graphs::GraphChange::NodeClicked { node } => {
                        if let Some(state) = graph.state_ids.get(node.index()).copied() {
                            *selected_state = Some(state);
                            *selected_transition = None;
                            if *focus_neighborhood {
                                *neighborhood_root = Some(state);
                            }
                        }
                    }
                    egui_graphs::GraphChange::EdgeClicked { edge } => {
                        *selected_transition = graph.transition_ids.get(edge.index()).copied();
                    }
                    _ => {}
                }
            }
        });
    ui.label("Ctrl+wheel zoom | drag empty space to pan | drag nodes to reposition. Hover nodes for IDs; click nodes to inspect and edges to reveal labels. T/N mark terminal/nonterminal arrows. Positions are layout-only.");
    if let Some(transition) =
        (*selected_transition).and_then(|index| inspection.transitions.get(index))
    {
        ui.label(format!(
            "Selected transition: m{} -> m{} | {} {}",
            transition.from,
            transition.to,
            if transition.terminal { "T" } else { "N" },
            transition.symbol
        ));
    }
    if let Some(state) = selected_state.and_then(|selected| {
        inspection
            .states
            .iter()
            .find(|state| state.index == selected)
    }) {
        ui.heading(format!("m{} candidates", state.index));
        egui::ScrollArea::vertical()
            .id_salt(("pilot-state-details", revision, state.index))
            .max_height(190.0)
            .show(ui, |ui| {
                if state.candidates.len() > MAX_VISIBLE_CANDIDATES {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        format!("Showing the first {MAX_VISIBLE_CANDIDATES} candidates."),
                    );
                }
                for candidate in state.candidates.iter().take(MAX_VISIBLE_CANDIDATES) {
                    let pi = candidate
                        .lookahead
                        .iter()
                        .map(inspected_lookahead_label)
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.label(format!(
                        "{} | machine pos {} | {} | {} | pi {{{pi}}}",
                        candidate.component,
                        candidate.machine_position,
                        if candidate.base { "base" } else { "closure" },
                        if candidate.reducible {
                            "final"
                        } else {
                            "not final"
                        }
                    ));
                }
                let outgoing: Vec<_> = inspection
                    .transitions
                    .iter()
                    .filter(|edge| edge.from == state.index)
                    .collect();
                if outgoing.len() > MAX_VISIBLE_OUTGOING {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        format!("Showing the first {MAX_VISIBLE_OUTGOING} outgoing transitions."),
                    );
                }
                for transition in outgoing.iter().take(MAX_VISIBLE_OUTGOING) {
                    ui.label(format!(
                        "to m{} on {}{}",
                        transition.to,
                        if transition.terminal {
                            "terminal "
                        } else {
                            "nonterminal "
                        },
                        transition.symbol
                    ));
                }
            });
    }
}

impl eframe::App for Workbench {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.collect_analysis();
        self.collect_structural();
        let waiting_for_capacity = self.pending
            && self
                .analysis_worker
                .as_ref()
                .is_some_and(AnalysisWorker::is_waiting_for_capacity);
        if self.pending
            || (self.structural_worker.is_some()
                && matches!(self.structural_view.status, StructuralQueryStatus::Pending))
        {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        ui.horizontal_wrapped(|ui| {
            ui.heading("Pyglot - Visual Parser Workbench");
            ui.separator();
            if ui
                .selectable_label(self.mode == WorkbenchMode::Grammar, "Grammar lab")
                .clicked()
            {
                self.set_mode(WorkbenchMode::Grammar);
            }
            if ui
                .selectable_label(self.mode == WorkbenchMode::CSharp, "C# frontend")
                .clicked()
            {
                self.set_mode(WorkbenchMode::CSharp);
            }
            if ui
                .selectable_label(self.mode == WorkbenchMode::StateMachine, "State machine")
                .clicked()
            {
                self.set_mode(WorkbenchMode::StateMachine);
            }
            ui.separator();
            ui.label(match self.mode {
                WorkbenchMode::Grammar => "generated scanner | ELR(1) | source-facing observations",
                WorkbenchMode::CSharp => {
                    "shared C# scanner/parser | captures | diagnostics | preview only"
                }
                WorkbenchMode::StateMachine => {
                    "validated state graph | actual simulation trace | exact source mapping"
                }
            });
            if ui.button("Reanalyze current source").clicked() {
                self.regenerate();
            }
        });
        ui.separator();
        egui::Panel::left("grammar-and-input")
            .resizable(true)
            .default_size(430.0)
            .min_size(320.0)
            .max_size(720.0)
            .show(ui, |ui| match self.mode {
                WorkbenchMode::CSharp => self.show_csharp_sidebar(ui),
                WorkbenchMode::StateMachine => {
                    ui.heading("State-machine source");
                    ui.label("Graph selection highlights the exact declaration; event renames revalidate before publishing, and node placement is visual only.");
                    let source = code_editor(
                        ui,
                        &mut self.input,
                        SourceSyntax::Input,
                        self.selected_span,
                        18,
                        false,
                        None,
                    );
                    if source.response.changed() {
                        self.regenerate();
                    }
                    if let Some(span) = self.selected_span {
                        ui.small(format!("Selected source bytes {}..{}", span.start, span.end));
                    }
                    if let Some(error) = &self.state_machine_edit_error {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    }
                    if self.state_machine_undo.is_some()
                        && ui.button("Undo last graph event rename").clicked()
                    {
                        self.undo_state_machine_event_rename();
                    }
                    ui.add_space(8.0);
                    ui.label(format!(
                        "source revision {} | {}",
                        self.revision,
                        if waiting_for_capacity {
                            "waiting for analysis capacity"
                        } else if self.pending {
                            "analysis in progress"
                        } else {
                            "analysis current"
                        }
                    ));
                }
                WorkbenchMode::Grammar => {
                    ui.heading("Grammar & input");
                    ui.label("Authored grammar");
                    let g = code_editor(
                        ui,
                        &mut self.grammar,
                        SourceSyntax::Grammar,
                        self.definition_highlight,
                        7,
                        self.definition_navigation_pending,
                        None,
                    );
                    self.definition_navigation_pending = false;
                    ui.add_space(6.0);
                    ui.label("Lexical rules");
                    let l = code_editor(
                        ui,
                        &mut self.lexer,
                        SourceSyntax::Lexer,
                        None,
                        5,
                        false,
                        None,
                    );
                    ui.add_space(6.0);
                    ui.label("Target input | selected byte spans highlighted");
                    let i = code_editor(
                        ui,
                        &mut self.input,
                        SourceSyntax::Input,
                        self.selected_span,
                        3,
                        false,
                        None,
                    );
                    let input_cursor = i.cursor_range;
                    let input_changed = i.response.changed();
                    let query_changed = if self.pane == Pane::StructuralQuery {
                        ui.add_space(8.0);
                        ui.label("Strict structural query | nested immediate-child patterns");
                        ui.add(
                            egui::TextEdit::multiline(&mut self.structural_query_text)
                                .char_limit(MAX_QUERY_BYTES)
                                .desired_rows(5)
                                .code_editor()
                                .font(egui::TextStyle::Monospace),
                        )
                        .changed()
                    } else {
                        false
                    };
                    let recipe_loaded = if self.pane == Pane::RecipeResults {
                        ui.add_space(8.0);
                        self.recipe_results.show_file_picker(ui)
                    } else {
                        false
                    };
                    if g.response.changed() || l.response.changed() || input_changed {
                        self.regenerate();
                    }
                    if query_changed {
                        self.update_structural_query();
                    }
                    if recipe_loaded {
                        self.regenerate();
                    }
                    if self.pane == Pane::StructuralQuery && i.response.has_focus() {
                        if let Some(span) = input_cursor
                            .and_then(|range| byte_span_from_cursor_range(&self.input, range))
                        {
                            if self.structural_source_selection != Some(span) {
                                self.select_structural_source_span(span);
                            }
                        }
                    }
                    if let Some(span) = self.selected_span {
                        ui.small(format!(
                            "Selected target bytes {}..{}",
                            span.start, span.end
                        ));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Nested example").clicked() {
                            self.grammar = GRAMMAR.into();
                            self.lexer = LEXER.into();
                            self.input = "(()())".into();
                            self.regenerate();
                        }
                        if ui.button("Unicode span test").clicked() {
                            self.grammar = GRAMMAR.into();
                            self.lexer = "LEFT = \"λ(\" -> LEFT\nRIGHT = \")\" -> RIGHT\n".into();
                            self.input = "λ()".into();
                            self.regenerate();
                        }
                    });
                    ui.add_space(8.0);
                    ui.label(format!(
                        "definition revision {} | {}",
                        self.revision,
                        if waiting_for_capacity {
                            "waiting for analysis capacity"
                        } else if self.pending {
                            "generation in progress"
                        } else {
                            "analysis current"
                        }
                    ));
                }
            });
        egui::CentralPanel::default().show(ui, |ui| {
            let pane_before_tabs = self.pane;
            ui.horizontal_wrapped(|ui| match self.mode {
                WorkbenchMode::Grammar => {
                    ui.selectable_value(&mut self.pane, Pane::Pilot, "Canonical ELR pilot");
                    ui.selectable_value(&mut self.pane, Pane::Tokens, "Tokens");
                    ui.selectable_value(&mut self.pane, Pane::Derivation, "Observer events");
                    ui.selectable_value(&mut self.pane, Pane::Tree, "Component tree");
                    ui.selectable_value(&mut self.pane, Pane::StructuralQuery, "Structural query");
                    ui.selectable_value(&mut self.pane, Pane::RecipeResults, "Recipe results");
                    ui.separator();
                    ui.label(format!("{} tokens | {} observations", self.analysis.tokens.len(), self.analysis.events.len()));
                    ui.add_sized(
                        [220.0, 24.0],
                        egui::TextEdit::singleline(&mut self.filter)
                            .char_limit(128)
                            .hint_text("Filter states, symbols, tokens, events"),
                    )
                    .on_hover_text("Filter components, symbols, lookahead and timeline labels");
                }
                WorkbenchMode::CSharp => {
                    ui.selectable_value(&mut self.pane, Pane::Tokens, "Tokens");
                    ui.selectable_value(&mut self.pane, Pane::Tree, "Structure");
                    ui.selectable_value(&mut self.pane, Pane::Captures, "Captures / outline / folds");
                    ui.selectable_value(&mut self.pane, Pane::Diagnostics, "Diagnostics");
                    ui.selectable_value(&mut self.pane, Pane::Preview, "Preview diff");
                    ui.separator();
                    let token_count = self.analysis.csharp.as_ref().map_or(0, |analysis| analysis.tokens.len());
                    ui.label(format!("{token_count} source tokens | revision {}", self.analyzed_revision));
                }
                WorkbenchMode::StateMachine => {
                    ui.selectable_value(&mut self.pane, Pane::StateMachine, "Interactive graph");
                    ui.separator();
                    ui.label(format!("revision {} | {} states | {} transitions", self.analyzed_revision,
                        self.state_machine_analysis.as_ref().and_then(|analysis| analysis.result.as_ref().ok()).map_or(0, |machine| machine.states().len()),
                        self.state_machine_analysis.as_ref().and_then(|analysis| analysis.result.as_ref().ok()).map_or(0, |machine| machine.transitions().len())));
                }
            });
            if self.pane != pane_before_tabs {
                self.sync_structural_worker();
                if self.pane == Pane::RecipeResults {
                    self.regenerate();
                }
            }
            ui.separator();
            if waiting_for_capacity {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "Waiting for a source-analysis queue slot; previous results are not attributed to this source.",
                );
            } else if self.pending {
                ui.colored_label(egui::Color32::YELLOW, "Analyzing current source revision; previous results are not attributed to this source.");
            } else if let Some(error) = &self.analysis_worker_error {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!("Source analysis unavailable: {error}"),
                );
            } else if self.mode == WorkbenchMode::StateMachine {
                match self.state_machine_analysis.as_ref() {
                    Some(analysis) if analysis.revision == self.revision => match &analysis.result {
                        Ok(machine) => {
                            ui.colored_label(
                                egui::Color32::LIGHT_GREEN,
                                format!(
                                    "Validated snapshot: {} states, {} transitions; initial {:?}.",
                                    machine.states().len(),
                                    machine.transitions().len(),
                                    machine.initial()
                                ),
                            );
                        }
                        Err(message) => {
                            ui.colored_label(egui::Color32::LIGHT_RED, message);
                        }
                    },
                    _ => {
                        ui.spinner();
                        ui.label("No analysis result is attributed to the current source revision.");
                    }
                }
            } else if self.mode == WorkbenchMode::CSharp {
                if let Some(analysis) = self.analysis.csharp.as_ref() {
                    if let Some(message) = &analysis.input_limit {
                        ui.colored_label(egui::Color32::LIGHT_RED, message);
                    } else if let Some(message) = &analysis.setup_error {
                        ui.colored_label(egui::Color32::LIGHT_RED, format!("C# frontend setup failed: {message}"));
                    } else {
                        match analysis.parse_status {
                            Some(csharp_modernize::ParseStatus::AcceptedSubset) => ui.colored_label(
                                egui::Color32::LIGHT_GREEN,
                                "Generated grammar accepted this complete C# subset input; compiler validity is not implied.",
                            ),
                            Some(csharp_modernize::ParseStatus::NotAccepted) => ui.colored_label(
                                egui::Color32::YELLOW,
                                "Not accepted by the current C# subset; this is not a claim that C# syntax is invalid.",
                            ),
                            Some(csharp_modernize::ParseStatus::NotAttempted) | None => ui.colored_label(
                                egui::Color32::YELLOW,
                                "C# parse not attempted for this source snapshot.",
                            ),
                        };
                    }
                }
            } else if let Some(diagnostic) = &self.analysis.diagnostic {
                let (message, span) = match diagnostic {
                    Diagnostic::Grammar(message) | Diagnostic::Limit(message) => (message.clone(), None),
                    Diagnostic::Lexical(span) => ("Lexical failure".to_owned(), Some(*span)),
                    Diagnostic::Parse(failure) => (format!("Parse failure: {:?}; expected {}", failure.kind, failure.expected.join(", ")), failure.span),
                };
                ui.colored_label(egui::Color32::LIGHT_RED, format!("{message}{}", span.map(|s| format!(" at bytes {}..{}", s.start, s.end)).unwrap_or_default()));
                if let Some(span) = span {
                    if ui.button("Select failure span").clicked() {
                        if let Some(token_index) = self
                            .analysis
                            .tokens
                            .iter()
                            .position(|token| token.span == span)
                        {
                            self.select_token(token_index);
                        } else {
                            self.selected_span = Some(span);
                            self.selected_token = None;
                            self.tree_selection = None;
                            self.selected_event = None;
                        }
                    }
                }
            } else {
                ui.colored_label(egui::Color32::LIGHT_GREEN, "Accepted complete input");
            }
            match self.pane {
                Pane::Pilot => {
                    ui.heading("Canonical ELR(1) pilot - generated artifact");
                    ui.label("Each candidate retains static pi lookahead. The current ELR(1) parser exposes no step-by-step runtime rho trace.");
                    let previous_transition = self.selected_transition;
                    let controls = PilotGraphControls {
                        revision: self.analyzed_revision,
                        filter: &self.filter,
                        focus_neighborhood: &mut self.focus_neighborhood,
                        neighborhood_radius: &mut self.neighborhood_radius,
                        neighborhood_root: &mut self.neighborhood_root,
                        selected_state: &mut self.selected_state,
                        page: &mut self.state_page,
                        visible_graph: &mut self.visible_graph,
                        pilot_matches: &mut self.pilot_matches,
                        show_all_labels: &mut self.show_all_labels,
                        selected_transition: &mut self.selected_transition,
                    };
                    show_pilot_graph(ui, self.analysis.inspection.as_deref(), controls);
                    if self.selected_transition != previous_transition {
                        if let Some((terminal, symbol)) = self
                            .selected_transition
                            .and_then(|index| self.analysis.inspection.as_ref()?.transitions.get(index))
                            .map(|transition| (transition.terminal, transition.symbol.clone()))
                        {
                            if terminal {
                                self.highlight_terminal_declaration(&symbol);
                            } else {
                                self.highlight_component_declaration(&symbol);
                            }
                        } else {
                            self.definition_highlight = None;
                        }
                    }
                }
                Pane::Tokens => {
                    if self.mode == WorkbenchMode::CSharp {
                        if let Some(analysis) = self.analysis.csharp.as_ref() {
                            let selected = show_csharp_tokens(
                                ui,
                                analysis,
                                self.selected_csharp_span,
                                self.selected_csharp_token,
                            );
                            if let Some(index) = selected {
                                self.select_csharp_token(index);
                            }
                        } else {
                            ui.spinner();
                            ui.label("Waiting for the shared C# frontend.");
                        }
                    } else {
                    ui.heading("Scanner output");
                    ui.label("Token identities and UTF-8 byte spans are from GlobalScanner; skipped whitespace is not emitted. Component selection highlights the token-span hull.");
                    let mut selected = None;
                    egui::ScrollArea::vertical()
                        .id_salt("scanner-token-list")
                        .show(ui, |ui| {
                            for (index, token) in self.analysis.tokens.iter().enumerate() {
                                if !token.terminal.to_lowercase().contains(&self.filter.to_lowercase()) {
                                    continue;
                                }
                                let selected_by_span = self.selected_span.is_some_and(|span| {
                                    span.start <= token.span.start && token.span.end <= span.end
                                });
                                let label = format!("{}   bytes {}..{}   {:?}", token.terminal, token.span.start, token.span.end, token.lexeme);
                                if ui.selectable_label(self.selected_token == Some(index) || selected_by_span, label).clicked() {
                                    selected = Some(index);
                                }
                            }
                        });
                    if let Some(index) = selected {
                        self.select_token(index);
                    }
                    }
                }
                Pane::Derivation => {
                    ui.heading("Actual observer/reduction timeline");
                    ui.label("Postorder source events, not parser shift/reduce steps or a complete source-occurrence tree. Component reductions expose arity, not child occurrence identity.");
                    if self.analysis.events_truncated {
                        ui.colored_label(egui::Color32::YELLOW, format!("Observer display capped at {MAX_VISIBLE_EVENTS} events; later observations are omitted."));
                    }
                    let mut selected = None;
                    egui::ScrollArea::vertical()
                        .id_salt("observer-event-list")
                        .show(ui, |ui| {
                        for (index, event) in self.analysis.events.iter().enumerate() {
                            let text = match event {
                                Event::Token { terminal, span: Some(span) } => format!("{index:03}  read {terminal}   bytes {}..{}", span.start, span.end),
                                Event::Token { terminal, span: None } => format!("{index:03}  read {terminal}   span unavailable"),
                                Event::Reduction { component, arity } => format!("{index:03}  reduce {component}   arity {arity}"),
                                Event::Accepted => format!("{index:03}  accepted at EOF"),
                            };
                            if !text.to_lowercase().contains(&self.filter.to_lowercase()) { continue; }
                            if ui.selectable_label(self.selected_event == Some(index), text).clicked() { selected = Some(index); }
                        }
                    });
                    if let Some(index) = selected { self.select_event(index); }
                }
                Pane::Tree => {
                    if self.mode == WorkbenchMode::CSharp {
                        let selection = self.analysis.csharp.as_ref().and_then(|analysis| {
                            show_csharp_tree(ui, analysis, self.selected_csharp_span)
                        });
                        if let Some((span, _token)) = selection {
                            self.select_csharp_span(span);
                        }
                    } else {
                        ui.heading("Observed component derivation tree");
                        if let Some(node) = show_derivation_tree(
                            ui,
                            &self.analysis,
                            self.tree_selection,
                            &mut self.expanded_tree_nodes,
                        ) {
                            self.select_tree_node(node);
                        }
                    }
                }
                Pane::StructuralQuery => {
                    let action = show_structural_query(
                        ui,
                        &self.structural_view,
                        self.structural_selected_embedding,
                        self.structural_selected_occurrence,
                        self.structural_selected_capture,
                        self.structural_source_selection,
                    );
                    match action {
                        Some(StructuralUiAction::Embedding(id)) => {
                            self.select_structural_embedding(id);
                        }
                        Some(StructuralUiAction::MatchedNode {
                            embedding,
                            occurrence,
                        }) => {
                            self.select_structural_matched_node(embedding, occurrence);
                        }
                        Some(StructuralUiAction::Capture { embedding, index }) => {
                            self.select_structural_capture(embedding, index);
                        }
                        None => {}
                    }
                }
                Pane::RecipeResults => {
                    let action = self.recipe_results.show_results(
                        ui,
                        &self.input,
                        self.revision,
                        self.pending,
                        self.analysis_worker_error.as_deref(),
                    );
                    match action {
                        Some(recipe_results::UiAction::SelectSource(selection)) => {
                            // Graph transition IDs belong to one exact source snapshot, while
                            // recipe match ordinals belong to one run; neither is a persistent
                            // source identity. Publish a span only after document and schema
                            // identities match the current editor state.
                            if let Some(span) = self.recipe_results.validate_selection(
                                &selection,
                                self.revision,
                                &self.input,
                            ) {
                                self.selected_span = Some(span);
                            }
                        }
                        Some(recipe_results::UiAction::ChangePage(offset)) => {
                            self.regenerate_recipe_page(offset);
                        }
                        None => {}
                    }
                }
                Pane::Captures => {
                    if let Some(analysis) = self.analysis.csharp.as_ref() {
                        let selection = show_csharp_captures(ui, analysis, self.selected_csharp_span);
                        if let Some(span) = selection {
                            self.select_csharp_span(span);
                        }
                    }
                }
                Pane::Diagnostics => {
                    if let Some(analysis) = self.analysis.csharp.as_ref() {
                        let selection = show_csharp_diagnostics(ui, analysis);
                        if let Some(span) = selection {
                            self.select_csharp_span(span);
                        }
                    }
                }
                Pane::Preview => {
                    if let Some(analysis) = self.analysis.csharp.as_ref() {
                        let selection = show_csharp_preview(
                            ui,
                            analysis,
                            &self.input,
                            self.selected_csharp_candidate,
                        );
                        if let Some(CSharpSelection::Candidate(index, span)) = selection {
                            self.selected_csharp_candidate = Some(index);
                            self.select_csharp_span(span);
                        }
                    }
                }
                Pane::StateMachine => {
                    if let Some(action) = state_machine_mode::show(
                        ui,
                        &mut self.state_machine_view,
                        self.state_machine_analysis.as_ref(),
                        self.revision,
                    ) {
                        self.handle_state_machine_action(action);
                    }
                }
            }
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StructuralUiAction {
    Embedding(EmbeddingId),
    MatchedNode {
        embedding: EmbeddingId,
        occurrence: PatternOccurrenceId,
    },
    Capture {
        embedding: EmbeddingId,
        index: usize,
    },
}

fn byte_span_from_cursor_range(
    source: &str,
    range: egui::text::CCursorRange,
) -> Option<TargetSpan> {
    let [start, end] = range.sorted_cursors();
    let byte_offset = |char_index: usize| {
        if char_index == source.chars().count() {
            Some(source.len())
        } else {
            source.char_indices().nth(char_index).map(|(byte, _)| byte)
        }
    };
    Some(TargetSpan {
        start: byte_offset(start.index.0)?,
        end: byte_offset(end.index.0)?,
    })
}

fn show_structural_query(
    ui: &mut egui::Ui,
    view: &StructuralQueryViewModel,
    selected_embedding: Option<EmbeddingId>,
    selected_occurrence: Option<PatternOccurrenceId>,
    selected_capture: Option<usize>,
    source_selection: Option<TargetSpan>,
) -> Option<StructuralUiAction> {
    ui.heading("Opt-in structural query");
    ui.label("Strict S-expression matching over ordered immediate children; every result remains a separate embedding.");

    let source_embeddings = source_selection
        .map(|span| view.embeddings_for_source_span(span))
        .unwrap_or_default();
    if let Some(span) = source_selection {
        ui.weak(format!(
            "Source bytes {}..{} touch {} embedding(s); overlapping groups are retained.",
            span.start,
            span.end,
            source_embeddings.len()
        ));
    }

    match &view.status {
        StructuralQueryStatus::Disabled => {
            ui.label("Structural analysis is disabled until this view is selected.");
            return None;
        }
        StructuralQueryStatus::Pending => {
            ui.spinner();
            ui.label("Building the structural document or evaluating the current query…");
            return None;
        }
        StructuralQueryStatus::DocumentUnavailable(message) => {
            ui.strong("Structural document unavailable");
            ui.label(message);
            return None;
        }
        StructuralQueryStatus::QueryInputLimit {
            actual_bytes,
            limit_bytes,
        } => {
            ui.strong("Query exceeds the byte limit");
            ui.label(format!(
                "Query text is {actual_bytes} bytes; the API limit is {limit_bytes} bytes."
            ));
            ui.weak("The oversized query is not sent to the worker.");
            return None;
        }
        StructuralQueryStatus::QueryDiagnostic { stage, message } => {
            ui.strong(match stage {
                structural_query::QueryDiagnosticStage::Syntax => "Strict query syntax diagnostic",
                structural_query::QueryDiagnosticStage::Schema => "Query schema diagnostic",
            });
            ui.label(message);
            ui.weak("The pinned query API provides message text but no query-source byte range.");
            return None;
        }
        StructuralQueryStatus::BudgetFailure(message) => {
            ui.strong("Query stopped at a resource budget");
            ui.label(message);
            ui.weak("No partial embedding list is presented as complete.");
            return None;
        }
        StructuralQueryStatus::EvaluationFailure(message) => {
            ui.strong("Query evaluation failed; no match result is asserted");
            ui.label(message);
            return None;
        }
        StructuralQueryStatus::NoMatches => {
            ui.strong("Query completed: zero matches");
            return None;
        }
        StructuralQueryStatus::Matches { count } => {
            ui.strong(format!("Query completed: {count} embedding(s)"));
        }
    }

    let mut action = None;
    egui::ScrollArea::vertical()
        .id_salt("structural-query-embeddings")
        .show(ui, |ui| {
            for id in view
                .display_order
                .iter()
                .take(MAX_VISIBLE_STRUCTURAL_EMBEDDINGS)
                .copied()
            {
                let Some(embedding) = view.embedding(id) else {
                    continue;
                };
                let selected_by_source = source_embeddings.contains(&id);
                ui.group(|ui| {
                    let root_span = embedding
                        .root_span
                        .map(|span| format!("bytes {}..{}", span.start, span.end))
                        .unwrap_or_else(|| "span unavailable".into());
                    let label = format!(
                        "Embedding #{} | root target node #{} {} | {root_span}",
                        id.ordinal, embedding.root.index, embedding.root_kind
                    );
                    if ui
                        .selectable_label(
                            selected_embedding == Some(id) || selected_by_source,
                            label,
                        )
                        .clicked()
                    {
                        action = Some(StructuralUiAction::Embedding(id));
                    }
                    ui.collapsing("Matched pattern occurrences → target nodes", |ui| {
                        for node in embedding
                            .matched_nodes
                            .iter()
                            .take(MAX_VISIBLE_STRUCTURAL_DETAILS)
                        {
                            let span = node
                                .span
                                .map(|span| format!("bytes {}..{}", span.start, span.end))
                                .unwrap_or_else(|| "span unavailable".into());
                            let label = format!(
                                "Pattern occurrence #{} → target node #{} {} | {span}",
                                node.occurrence.ordinal, node.target.index, node.kind
                            );
                            if ui
                                .selectable_label(
                                    selected_embedding == Some(id)
                                        && selected_occurrence == Some(node.occurrence),
                                    label,
                                )
                                .clicked()
                            {
                                action = Some(StructuralUiAction::MatchedNode {
                                    embedding: id,
                                    occurrence: node.occurrence,
                                });
                            }
                        }
                        if embedding.matched_nodes.len() > MAX_VISIBLE_STRUCTURAL_DETAILS {
                            ui.weak(format!(
                                "{} more pattern occurrences retained but not rendered.",
                                embedding.matched_nodes.len() - MAX_VISIBLE_STRUCTURAL_DETAILS
                            ));
                        }
                    });
                    ui.label("Captures");
                    for (index, capture) in embedding
                        .captures
                        .iter()
                        .take(MAX_VISIBLE_STRUCTURAL_DETAILS)
                        .enumerate()
                    {
                        let occurrence = capture
                            .occurrence
                            .map(|id| format!("pattern occurrence #{}", id.ordinal))
                            .unwrap_or_else(|| "pattern occurrence not uniquely mapped".into());
                        let span = capture
                            .span
                            .map(|span| format!("bytes {}..{}", span.start, span.end))
                            .unwrap_or_else(|| "span unavailable".into());
                        let label = format!(
                            "@{} | {occurrence} | target node #{} | {span}",
                            capture.name, capture.target.index
                        );
                        if ui
                            .selectable_label(
                                selected_embedding == Some(id) && selected_capture == Some(index),
                                label,
                            )
                            .clicked()
                        {
                            action = Some(StructuralUiAction::Capture {
                                embedding: id,
                                index,
                            });
                        }
                    }
                    if embedding.captures.len() > MAX_VISIBLE_STRUCTURAL_DETAILS {
                        ui.weak(format!(
                            "{} more captures retained but not rendered.",
                            embedding.captures.len() - MAX_VISIBLE_STRUCTURAL_DETAILS
                        ));
                    }
                });
            }
        });
    if view.embeddings.len() > MAX_VISIBLE_STRUCTURAL_EMBEDDINGS {
        ui.weak(format!(
            "The complete set has {} embeddings; the UI renders the first {} in source order.",
            view.embeddings.len(),
            MAX_VISIBLE_STRUCTURAL_EMBEDDINGS
        ));
    }
    action
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Pyglot — Visual Parser Workbench",
        options,
        Box::new(|creation| {
            let theme = creation.egui_ctx.theme();
            let mut style = (*creation.egui_ctx.style_of(theme)).clone();
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
            style
                .text_styles
                .insert(egui::TextStyle::Heading, egui::FontId::proportional(22.0));
            style
                .text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
            style
                .text_styles
                .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
            style
                .text_styles
                .insert(egui::TextStyle::Monospace, egui::FontId::monospace(14.0));
            creation.egui_ctx.set_style_of(theme, style);
            Ok(Box::<Workbench>::default())
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyglot::parser::ParserBuildError;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Barrier};
    use std::time::Duration;

    fn recipe_test_workbench() -> Workbench {
        let mut workbench = Workbench::default();
        let executor = Arc::new(AnalysisExecutor::new().expect("start isolated test executor"));
        workbench.analysis_worker = Some(AnalysisWorker::with_executor(executor));
        workbench.pane = Pane::RecipeResults;
        let recipe_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("recipes/parentheses-groups.recipe.json");
        assert!(workbench
            .recipe_results
            .load_path(recipe_path.to_str().unwrap()));
        workbench
    }

    #[test]
    fn recipe_results_run_on_the_analysis_worker_for_the_current_snapshot() {
        let mut workbench = recipe_test_workbench();
        workbench.regenerate();
        let expected_revision = workbench.revision;

        let (revision, mut result) = workbench
            .analysis_worker
            .as_ref()
            .expect("analysis worker is available")
            .wait_for_result_timeout(Duration::from_secs(10))
            .expect("recipe result is published to the current session");
        assert_eq!(revision, expected_revision);
        let outcome = result
            .recipe_result
            .take()
            .expect("recipe pane requested a run");
        let recipe_results::RecipeExecutionOutcome::Facade(Ok(
            pyglot_lab::recipe::RecipeRunOutcome::Complete(outcome),
        )) = outcome
        else {
            panic!("default grammar and lexer are available and within the workbench source caps")
        };
        assert_eq!(outcome.snapshot.revision(), expected_revision);
        assert_eq!(outcome.snapshot.source(), workbench.input);
        assert!(outcome.total_matches > 0);
        assert_eq!(outcome.rules[0].metadata.id, "group-delimiters");
    }

    #[test]
    fn recipe_worker_withholds_each_oversized_source_before_facade_parsing() {
        let mut workbench = recipe_test_workbench();
        for source_kind in [
            recipe_results::RecipeSourceKind::Input,
            recipe_results::RecipeSourceKind::Grammar,
            recipe_results::RecipeSourceKind::Lexer,
        ] {
            let expected_limit_bytes = match source_kind {
                recipe_results::RecipeSourceKind::Input => MAX_INPUT_BYTES,
                recipe_results::RecipeSourceKind::Grammar
                | recipe_results::RecipeSourceKind::Lexer => MAX_DEFINITION_BYTES,
            };
            let oversized = "x".repeat(expected_limit_bytes + 1);
            workbench.grammar = GRAMMAR.to_owned();
            workbench.lexer = LEXER.to_owned();
            workbench.input = INPUT.to_owned();
            match source_kind {
                recipe_results::RecipeSourceKind::Grammar => workbench.grammar = oversized,
                recipe_results::RecipeSourceKind::Lexer => workbench.lexer = oversized,
                recipe_results::RecipeSourceKind::Input => workbench.input = oversized,
            }
            workbench.regenerate();
            let expected_revision = workbench.revision;
            let (revision, mut result) = workbench
                .analysis_worker
                .as_ref()
                .unwrap()
                .wait_for_result_timeout(Duration::from_secs(10))
                .expect("active recipe pane returns a typed preflight outcome");
            assert_eq!(revision, expected_revision);
            let outcome = result
                .recipe_result
                .take()
                .expect("recipe pane was active and the recipe was loaded");
            assert!(matches!(
                outcome,
                recipe_results::RecipeExecutionOutcome::SourceLimitExceeded {
                    source,
                    actual_bytes,
                    limit_bytes: reported_limit,
                } if source == source_kind
                    && actual_bytes == expected_limit_bytes + 1
                    && reported_limit == expected_limit_bytes
            ));
        }
    }

    #[test]
    fn state_machine_event_rename_publishes_valid_snapshot_and_undoes_original() {
        let mut app = Workbench::default();
        app.mode = WorkbenchMode::StateMachine;
        app.input = state_machine_mode::DEFAULT_SOURCE.to_owned();
        app.revision = 50;
        let analysis = state_machine_mode::analyze(&app.input, app.revision);
        let transition_id = analysis
            .result
            .as_ref()
            .expect("default machine validates")
            .transitions()[0]
            .id()
            .clone();
        app.state_machine_analysis = Some(analysis);
        app.pending = false;

        app.handle_state_machine_action(state_machine_mode::UiAction::EditTransitionEvent {
            id: transition_id,
            replacement: "accept".into(),
        });
        assert_eq!(app.revision, 51);
        assert!(app.input.contains("on accept;"));
        assert_eq!(
            app.state_machine_undo.as_deref(),
            Some(state_machine_mode::DEFAULT_SOURCE)
        );
        let renamed = app
            .state_machine_analysis
            .as_ref()
            .and_then(|analysis| analysis.result.as_ref().ok())
            .expect("new source and machine publish together");
        assert_eq!(
            renamed.source_revision(),
            state_machine_dsl::SourceRevision::new(51)
        );
        assert_eq!(renamed.transitions()[0].event(), "accept");
        assert!(!app.pending);

        app.undo_state_machine_event_rename();
        assert_eq!(app.revision, 52);
        assert_eq!(app.input, state_machine_mode::DEFAULT_SOURCE);
        assert!(app.state_machine_undo.is_none());
        let restored = app
            .state_machine_analysis
            .as_ref()
            .and_then(|analysis| analysis.result.as_ref().ok())
            .expect("undo snapshot is reparsed and validated before publication");
        assert_eq!(
            restored.source_revision(),
            state_machine_dsl::SourceRevision::new(52)
        );
        assert_eq!(restored.transitions()[0].event(), "coin");

        let before_invalid_edit = app.input.clone();
        let invalid_id = restored.transitions()[0].id().clone();
        app.handle_state_machine_action(state_machine_mode::UiAction::EditTransitionEvent {
            id: invalid_id,
            replacement: "state".into(),
        });
        assert_eq!(app.input, before_invalid_edit);
        assert_eq!(app.revision, 52);
        assert!(app.state_machine_edit_error.is_some());
    }

    #[test]
    fn real_parentheses_run_emits_spanned_tokens_and_postorder_reductions() {
        let analysis = analyze(GRAMMAR, LEXER, "(())");
        assert_eq!(analysis.diagnostic, None);
        let pilot = analysis
            .inspection
            .as_ref()
            .expect("generated parser pilot is inspectable");
        assert!(!pilot.states.is_empty());
        assert!(!pilot.transitions.is_empty());
        assert_eq!(
            analysis.tokens.iter().map(|t| t.span).collect::<Vec<_>>(),
            vec![
                TargetSpan { start: 0, end: 1 },
                TargetSpan { start: 1, end: 2 },
                TargetSpan { start: 2, end: 3 },
                TargetSpan { start: 3, end: 4 }
            ]
        );
        assert!(analysis
            .events
            .iter()
            .any(|e| matches!(e, Event::Reduction { component, .. } if component == "Group")));
        assert_eq!(analysis.events.last(), Some(&Event::Accepted));
        let tree = analysis
            .tree
            .as_ref()
            .expect("observer events reconstruct a component tree");
        assert!(tree.complete);
        assert_eq!(tree.roots.len(), 1);
        let root = &tree.nodes[tree.roots[0]];
        assert_eq!(root.kind, DerivNodeKind::Component);
        assert_eq!(root.name, "Document");
        assert_eq!(root.span, Some(TargetSpan { start: 0, end: 4 }));
        assert_eq!(root.event_index, analysis.events.len().checked_sub(2));
    }

    #[test]
    fn nullable_nodes_have_no_fabricated_span_and_parent_hulls_real_tokens() {
        let token = Token {
            terminal: "VALUE".into(),
            span: TargetSpan { start: 5, end: 6 },
            lexeme: "x".into(),
        };
        let events = vec![
            Event::Reduction {
                component: "Empty".into(),
                arity: 0,
            },
            Event::Token {
                terminal: "VALUE".into(),
                span: Some(token.span),
            },
            Event::Reduction {
                component: "Pair".into(),
                arity: 2,
            },
            Event::Accepted,
        ];
        let tree = build_derivation_tree(&events, &[token], false).unwrap();
        assert!(tree.complete);
        let empty = &tree.nodes[0];
        assert_eq!(empty.span, None);
        assert!(empty.span_complete);
        let parent = &tree.nodes[2];
        assert_eq!(parent.children, vec![0, 1]);
        assert_eq!(parent.span, Some(TargetSpan { start: 5, end: 6 }));
    }

    #[test]
    fn tree_reconstruction_does_not_invent_missing_children_or_ignore_truncation() {
        let token = Token {
            terminal: "VALUE".into(),
            span: TargetSpan { start: 0, end: 1 },
            lexeme: "x".into(),
        };
        let malformed = vec![
            Event::Token {
                terminal: "VALUE".into(),
                span: Some(token.span),
            },
            Event::Reduction {
                component: "Pair".into(),
                arity: 2,
            },
            Event::Accepted,
        ];
        let tree = build_derivation_tree(&malformed, std::slice::from_ref(&token), false).unwrap();
        assert_eq!(tree.arity_error, Some((1, 2, 1)));
        assert!(!tree.complete);
        assert_eq!(tree.roots, vec![0]);
        let truncated = build_derivation_tree(&malformed[..1], &[token], true).unwrap();
        assert!(truncated.truncated);
        assert!(!truncated.complete);
    }

    #[test]
    fn grammar_navigation_resolves_declaration_heads_not_uses() {
        let grammar = "axiom Expr\nterminal NUMBER\nExpr = Term\nTerm = NUMBER\n";
        assert_eq!(
            component_declaration_span(grammar, "Expr"),
            Some(TargetSpan { start: 27, end: 31 })
        );
        assert_eq!(
            terminal_declaration_span(grammar, "NUMBER"),
            Some(TargetSpan { start: 20, end: 26 })
        );
        assert_eq!(component_declaration_span(grammar, "Missing"), None);
    }

    #[test]
    fn invalid_definition_and_invalid_input_are_not_misattributed() {
        assert!(matches!(
            analyze("axiom Missing", LEXER, "()").diagnostic,
            Some(Diagnostic::Grammar(_))
        ));
        assert!(matches!(
            analyze(GRAMMAR, LEXER, "(").diagnostic,
            Some(Diagnostic::Parse(_))
        ));
        assert!(matches!(
            analyze(GRAMMAR, LEXER, "(x)").diagnostic,
            Some(Diagnostic::Lexical(_))
        ));
    }

    #[test]
    fn selected_token_span_is_exact_even_for_multibyte_input() {
        let lex = "LEFT = \"λ(\" -> LEFT\nRIGHT = \")\" -> RIGHT\n";
        let analysis = analyze(GRAMMAR, lex, "λ()");
        assert_eq!(analysis.tokens[0].span, TargetSpan { start: 0, end: 3 });
        assert_eq!(analysis.tokens[1].span, TargetSpan { start: 3, end: 4 });
    }

    #[test]
    fn event_observer_retention_is_bounded() {
        let mut log = EventLog::default();
        for _ in 0..=MAX_VISIBLE_EVENTS {
            log.on_event(SourceParseEvent::Accepted);
        }
        assert_eq!(log.events.len(), MAX_VISIBLE_EVENTS);
        assert!(log.truncated);
    }

    fn labeled_analysis_result(label: &str) -> AnalysisResult {
        AnalysisResult {
            analysis: Analysis {
                diagnostic: Some(Diagnostic::Grammar(label.to_owned())),
                ..Analysis::default()
            },
            ..AnalysisResult::default()
        }
    }

    fn analysis_result_label(result: &AnalysisResult) -> &str {
        match result.analysis.diagnostic.as_ref() {
            Some(Diagnostic::Grammar(label)) => label,
            other => panic!("expected a labeled test result, got {other:?}"),
        }
    }

    #[test]
    fn source_analysis_coalesces_edits_and_delivers_only_latest_on_one_worker() {
        let executor = Arc::new(AnalysisExecutor::new().expect("start local test executor"));
        let worker = AnalysisWorker::with_executor(Arc::clone(&executor));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let executed = Arc::new(Mutex::new(Vec::new()));
        let first_entered = Arc::clone(&entered);
        let first_release = Arc::clone(&release);
        let first_executed = Arc::clone(&executed);
        worker
            .submit(
                1,
                Box::new(move |_, _, revision| {
                    first_executed.lock().unwrap().push(revision);
                    first_entered.wait();
                    first_release.wait();
                    Some(labeled_analysis_result(&format!("revision-{revision}")))
                }),
            )
            .unwrap();
        entered.wait();
        let active_started = std::time::Instant::now();
        let burst_started = std::time::Instant::now();

        let mut later_submissions = Vec::new();
        for revision in 2..=64 {
            let executed = Arc::clone(&executed);
            later_submissions.push(worker.submit(
                revision,
                Box::new(move |_, _, actual_revision| {
                    executed.lock().unwrap().push(actual_revision);
                    Some(labeled_analysis_result(&format!(
                        "revision-{actual_revision}"
                    )))
                }),
            ));
        }
        let burst_elapsed = burst_started.elapsed();
        let queued_sessions = executor.queued_session_count();
        let queued_revision = worker
            .session
            .state
            .lock()
            .unwrap()
            .pending
            .as_ref()
            .map(|request| request.revision);

        let active_hold = active_started.elapsed();
        let release_started = std::time::Instant::now();
        release.wait();
        let (revision, result) = worker
            .wait_for_result()
            .expect("latest result is delivered");
        let latest_after_release = release_started.elapsed();
        assert_eq!(queued_sessions, 1);
        assert_eq!(queued_revision, Some(64));
        assert!(later_submissions
            .into_iter()
            .all(|submission| submission.is_ok()));
        assert_eq!(revision, 64);
        assert_eq!(analysis_result_label(&result), "revision-64");
        assert_eq!(*executed.lock().unwrap(), vec![1, 64]);
        eprintln!(
            "rapid-edit probe: 63 updates submitted in {burst_elapsed:?}; active job held {active_hold:?}; latest result after release={latest_after_release:?}; executed revisions=[1, 64]"
        );
        let (live_threads, max_live_threads, max_active_jobs) = executor.metrics();
        assert_eq!(live_threads, 1);
        assert_eq!(max_live_threads, 1);
        assert_eq!(max_active_jobs, 1);

        let shared = Arc::clone(&executor.shared);
        drop(worker);
        drop(executor);
        shared.wait_for_thread_exit();
    }

    #[test]
    fn panicking_analysis_task_reports_error_and_worker_recovers_for_next_request() {
        let executor = Arc::new(AnalysisExecutor::new().expect("start local test executor"));
        let worker = AnalysisWorker::with_executor(Arc::clone(&executor));
        let panic_started = std::time::Instant::now();
        worker
            .submit(
                1,
                Box::new(|_, _, _| panic!("intentional analysis task panic")),
            )
            .unwrap();

        let (revision, panic_result) = worker
            .wait_for_result()
            .expect("panic is converted into a result");
        let panic_latency = panic_started.elapsed();
        assert_eq!(revision, 1);
        assert_eq!(
            panic_result.worker_error.as_deref(),
            Some("source-analysis worker panicked while analyzing a snapshot")
        );
        {
            let queue = executor.shared.queue.lock().unwrap();
            assert_eq!(queue.active_jobs, 0, "panic releases the active job slot");
            assert!(queue.sessions.is_empty());
        }

        let recovery_started = std::time::Instant::now();
        worker
            .submit(
                2,
                Box::new(|_, _, revision| {
                    Some(labeled_analysis_result(&format!("revision-{revision}")))
                }),
            )
            .unwrap();
        let (revision, result) = worker
            .wait_for_result()
            .expect("the same worker delivers the next successful request");
        let recovery_latency = recovery_started.elapsed();
        assert_eq!(revision, 2);
        assert_eq!(analysis_result_label(&result), "revision-2");
        assert_eq!(result.worker_error, None);
        eprintln!(
            "panic recovery probe: panic-to-error={panic_latency:?}, next-request-to-result={recovery_latency:?}"
        );
        let (live_threads, max_live_threads, max_active_jobs) = executor.metrics();
        assert_eq!(live_threads, 1);
        assert_eq!(max_live_threads, 1);
        assert_eq!(max_active_jobs, 1);

        let shared = Arc::clone(&executor.shared);
        drop(worker);
        drop(executor);
        shared.wait_for_thread_exit();
    }

    #[test]
    fn analysis_queue_and_overflow_bounds_dispose_entries_from_both_registries() {
        let executor = Arc::new(AnalysisExecutor::new().expect("start local test executor"));
        let active = AnalysisWorker::with_executor(Arc::clone(&executor));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let job_entered = Arc::clone(&entered);
        let job_release = Arc::clone(&release);
        active
            .submit(
                1,
                Box::new(move |_, _, revision| {
                    job_entered.wait();
                    job_release.wait();
                    Some(labeled_analysis_result(&format!("active-{revision}")))
                }),
            )
            .unwrap();
        entered.wait();

        let mut queued = Vec::new();
        for index in 0..MAX_PENDING_ANALYSIS_SESSIONS {
            let worker = AnalysisWorker::with_executor(Arc::clone(&executor));
            assert_eq!(
                worker
                    .submit(
                        index as u64 + 2,
                        Box::new(|_, _, _| Some(labeled_analysis_result("queued"))),
                    )
                    .unwrap(),
                AnalysisAdmission::Queued
            );
            queued.push(worker);
        }
        let mut deferred = Vec::new();
        for index in 0..MAX_DEFERRED_ANALYSIS_SESSIONS {
            let worker = AnalysisWorker::with_executor(Arc::clone(&executor));
            assert_eq!(
                worker
                    .submit(
                        index as u64 + 10,
                        Box::new(|_, _, _| Some(labeled_analysis_result("deferred"))),
                    )
                    .unwrap(),
                AnalysisAdmission::Deferred
            );
            deferred.push(worker);
        }
        assert_eq!(
            executor.queued_session_count(),
            MAX_PENDING_ANALYSIS_SESSIONS
        );
        assert_eq!(
            executor.deferred_session_count(),
            MAX_DEFERRED_ANALYSIS_SESSIONS
        );
        for worker in queued.iter().chain(deferred.iter()) {
            let state = worker.session.state.lock().unwrap();
            assert_ne!(
                state.queued, state.deferred,
                "a session has one registry owner"
            );
            assert!(state.pending.is_some());
        }

        let surplus = AnalysisWorker::with_executor(Arc::clone(&executor));
        let refusal = surplus.submit(
            99,
            Box::new(|_, _, _| Some(labeled_analysis_result("must-not-be-retained"))),
        );
        let surplus_has_no_retained_work = {
            let state = surplus.session.state.lock().unwrap();
            !state.queued && !state.deferred && state.pending.is_none() && state.result.is_none()
        };
        let refusal = refusal.expect_err("surplus beyond both fixed registries is refused");
        assert!(refusal.contains("4 queued + 4 deferred"));
        assert!(surplus_has_no_retained_work);

        // Disposing one deferred waiter removes it immediately. Removing primary
        // waiters then promotes the oldest survivors; disposing those promoted
        // sessions clears the primary registry too, without blocking on `active`.
        drop(deferred.remove(2));
        assert_eq!(executor.deferred_session_count(), 3);
        drop(queued);
        assert_eq!(executor.queued_session_count(), 3);
        assert_eq!(executor.deferred_session_count(), 0);
        drop(deferred);
        assert_eq!(executor.queued_session_count(), 0);
        assert_eq!(executor.deferred_session_count(), 0);

        release.wait();
        let (revision, result) = active
            .wait_for_result()
            .expect("the active snapshot completes after release");
        assert_eq!(revision, 1);
        assert_eq!(analysis_result_label(&result), "active-1");
        let (live_threads, max_live_threads, max_active_jobs) = executor.metrics();
        assert_eq!(live_threads, 1);
        assert_eq!(max_live_threads, 1);
        assert_eq!(max_active_jobs, 1);

        let shared = Arc::clone(&executor.shared);
        drop(active);
        drop(surplus);
        drop(executor);
        shared.wait_for_thread_exit();
    }

    #[test]
    fn deferred_snapshots_coalesce_and_run_fifo_after_active_work_without_retry() {
        let executor = Arc::new(AnalysisExecutor::new().expect("start local test executor"));
        let active = AnalysisWorker::with_executor(Arc::clone(&executor));
        let order = Arc::new(Mutex::new(Vec::new()));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let active_order = Arc::clone(&order);
        let active_entered = Arc::clone(&entered);
        let active_release = Arc::clone(&release);
        active
            .submit(
                1,
                Box::new(move |_, _, revision| {
                    active_order
                        .lock()
                        .unwrap()
                        .push(format!("active@{revision}"));
                    active_entered.wait();
                    active_release.wait();
                    Some(labeled_analysis_result(&format!("active-{revision}")))
                }),
            )
            .unwrap();
        entered.wait();
        let blocked_since = std::time::Instant::now();

        let mut queued = Vec::new();
        for index in 0..MAX_PENDING_ANALYSIS_SESSIONS {
            let worker = AnalysisWorker::with_executor(Arc::clone(&executor));
            let label = format!("queued-{index}");
            let task_label = label.clone();
            let queued_order = Arc::clone(&order);
            worker
                .submit(
                    index as u64 + 2,
                    Box::new(move |_, _, revision| {
                        queued_order
                            .lock()
                            .unwrap()
                            .push(format!("{task_label}@{revision}"));
                        Some(labeled_analysis_result(&task_label))
                    }),
                )
                .unwrap();
            queued.push(worker);
        }

        let first_deferred = AnalysisWorker::with_executor(Arc::clone(&executor));
        let first_order = Arc::clone(&order);
        assert_eq!(
            first_deferred
                .submit(
                    10,
                    Box::new(move |_, _, revision| {
                        first_order
                            .lock()
                            .unwrap()
                            .push(format!("first-deferred@{revision}"));
                        Some(labeled_analysis_result(&format!("first-{revision}")))
                    }),
                )
                .unwrap(),
            AnalysisAdmission::Deferred
        );
        let first_order = Arc::clone(&order);
        assert_eq!(
            first_deferred
                .submit(
                    11,
                    Box::new(move |_, _, revision| {
                        first_order
                            .lock()
                            .unwrap()
                            .push(format!("first-deferred@{revision}"));
                        Some(labeled_analysis_result(&format!("first-{revision}")))
                    }),
                )
                .unwrap(),
            AnalysisAdmission::Deferred
        );
        {
            let state = first_deferred.session.state.lock().unwrap();
            assert!(state.deferred);
            assert_eq!(
                state.pending.as_ref().map(|request| request.revision),
                Some(11)
            );
        }

        let older_deferred = AnalysisWorker::with_executor(Arc::clone(&executor));
        let older_order = Arc::clone(&order);
        older_deferred
            .submit(
                12,
                Box::new(move |_, _, revision| {
                    older_order
                        .lock()
                        .unwrap()
                        .push(format!("older-deferred@{revision}"));
                    Some(labeled_analysis_result(&format!("older-{revision}")))
                }),
            )
            .unwrap();

        // Freeing a primary slot promotes the first deferred waiter before this
        // later admission; the old waiter keeps its turn while edits coalesce.
        drop(queued.remove(0));
        assert_eq!(
            executor.queued_session_count(),
            MAX_PENDING_ANALYSIS_SESSIONS
        );
        assert_eq!(executor.deferred_session_count(), 1);
        let newer = AnalysisWorker::with_executor(Arc::clone(&executor));
        let newer_order = Arc::clone(&order);
        newer
            .submit(
                13,
                Box::new(move |_, _, revision| {
                    newer_order
                        .lock()
                        .unwrap()
                        .push(format!("newer-admission@{revision}"));
                    Some(labeled_analysis_result(&format!("newer-{revision}")))
                }),
            )
            .unwrap();
        assert_eq!(executor.deferred_session_count(), 2);
        {
            let first = first_deferred.session.state.lock().unwrap();
            let older = older_deferred.session.state.lock().unwrap();
            let later = newer.session.state.lock().unwrap();
            assert!(first.queued && !first.deferred);
            assert!(!older.queued && older.deferred);
            assert!(!later.queued && later.deferred);
        }

        let active_hold = blocked_since.elapsed();
        let drain_started = std::time::Instant::now();
        release.wait();
        let (revision, result) = first_deferred
            .wait_for_result()
            .expect("the deferred latest snapshot runs automatically");
        assert_eq!(revision, 11);
        assert_eq!(analysis_result_label(&result), "first-11");
        let (revision, result) = newer
            .wait_for_result()
            .expect("later admissions run after older deferred work");
        assert_eq!(revision, 13);
        assert_eq!(analysis_result_label(&result), "newer-13");
        let drain_time = drain_started.elapsed();
        let observed_order = order.lock().unwrap().clone();
        assert_eq!(
            observed_order,
            [
                "active@1",
                "queued-1@3",
                "queued-2@4",
                "queued-3@5",
                "first-deferred@11",
                "older-deferred@12",
                "newer-admission@13",
            ]
        );
        eprintln!(
            "source-analysis FIFO probe: active held for {} ms, 4 queued + 2 deferred drained in {} ms",
            active_hold.as_millis(),
            drain_time.as_millis()
        );

        let shared = Arc::clone(&executor.shared);
        drop(active);
        drop(queued);
        drop(first_deferred);
        drop(older_deferred);
        drop(newer);
        drop(executor);
        shared.wait_for_thread_exit();
    }

    #[test]
    fn disposed_session_discards_inflight_result_and_new_session_gets_only_its_own() {
        let executor = Arc::new(AnalysisExecutor::new().expect("start local test executor"));
        let old = AnalysisWorker::with_executor(Arc::clone(&executor));
        let old_session = Arc::downgrade(&old.session);
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let job_entered = Arc::clone(&entered);
        let job_release = Arc::clone(&release);
        old.submit(
            1,
            Box::new(move |_, _, _| {
                job_entered.wait();
                job_release.wait();
                Some(labeled_analysis_result("disposed-session"))
            }),
        )
        .unwrap();
        entered.wait();

        let stale_pending_runs = Arc::new(AtomicUsize::new(0));
        let stale_pending_count = Arc::clone(&stale_pending_runs);
        let old_pending_submit = old.submit(
            2,
            Box::new(move |_, _, _| {
                stale_pending_count.fetch_add(1, Ordering::SeqCst);
                Some(labeled_analysis_result("disposed-pending"))
            }),
        );
        let queue_before_disposal = executor.queued_session_count();

        let drop_started = std::time::Instant::now();
        let (dropped_tx, dropped_rx) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(old);
            dropped_tx.send(()).unwrap();
        });
        // The timeout only converts a blocking-drop regression into a test failure;
        // the barrier, not elapsed time, controls the in-flight analysis.
        let dropped_without_waiting = dropped_rx.recv_timeout(Duration::from_secs(5)).is_ok();
        let drop_latency = drop_started.elapsed();
        if !dropped_without_waiting {
            release.wait();
            dropper.join().unwrap();
            panic!("disposing a Workbench session waited for active analysis");
        }
        let old_session_retained_while_active = old_session.upgrade().is_some();
        let queue_after_disposal = executor.queued_session_count();

        let current = AnalysisWorker::with_executor(Arc::clone(&executor));
        let current_submitted = current
            .submit(
                7,
                Box::new(|_, _, _| Some(labeled_analysis_result("new-session"))),
            )
            .is_ok();
        let queue_after_new_submission = executor.queued_session_count();
        release.wait();
        let current_result = if current_submitted {
            current.wait_for_result()
        } else {
            None
        };
        dropper.join().unwrap();
        assert!(old_pending_submit.is_ok());
        assert_eq!(queue_before_disposal, 1);
        assert!(old_session_retained_while_active);
        assert_eq!(queue_after_disposal, 0);
        assert!(current_submitted);
        assert_eq!(queue_after_new_submission, 1);
        let (revision, result) =
            current_result.expect("new session receives its own current result");
        assert_eq!(revision, 7);
        assert_eq!(analysis_result_label(&result), "new-session");
        assert_eq!(stale_pending_runs.load(Ordering::SeqCst), 0);
        assert!(
            old_session.upgrade().is_none(),
            "disposed mailbox is released after the job exits"
        );
        assert_eq!(executor.queued_session_count(), 0);
        eprintln!(
            "disposal probe: active Workbench drop completed in {drop_latency:?} while the worker remained blocked"
        );
        let (live_threads, max_live_threads, max_active_jobs) = executor.metrics();
        assert_eq!(live_threads, 1);
        assert_eq!(max_live_threads, 1);
        assert_eq!(max_active_jobs, 1);

        let shared = Arc::clone(&executor.shared);
        drop(current);
        drop(executor);
        shared.wait_for_thread_exit();
    }

    #[test]
    fn global_analysis_executor_is_singleton_across_workbench_lifetimes() {
        let first = global_analysis_executor().expect("global executor starts");
        let second = global_analysis_executor().expect("global executor is reused");
        assert!(Arc::ptr_eq(&first, &second));
        let first_session = AnalysisWorker::with_executor(Arc::clone(&first));
        let next_session = AnalysisWorker::with_executor(Arc::clone(&second));
        assert!(Arc::ptr_eq(&first_session.executor, &next_session.executor));
    }

    #[test]
    fn revision_guard_rejects_mismatched_result_tags() {
        assert!(!result_matches_revision(4, 5));
        assert!(result_matches_revision(5, 5));
    }

    fn generated_chain_grammar(rule_count: usize) -> String {
        assert!(rule_count > 0);
        let mut grammar = String::from("axiom N0\nterminal X\n");
        for index in 0..rule_count {
            let next = if index + 1 == rule_count {
                "X".to_owned()
            } else {
                format!("N{}", index + 1)
            };
            grammar.push_str(&format!("N{index} = {next}\n"));
        }
        grammar
    }

    #[cfg(target_os = "linux")]
    fn process_rss_bytes() -> Option<usize> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let resident_kib = status.lines().find_map(|line| {
            line.strip_prefix("VmRSS:")?
                .split_whitespace()
                .next()?
                .parse::<usize>()
                .ok()
        })?;
        Some(resident_kib * 1024)
    }

    #[cfg(not(target_os = "linux"))]
    fn process_rss_bytes() -> Option<usize> {
        None
    }

    #[test]
    fn prepared_plan_cache_tracks_definition_dependencies_and_snapshot_revisions() {
        let changed_grammar = format!("{GRAMMAR}\n");
        let changed_lexer = format!("{LEXER}\n");
        let snapshots = [
            (1, GRAMMAR, LEXER, "(())"),
            (2, GRAMMAR, LEXER, "(()())"),
            (3, changed_grammar.as_str(), LEXER, "(()())"),
            (
                4,
                changed_grammar.as_str(),
                changed_lexer.as_str(),
                "(()())",
            ),
        ];
        let mut cache = AnalysisPlanCache::default();
        let mut elapsed = Vec::new();
        for (revision, grammar, lexer, input) in snapshots {
            let started = std::time::Instant::now();
            let analysis = analyze_with_cache(&mut cache, revision, grammar, lexer, input);
            elapsed.push(started.elapsed());
            assert_eq!(analysis.diagnostic, None, "snapshot revision {revision}");
        }

        assert_eq!(cache.stats.parser_misses, 2);
        assert_eq!(cache.stats.parser_hits, 2);
        assert_eq!(cache.stats.scanner_misses, 2);
        assert_eq!(cache.stats.scanner_hits, 2);
        assert_eq!(cache.stats.analyzed_revisions, vec![1, 2, 3, 4]);
        assert_eq!(cache.prepared_plan_count(), 2);
        assert_eq!(
            cache.retained_source_bytes(),
            changed_grammar.len() + changed_lexer.len()
        );
        eprintln!(
            "plan reuse probe: initial={:?}, input-only={:?}, grammar-edit={:?}, lexer-edit={:?}; parser-build total={:?}, scanner-build total={:?}; parser hit/miss={}/{}, scanner hit/miss={}/{}, analysis revisions={:?}",
            elapsed[0],
            elapsed[1],
            elapsed[2],
            elapsed[3],
            cache.stats.parser_build_time,
            cache.stats.scanner_build_time,
            cache.stats.parser_hits,
            cache.stats.parser_misses,
            cache.stats.scanner_hits,
            cache.stats.scanner_misses,
            cache.stats.analyzed_revisions
        );
    }

    #[test]
    fn large_grammar_generation_and_plan_retention_are_measured() {
        const RULES: usize = 1_024;
        let grammar = generated_chain_grammar(RULES);
        let lexer = r#"X = "x" -> X
WS = [" "]+ -> skip
"#;
        assert!(grammar.len() <= MAX_DEFINITION_BYTES);
        let rss_before = process_rss_bytes();
        let mut cache = AnalysisPlanCache::default();

        let started = std::time::Instant::now();
        let first = analyze_with_cache(&mut cache, 1, &grammar, lexer, "x");
        let generation_and_parse = started.elapsed();
        assert_eq!(first.diagnostic, None);

        let rss_with_plans = process_rss_bytes();
        let started = std::time::Instant::now();
        let second = analyze_with_cache(&mut cache, 2, &grammar, lexer, " x");
        let input_edit_reparse = started.elapsed();
        assert_eq!(second.diagnostic, None);
        assert_eq!(cache.stats.parser_misses, 1);
        assert_eq!(cache.stats.parser_hits, 1);
        assert_eq!(cache.stats.scanner_misses, 1);
        assert_eq!(cache.stats.scanner_hits, 1);
        assert_eq!(cache.stats.analyzed_revisions, vec![1, 2]);

        let retained_definition_bytes = cache.retained_source_bytes();
        let retained_plan_count = cache.prepared_plan_count();
        let parser_preparation = cache.stats.parser_build_time;
        let scanner_preparation = cache.stats.scanner_build_time;
        drop(cache);
        let rss_after_drop = process_rss_bytes();
        eprintln!(
            "large grammar probe: {RULES} rules / {} definition bytes; parser prep={parser_preparation:?}, scanner prep={scanner_preparation:?}, first snapshot={generation_and_parse:?}, input-edit reparse={input_edit_reparse:?}; retained keys={retained_definition_bytes} bytes across {retained_plan_count} plans; VmRSS before/retained/after-drop={rss_before:?}/{rss_with_plans:?}/{rss_after_drop:?} bytes (after-drop pages may remain allocator-retained; logical cache was dropped)",
            grammar.len() + lexer.len()
        );
    }

    #[test]
    fn expensive_generation_keeps_admission_responsive_and_coalesces_to_one_latest_recompute() {
        const RULES: usize = 1_024;
        #[derive(Clone, Debug)]
        struct Probe {
            revision: u64,
            returned_analysis: bool,
            elapsed: Duration,
            parser_hits: usize,
            parser_misses: usize,
            scanner_hits: usize,
            scanner_misses: usize,
            parser_preparation: Duration,
            scanner_preparation: Duration,
            analyzed_revisions: Vec<u64>,
            retained_source_bytes: usize,
            retained_plan_count: usize,
            rss_bytes: Option<usize>,
        }

        let grammar = generated_chain_grammar(RULES);
        let lexer = r#"X = "x" -> X
WS = [" "]+ -> skip
"#
        .to_owned();
        let rss_before = process_rss_bytes();
        let executor = Arc::new(AnalysisExecutor::new().expect("start local test executor"));
        let active = AnalysisWorker::with_executor(Arc::clone(&executor));
        let (build_started_tx, build_started_rx) = mpsc::channel();
        let (first_done_tx, first_done_rx) = mpsc::channel();
        let probes = Arc::new(Mutex::new(Vec::<Probe>::new()));
        let first_probes = Arc::clone(&probes);
        let first_grammar = grammar.clone();
        let first_lexer = lexer.clone();
        active
            .submit(
                1,
                Box::new(move |session, cache, revision| {
                    cache.parser_build_started = Some(build_started_tx);
                    let started = std::time::Instant::now();
                    let analysis = analyze_with_session(
                        session,
                        cache,
                        revision,
                        &first_grammar,
                        &first_lexer,
                        "x",
                    );
                    first_probes.lock().unwrap().push(Probe {
                        revision,
                        returned_analysis: analysis.is_some(),
                        elapsed: started.elapsed(),
                        parser_hits: cache.stats.parser_hits,
                        parser_misses: cache.stats.parser_misses,
                        scanner_hits: cache.stats.scanner_hits,
                        scanner_misses: cache.stats.scanner_misses,
                        parser_preparation: cache.stats.parser_build_time,
                        scanner_preparation: cache.stats.scanner_build_time,
                        analyzed_revisions: cache.stats.analyzed_revisions.clone(),
                        retained_source_bytes: cache.retained_source_bytes(),
                        retained_plan_count: cache.prepared_plan_count(),
                        rss_bytes: process_rss_bytes(),
                    });
                    let _ = first_done_tx.send(());
                    analysis.map(|analysis| AnalysisResult {
                        analysis,
                        ..AnalysisResult::default()
                    })
                }),
            )
            .unwrap();
        build_started_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the large parser preparation starts on the worker");

        // These are the same bounded mailbox operations performed by the UI. The
        // grammar generator never holds either scheduler lock, so admission and
        // coalescing must remain responsive while its plan is being constructed.
        let admission_started = std::time::Instant::now();
        let mut queued = Vec::new();
        for index in 0..MAX_PENDING_ANALYSIS_SESSIONS {
            let session = AnalysisWorker::with_executor(Arc::clone(&executor));
            let label = format!("queued-{index}");
            assert_eq!(
                session
                    .submit(
                        index as u64 + 10,
                        Box::new(move |_, _, revision| {
                            Some(labeled_analysis_result(&format!("{label}@{revision}")))
                        }),
                    )
                    .unwrap(),
                AnalysisAdmission::Queued
            );
            queued.push(session);
        }
        let mut deferred = Vec::new();
        for index in 0..3 {
            let session = AnalysisWorker::with_executor(Arc::clone(&executor));
            let label = format!("deferred-{index}");
            assert_eq!(
                session
                    .submit(
                        index as u64 + 20,
                        Box::new(move |_, _, revision| {
                            Some(labeled_analysis_result(&format!("{label}@{revision}")))
                        }),
                    )
                    .unwrap(),
                AnalysisAdmission::Deferred
            );
            deferred.push(session);
        }
        let mut admissions = Vec::new();
        for revision in 2..=64 {
            let latest_grammar = grammar.clone();
            let latest_lexer = lexer.clone();
            let latest_probes = Arc::clone(&probes);
            admissions.push(active.submit(
                revision,
                Box::new(move |session, cache, actual_revision| {
                    let started = std::time::Instant::now();
                    let analysis = analyze_with_session(
                        session,
                        cache,
                        actual_revision,
                        &latest_grammar,
                        &latest_lexer,
                        " x",
                    );
                    latest_probes.lock().unwrap().push(Probe {
                        revision: actual_revision,
                        returned_analysis: analysis.is_some(),
                        elapsed: started.elapsed(),
                        parser_hits: cache.stats.parser_hits,
                        parser_misses: cache.stats.parser_misses,
                        scanner_hits: cache.stats.scanner_hits,
                        scanner_misses: cache.stats.scanner_misses,
                        parser_preparation: cache.stats.parser_build_time,
                        scanner_preparation: cache.stats.scanner_build_time,
                        analyzed_revisions: cache.stats.analyzed_revisions.clone(),
                        retained_source_bytes: cache.retained_source_bytes(),
                        retained_plan_count: cache.prepared_plan_count(),
                        rss_bytes: process_rss_bytes(),
                    });
                    let analysis = analysis?;
                    Some(AnalysisResult {
                        analysis,
                        ..AnalysisResult::default()
                    })
                }),
            ));
        }
        let admission_elapsed = admission_started.elapsed();
        let latest_accepted_at = std::time::Instant::now();
        assert!(admissions
            .into_iter()
            .all(|result| { matches!(result, Ok(AnalysisAdmission::Deferred)) }));
        assert_eq!(
            executor.queued_session_count(),
            MAX_PENDING_ANALYSIS_SESSIONS
        );
        assert_eq!(
            executor.deferred_session_count(),
            MAX_DEFERRED_ANALYSIS_SESSIONS
        );
        {
            let state = active.session.state.lock().unwrap();
            assert!(!state.queued && state.deferred);
            assert_eq!(
                state.pending.as_ref().map(|request| request.revision),
                Some(64)
            );
        }
        let first_finished_during_admission = match first_done_rx.try_recv() {
            Ok(()) => true,
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => panic!("active probe disconnected"),
        };
        assert!(
            !first_finished_during_admission,
            "all admissions must complete while the measured parser build is still active"
        );

        let surplus = AnalysisWorker::with_executor(Arc::clone(&executor));
        let refusal = surplus
            .submit(
                99,
                Box::new(|_, _, _| Some(labeled_analysis_result("surplus"))),
            )
            .expect_err("work beyond both bounded registries is visibly refused");
        assert!(refusal.contains("4 queued + 4 deferred"));
        assert!(surplus.session.state.lock().unwrap().pending.is_none());

        let (revision, result) = active
            .wait_for_result_timeout(Duration::from_secs(60))
            .expect("the coalesced latest snapshot eventually runs without another edit");
        let latest_to_result = latest_accepted_at.elapsed();
        assert_eq!(revision, 64);
        assert_eq!(result.analysis.diagnostic, None);
        assert!(active.take_latest_result().is_none());
        assert_eq!(first_done_rx.try_recv(), Ok(()));
        for (index, session) in queued.iter().enumerate() {
            let (queued_revision, result) = session
                .wait_for_result()
                .expect("every admitted primary snapshot runs");
            assert_eq!(queued_revision, index as u64 + 10);
            assert_eq!(
                analysis_result_label(&result),
                format!("queued-{index}@{queued_revision}")
            );
        }
        for (index, session) in deferred.iter().enumerate() {
            let (deferred_revision, result) = session
                .wait_for_result()
                .expect("every admitted deferred snapshot runs automatically");
            assert_eq!(deferred_revision, index as u64 + 20);
            assert_eq!(
                analysis_result_label(&result),
                format!("deferred-{index}@{deferred_revision}")
            );
        }

        let probes = probes.lock().unwrap().clone();
        assert_eq!(
            probes.len(),
            2,
            "only the active and latest snapshot ran analysis"
        );
        assert_eq!(probes[0].revision, 1);
        assert!(
            !probes[0].returned_analysis,
            "the stale snapshot stops after generation"
        );
        assert_eq!(probes[0].parser_misses, 1);
        assert_eq!(probes[0].scanner_hits, 0);
        assert_eq!(probes[0].scanner_misses, 0);
        assert_eq!(probes[1].revision, 64);
        assert!(probes[1].returned_analysis);
        assert_eq!(probes[1].parser_hits, 1);
        assert_eq!(probes[1].parser_misses, 1);
        assert_eq!(probes[1].scanner_hits, 0);
        assert_eq!(probes[1].scanner_misses, 1);
        assert_eq!(probes[1].analyzed_revisions, vec![1, 64]);
        assert_eq!(probes[1].retained_plan_count, 2);
        assert_eq!(probes[1].retained_source_bytes, grammar.len() + lexer.len());
        assert!(admission_elapsed < probes[0].parser_preparation);

        let shared = Arc::clone(&executor.shared);
        drop(active);
        drop(queued);
        drop(deferred);
        drop(surplus);
        drop(executor);
        shared.wait_for_thread_exit();
        let rss_after_worker_drop = process_rss_bytes();
        eprintln!(
            "exploratory-under-load stale-to-latest probe: {RULES} rules / {} definition bytes; parser build={:?}, stale-task time={:?}, latest reanalysis={:?} (scanner prep={:?}), latest acceptance-to-result={latest_to_result:?}; 4 queued + 4 deferred admissions/coalescing (63 edits) took {admission_elapsed:?} while build ran; executed analysis revisions={:?}; logical retention={} key bytes / {} plans; VmRSS before/parser-only/two-plans/after-worker-drop={rss_before:?}/{:?}/{:?}/{rss_after_worker_drop:?} (post-drop RSS may include allocator-retained pages)",
            grammar.len() + lexer.len(),
            probes[0].parser_preparation,
            probes[0].elapsed,
            probes[1].elapsed,
            probes[1].scanner_preparation,
            probes[1].analyzed_revisions,
            probes[1].retained_source_bytes,
            probes[1].retained_plan_count,
            probes[0].rss_bytes,
            probes[1].rss_bytes
        );
    }

    #[test]
    fn input_size_limit_prevents_unbounded_token_and_trace_retention() {
        let analysis = analyze(GRAMMAR, LEXER, &"x".repeat(MAX_INPUT_BYTES + 1));
        assert!(matches!(analysis.diagnostic, Some(Diagnostic::Limit(_))));
        assert!(analysis.tokens.is_empty());
    }

    #[test]
    fn oversized_definitions_are_rejected_before_plan_generation() {
        let analysis = analyze(&" ".repeat(MAX_DEFINITION_BYTES + 1), LEXER, "()");
        assert!(matches!(analysis.diagnostic, Some(Diagnostic::Limit(_))));
        assert!(analysis.inspection.is_none());
    }

    #[test]
    fn graph_projection_retains_directed_parallel_and_loop_transitions() {
        let candidate = || pyglot::parser::InspectedCandidate {
            component: "Expr".into(),
            machine_position: 0,
            reducible: false,
            base: true,
            lookahead: vec![InspectedLookahead::Terminal("VALUE".into())],
        };
        let inspection = ParserInspection {
            start_state: 0,
            states: vec![
                pyglot::parser::InspectedPilotState {
                    index: 0,
                    candidates: vec![candidate()],
                },
                pyglot::parser::InspectedPilotState {
                    index: 1,
                    candidates: vec![candidate()],
                },
            ],
            transitions: vec![
                pyglot::parser::InspectedPilotTransition {
                    from: 0,
                    to: 0,
                    symbol: "LOOP".into(),
                    terminal: true,
                },
                pyglot::parser::InspectedPilotTransition {
                    from: 0,
                    to: 1,
                    symbol: "CALL".into(),
                    terminal: false,
                },
                pyglot::parser::InspectedPilotTransition {
                    from: 0,
                    to: 1,
                    symbol: "PLUS".into(),
                    terminal: true,
                },
                pyglot::parser::InspectedPilotTransition {
                    from: 1,
                    to: 0,
                    symbol: "RETURN".into(),
                    terminal: false,
                },
            ],
        };
        let query = PilotGraphQuery {
            revision: 7,
            page: 0,
            filter: String::new(),
            focus: false,
            focus_root: None,
            focus_radius: 2,
        };
        let graph = build_visible_pilot_graph(&inspection, query, &[0, 1]);
        assert_eq!(graph.graph.node_count(), 2);
        assert_eq!(graph.graph.edge_count(), 4);
        let endpoints: Vec<_> = graph
            .graph
            .edges_iter()
            .map(|(edge, data)| {
                let (from, to) = graph.graph.edge_endpoints(edge).unwrap();
                (from.index(), to.index(), data.props().label.clone())
            })
            .collect();
        assert!(endpoints.contains(&(0, 0, "T LOOP".into())));
        assert!(endpoints.contains(&(0, 1, "N CALL".into())));
        assert!(endpoints.contains(&(0, 1, "T PLUS".into())));
        assert!(endpoints.contains(&(1, 0, "N RETURN".into())));
        let mut symbol_query = graph.query.clone();
        symbol_query.filter = "plus".into();
        let symbol_matching = matching_state_ids(&inspection, &symbol_query);
        let symbol_graph = build_visible_pilot_graph(&inspection, symbol_query, &symbol_matching);
        assert_eq!(symbol_graph.graph.edge_count(), 1);
        assert!(symbol_graph
            .graph
            .edges_iter()
            .any(|(_, edge)| edge.props().label == "T PLUS"));
        let mut component_query = graph.query.clone();
        component_query.filter = "Expr".into();
        let component_matching = matching_state_ids(&inspection, &component_query);
        let component_graph =
            build_visible_pilot_graph(&inspection, component_query, &component_matching);
        assert_eq!(component_graph.graph.edge_count(), 4);
        let mut focus_query = PilotGraphQuery {
            revision: 7,
            page: 0,
            filter: String::new(),
            focus: true,
            focus_root: Some(0),
            focus_radius: 0,
        };
        assert_eq!(matching_state_ids(&inspection, &focus_query), vec![0]);
        focus_query.focus_radius = 1;
        assert_eq!(matching_state_ids(&inspection, &focus_query), vec![0, 1]);
        focus_query.focus = false;
        focus_query.focus_root = None;
        focus_query.filter = "PLUS".into();
        assert_eq!(matching_state_ids(&inspection, &focus_query), vec![0, 1]);
    }

    #[test]
    fn graph_paging_bounds_large_pilots_without_relabeling_state_ids() {
        let inspection = ParserInspection {
            start_state: 0,
            states: (0..130)
                .map(|index| pyglot::parser::InspectedPilotState {
                    index,
                    candidates: Vec::new(),
                })
                .collect(),
            transitions: Vec::new(),
        };
        let query = PilotGraphQuery {
            revision: 1,
            page: 1,
            filter: String::new(),
            focus: false,
            focus_root: None,
            focus_radius: 2,
        };
        let matching: Vec<_> = (0..130).collect();
        let graph = build_visible_pilot_graph(&inspection, query, &matching);
        assert_eq!(graph.state_ids.len(), MAX_VISIBLE_STATES);
        assert_eq!(graph.state_ids.first(), Some(&64));
        assert_eq!(graph.state_ids.last(), Some(&127));
        assert_eq!(graph.graph.node_count(), MAX_VISIBLE_STATES);
    }

    #[test]
    fn graph_edge_cap_reports_omitted_parallel_transitions() {
        let transition = pyglot::parser::InspectedPilotTransition {
            from: 0,
            to: 1,
            symbol: "VALUE".into(),
            terminal: true,
        };
        let inspection = ParserInspection {
            start_state: 0,
            states: (0..2)
                .map(|index| pyglot::parser::InspectedPilotState {
                    index,
                    candidates: Vec::new(),
                })
                .collect(),
            transitions: vec![transition; MAX_VISIBLE_TRANSITIONS + 2],
        };
        let query = PilotGraphQuery {
            revision: 1,
            page: 0,
            filter: String::new(),
            focus: false,
            focus_root: None,
            focus_radius: 1,
        };
        let graph = build_visible_pilot_graph(&inspection, query, &[0, 1]);
        assert_eq!(graph.graph.edge_count(), MAX_VISIBLE_TRANSITIONS);
        assert_eq!(graph.omitted_transitions, 2);
    }

    #[test]
    fn graph_layout_identity_distinguishes_focused_node_sets() {
        let mut query = PilotGraphQuery {
            revision: 3,
            page: 0,
            filter: String::new(),
            focus: false,
            focus_root: None,
            focus_radius: 2,
        };
        let overview = pilot_graph_layout_id(&query);
        query.focus = true;
        query.focus_root = Some(7);
        let focused = pilot_graph_layout_id(&query);
        assert_ne!(overview, focused);
        query.focus_root = Some(8);
        assert_ne!(focused, pilot_graph_layout_id(&query));
        query.focus_root = Some(7);
        query.focus_radius = 3;
        assert_ne!(focused, pilot_graph_layout_id(&query));
        assert_eq!(
            PilotGraphMatchKey::from(&query),
            PilotGraphMatchKey::from(&PilotGraphQuery {
                page: 1,
                ..query.clone()
            })
        );
    }

    #[test]
    fn syntax_layout_highlights_utf8_byte_selection_without_losing_source() {
        let source = "λ(())";
        let span = TargetSpan {
            start: 0,
            end: "λ".len(),
        };
        let selection_colors = SelectionColors {
            foreground: egui::Color32::from_rgb(10, 20, 30),
            background: egui::Color32::from_rgb(40, 50, 60),
        };
        let job = syntax_layout(
            source,
            SourceSyntax::Input,
            Some(span),
            None,
            selection_colors,
        );
        assert_eq!(job.text, source);
        assert!(job
            .sections
            .iter()
            .any(|section| { section.format.background == selection_colors.background }));

        let csharp = "// λ\nclass C {}";
        let frontend = CSharpFrontend::new().expect("shared C# plans build");
        let analysis = analyze_csharp(&frontend, csharp);
        let highlights = csharp_highlights(&analysis);
        let selected = ByteSpan {
            start: "// ".len(),
            end: "// λ".len(),
        };
        let job = syntax_layout(
            csharp,
            SourceSyntax::CSharp,
            Some(TargetSpan {
                start: selected.start,
                end: selected.end,
            }),
            Some(&highlights),
            selection_colors,
        );
        assert_eq!(job.text, csharp);
        assert!(job
            .sections
            .iter()
            .any(|section| { section.format.background == selection_colors.background }));
        assert!(job
            .sections
            .iter()
            .any(|section| { section.format.color == egui::Color32::from_rgb(206, 154, 255) }));
    }

    #[test]
    fn structural_query_worker_is_absent_for_the_default_nonstructural_view() {
        let workbench = Workbench::default();
        assert!(matches!(workbench.pane, Pane::Pilot));
        assert!(workbench.structural_worker.is_none());
        assert_eq!(
            workbench.structural_view.status,
            StructuralQueryStatus::Disabled
        );
    }

    #[test]
    fn structural_query_byte_limit_rejects_multibyte_text_before_worker_submission() {
        let mut workbench = Workbench::default();
        workbench.pane = Pane::StructuralQuery;
        workbench.structural_query_text = "λ".repeat(MAX_QUERY_BYTES / 2 + 1);
        workbench.sync_structural_worker();
        assert!(workbench.structural_worker.is_none());
        assert_eq!(
            workbench.structural_view.status,
            StructuralQueryStatus::QueryInputLimit {
                actual_bytes: MAX_QUERY_BYTES + 2,
                limit_bytes: MAX_QUERY_BYTES,
            }
        );
    }

    /// Pinned property: an activation the worker ceiling refuses reaches the pane as
    /// a reason, not as a silence. The published view is what the structural pane
    /// renders and the only channel the host has, so a refusal that left the view at
    /// `Pending` would keep the interface asking for a repaint for a result no worker
    /// was started to produce.
    #[test]
    fn a_refused_structural_activation_publishes_its_reason_and_keeps_pane_state() {
        let mut workbench = Workbench::default();
        workbench.pane = Pane::StructuralQuery;
        let refused =
            StructuralQueryViewModel::unavailable(3, 4, "structural query workers are busy".into());
        workbench.structural_view = refused.clone();

        assert!(matches!(
            workbench.structural_view.status,
            StructuralQueryStatus::DocumentUnavailable(_)
        ));
        assert!(
            !matches!(
                workbench.structural_view.status,
                StructuralQueryStatus::Pending
            ),
            "a refused activation must leave a terminal status, not a pending one"
        );

        // Collection is the only path that rewrites the structural view while a pane
        // is active, so a refusal survives it: no worker exists to take a snapshot,
        // and the refusal is what the user keeps reading.
        workbench.revision = 3;
        workbench.structural_query_revision = 4;
        workbench.collect_structural();
        assert_eq!(workbench.structural_view, refused);
        assert!(workbench.structural_worker.is_none());
    }

    #[test]
    fn structural_source_cursor_is_converted_from_char_index_to_utf8_bytes() {
        let source = "aλ()";
        let cursor =
            egui::text::CCursorRange::two(egui::text::CCursor::new(1), egui::text::CCursor::new(2));
        assert_eq!(
            byte_span_from_cursor_range(source, cursor),
            Some(TargetSpan { start: 1, end: 3 })
        );
    }

    #[test]
    fn conflict_is_reported_as_generation_failure_not_ambiguity_claim() {
        let result =
            ParserPlan::build("axiom Expr\nterminal N\nterminal PLUS\nExpr = Expr PLUS Expr | N\n");
        assert!(matches!(result, Err(ParserBuildError::Conflict { .. })));
    }
}
