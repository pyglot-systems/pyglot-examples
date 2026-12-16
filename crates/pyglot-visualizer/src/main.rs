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
use pyglot::lexer::{GlobalScanner, GlobalScannerPlan};
use pyglot::parser::{
    InspectedLookahead, ParseFailure, ParserInspection, ParserPlan, SourceParseEvent,
    SourceParseObserver,
};
use pyglot::pilot::token::TargetSpan;
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use pyglot::syntax::lexer as lexer_source;
use std::collections::VecDeque;
use std::env;
use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::process::ExitCode;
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
    #[cfg(test)]
    // A unit test can pause after a real plan is cached but before session staleness
    // is checked, then submit a newer revision deterministically.
    parser_build_finished: Option<std::sync::mpsc::Sender<()>>,
    #[cfg(test)]
    parser_build_gate: Option<Arc<std::sync::Barrier>>,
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
        #[cfg(test)]
        if let Some(finished) = self.parser_build_finished.take() {
            let _ = finished.send(());
        }
        #[cfg(test)]
        if let Some(gate) = self.parser_build_gate.take() {
            gate.wait();
        }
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

#[cfg(test)]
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
    _revision: u64,
    grammar: &str,
    lexer: &str,
    input: &str,
    mut is_current: impl FnMut() -> bool,
) -> Option<Analysis> {
    #[cfg(test)]
    cache.record_analysis_revision(_revision);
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

#[cfg(test)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

    /// Record a mode selection: the mode's own pane and, in C# and state-machine
    /// mode, its default source. Returns whether the mode actually changed, and
    /// mints no snapshot — `set_mode` is the transition a caller uses when the mode
    /// switch stands on its own.
    fn select_mode(&mut self, mode: WorkbenchMode) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        self.pane = default_pane(mode);
        match mode {
            WorkbenchMode::Grammar => {
                self.csharp_metadata_matches_source = false;
            }
            WorkbenchMode::CSharp => {
                if let Some(example) = self.csharp_examples.first() {
                    self.input = example.source.clone();
                    self.selected_csharp_example = Some(0);
                    self.csharp_metadata_matches_source = true;
                }
            }
            WorkbenchMode::StateMachine => {
                self.input = state_machine_mode::DEFAULT_SOURCE.to_owned();
                self.state_machine_view = state_machine_mode::ViewState::default();
            }
        }
        true
    }

    /// Apply a mode selection together with the new snapshot the mode's pane and
    /// default source need. The top-bar mode buttons use this transition.
    fn set_mode(&mut self, mode: WorkbenchMode) {
        if self.select_mode(mode) {
            self.regenerate();
        }
    }

    /// Record a pane selection and return whether the pane actually changed, without
    /// running the reactions `set_pane` owns.
    fn select_pane(&mut self, pane: Pane) -> bool {
        if self.pane == pane {
            return false;
        }
        self.pane = pane;
        true
    }

    /// Apply a pane selection: the structural-query worker is pane-scoped, so
    /// entering that view creates it and leaving it requests shutdown without
    /// joining on the calling thread; the recipe pane re-submits its loaded pack
    /// because its results are attributed to a source snapshot. The central-panel
    /// tab bar routes its selection through this transition, and `apply_startup`
    /// records the pane with `select_pane` because it runs this reaction once for
    /// the whole startup rather than once per selection.
    fn set_pane(&mut self, pane: Pane) {
        if !self.select_pane(pane) {
            return;
        }
        self.sync_structural_worker();
        if self.pane == Pane::RecipeResults {
            self.regenerate();
        }
    }

    /// Seed the workbench with the initial state requested on the command line.
    ///
    /// Every field is written through the same selections and edit paths the top bar
    /// uses, so a startup invocation cannot reach a state the interactive workbench
    /// would reject: the mode selection keeps its pane reconciliation and mode-default
    /// source loading, the pane selection keeps the structural-worker activation rule
    /// and the recipe pane's re-submission, and a replaced source goes through the one
    /// transition that advances `revision` and publishes a fresh snapshot to the
    /// analysis worker. Nothing here fabricates an analysis result or clears a
    /// staleness check; `analyzed_revision` stays at its sentinel until the worker
    /// publishes the snapshot these sources actually produced.
    ///
    /// One startup mints one source revision. The mode selection and the recipe-pane
    /// selection each carry a regeneration of their own when they stand alone, so both
    /// are recorded here and every snapshot they would have minted is folded into the
    /// single `regenerate` at the end. A flag combination therefore queues only the
    /// snapshot the caller described: `--mode csharp --input file` analyses `file`
    /// rather than first analysing the corpus example the mode switch loads.
    fn apply_startup(&mut self, startup: &Startup) {
        if let Some(grammar) = &startup.grammar {
            self.grammar = grammar.clone();
        }
        if let Some(lexer) = &startup.lexer {
            self.lexer = lexer.clone();
        }
        // The mode selection is the one the top-bar button makes, so it keeps owning
        // the mode-default pane and, in C# and state-machine mode, its own default
        // source. It therefore runs before the requested input and pane: `--input` has
        // to survive the mode's default source, and `--pane` is validated against the
        // mode the selection actually picked.
        let mode_selected = startup.mode.is_some_and(|mode| self.select_mode(mode));
        if let Some(input) = &startup.input {
            self.input = input.clone();
            // Corpus compiler labels describe the fixture the corpus ships, not a
            // file the caller supplied, so the input no longer carries them. This
            // is the same invalidation the C# input editor applies on its first
            // keystroke; the highlighted fixture index stays, as it does there.
            self.csharp_metadata_matches_source = false;
        }
        if let Some(query) = &startup.query {
            self.structural_query_text = query.clone();
        }
        // A pane the selected mode renders no view for falls back to that mode's
        // default pane, the same fallback the mode buttons already apply, instead
        // of a central panel that matches no `match self.pane` arm.
        let pane_selected = startup
            .pane
            .filter(|pane| mode_accepts_pane(self.mode, *pane))
            .is_some_and(|pane| self.select_pane(pane));
        // The selected mode, a replaced source and the recipe pane's loaded pack each
        // change what the next snapshot analyses, and that snapshot is minted once
        // here. It is the same call a keystroke makes, so the revision advances, the
        // previous result is cleared rather than re-attributed, and the new revision is
        // queued for the worker, which publishes it through the ordinary staleness
        // checks. The snapshot is what publishes the structural view for the pane the
        // startup selected, because this transition syncs the pane-scoped worker.
        let needs_snapshot = mode_selected
            || startup.grammar.is_some()
            || startup.lexer.is_some()
            || startup.input.is_some()
            // The pane is the one the mode kept when `--pane` named a pane that mode
            // does not render, and a Grammar-mode startup cannot open on this pane
            // without a selection, so this is the recipe pane's own re-submission.
            || self.pane == Pane::RecipeResults;
        if needs_snapshot {
            self.regenerate();
        }
        // A pane selection that needed no new snapshot still owes the structural half
        // of its reaction: entering the structural-query view creates its worker and
        // publishes the pending view for the revision the constructor minted.
        if pane_selected && !needs_snapshot {
            self.sync_structural_worker();
        }
        // The structural-query pane renders the only query editor, so no interactive
        // path can submit query work for a pane that has no view to show its result.
        // A `--query` for any other pane is therefore stored but not submitted, and the
        // published view stays `Disabled`, which is what leaving that pane publishes.
        // The limit check belongs to the pane as well: an oversized query is a pane
        // diagnostic only while that pane can show it, exactly as the pane reports a
        // query an editor with no room for its error cannot produce.
        if startup.query.is_some() && self.pane == Pane::StructuralQuery {
            self.update_structural_query();
        }
        // The state selection is last because everything above can undo it: `regenerate`
        // clears the pilot selection with the snapshot it mints, and the mode and pane
        // selections decide whether the pilot pane is drawn at all. Applying it here is what
        // makes the selection `parse_args` judged against the generated pilot survive into
        // the first analysed frame, and what leaves a later edit or mode switch clearing it
        // exactly as those transitions clear an interactive selection. The page travels with
        // it because the pane drops a selection its drawn page does not contain.
        //
        // A startup that ends on any other pane stores nothing. The selection belongs to the
        // pilot pane — no other view reads it — and a stored one would surface the first
        // time the operator opened that pane, which is not what a startup that did not open
        // there asked for.
        if self.mode == WorkbenchMode::Grammar && self.pane == Pane::Pilot {
            if let Some(state) = startup.state {
                self.selected_state = Some(state.index);
                self.state_page = state.page;
            }
        }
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

/// Waiting signal shared by every C# content pane while the analysis worker has
/// not yet published a result for the current revision. Without it a pane with
/// no result renders nothing at all, and a frame captured during the pending
/// startup analysis cannot tell "still analysing" from "analysed and empty";
/// the Tokens pane has always shown this same signal.
fn show_csharp_pending(ui: &mut egui::Ui) {
    ui.spinner();
    ui.label("Waiting for the shared C# frontend.");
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

/// The pages `matching` addresses: the state list's own paging bound, where an empty
/// state set still holds one page so the bound never underflows a `page - 1` clamp.
fn state_page_count(matching: &[usize]) -> usize {
    matching.len().div_ceil(MAX_VISIBLE_STATES).max(1)
}

/// Whether the state list shows `selected` in the slice of `matching` that `page`
/// addresses, and therefore keeps it as the selection.
///
/// `show_pilot_graph` re-applies that rule every frame: a selection the drawn projection
/// does not contain is dropped in favour of the slice's first state, so a selection the
/// slice cannot draw is not a state the pane reports. A startup asks for a state before any
/// projection exists, so it judges the rule against the projection the startup leaves
/// behind, which is always the unfiltered and unfocused one: the full state list in the
/// pilot's own order at the requested page. An empty filter matches every state and the
/// focused-neighbourhood checkbox starts off, and no startup option touches either.
fn startup_shows_state(matching: &[usize], page: usize, selected: usize) -> bool {
    let begin = page.min(state_page_count(matching) - 1) * MAX_VISIBLE_STATES;
    let end = (begin + MAX_VISIBLE_STATES).min(matching.len());
    matching[begin..end].contains(&selected)
}

/// The page of the unfiltered state list whose slice contains the state at `position`.
///
/// The startup projection is the full state list, so a state's position in the pilot's own
/// order is its slot in the list and the slice is one page width wide: the page follows from
/// the slot with no search over the pilot.
fn state_page(position: usize) -> usize {
    position / MAX_VISIBLE_STATES
}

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
            node.display_mut().radius = 22.0;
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
    let page_count = state_page_count(matching);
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
        // The selection follows the drawn slice: a state the page does not contain is not
        // something the pane can report, so it becomes the slice's first state. A startup
        // that names a state has to name the page drawing it for the same reason, which is
        // what `startup_shows_state` judges.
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
    let graph_height = (ui.available_height() * 0.72).clamp(280.0, 900.0);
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
            .default_size(match self.mode {
                WorkbenchMode::Grammar => 430.0,
                WorkbenchMode::CSharp | WorkbenchMode::StateMachine => 640.0,
            })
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
            // The tabs write their selection here rather than into `self.pane`, so the
            // selection reaches the workbench through `set_pane` and its reactions stay
            // defined in that one transition.
            let mut selected_pane = self.pane;
            ui.horizontal_wrapped(|ui| match self.mode {
                WorkbenchMode::Grammar => {
                    ui.selectable_value(&mut selected_pane, Pane::Pilot, "Canonical ELR pilot");
                    ui.selectable_value(&mut selected_pane, Pane::Tokens, "Tokens");
                    ui.selectable_value(&mut selected_pane, Pane::Derivation, "Observer events");
                    ui.selectable_value(&mut selected_pane, Pane::Tree, "Component tree");
                    ui.selectable_value(
                        &mut selected_pane,
                        Pane::StructuralQuery,
                        "Structural query",
                    );
                    ui.selectable_value(&mut selected_pane, Pane::RecipeResults, "Recipe results");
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
                    ui.selectable_value(&mut selected_pane, Pane::Tokens, "Tokens");
                    ui.selectable_value(&mut selected_pane, Pane::Tree, "Structure");
                    ui.selectable_value(
                        &mut selected_pane,
                        Pane::Captures,
                        "Captures / outline / folds",
                    );
                    ui.selectable_value(&mut selected_pane, Pane::Diagnostics, "Diagnostics");
                    ui.selectable_value(&mut selected_pane, Pane::Preview, "Preview diff");
                    ui.separator();
                    let token_count = self.analysis.csharp.as_ref().map_or(0, |analysis| analysis.tokens.len());
                    ui.label(format!("{token_count} source tokens | revision {}", self.analyzed_revision));
                }
                WorkbenchMode::StateMachine => {
                    ui.selectable_value(&mut selected_pane, Pane::StateMachine, "Interactive graph");
                    ui.separator();
                    ui.label(format!("revision {} | {} states | {} transitions", self.analyzed_revision,
                        self.state_machine_analysis.as_ref().and_then(|analysis| analysis.result.as_ref().ok()).map_or(0, |machine| machine.states().len()),
                        self.state_machine_analysis.as_ref().and_then(|analysis| analysis.result.as_ref().ok()).map_or(0, |machine| machine.transitions().len())));
                }
            });
            self.set_pane(selected_pane);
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
                            show_csharp_pending(ui);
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
                        if self.analysis.csharp.is_none() {
                            show_csharp_pending(ui);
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
                    } else {
                        show_csharp_pending(ui);
                    }
                }
                Pane::Diagnostics => {
                    if let Some(analysis) = self.analysis.csharp.as_ref() {
                        let selection = show_csharp_diagnostics(ui, analysis);
                        if let Some(span) = selection {
                            self.select_csharp_span(span);
                        }
                    } else {
                        show_csharp_pending(ui);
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
                    } else {
                        show_csharp_pending(ui);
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
                // Each embedding group opens with child `Ui`s that share the parent's
                // stable id, so a persistent-id widget inside one group would resolve
                // to the same egui `Id` as the identically titled widget in the next
                // group. The "Matched pattern occurrences → target nodes" header is
                // the one such widget per group: without this id scope, two rendered
                // embeddings collide on one Id, egui draws its duplicate-ID warning,
                // and `CollapsingState` shares the two headers' open/closed toggle,
                // so clicking one opens both. `EmbeddingId` is unique per embedding
                // within one query and document revision, so salted this way every
                // rendered header owns its identity, and a re-run that mints new
                // revisions cannot alias an old group's state.
                ui.push_id(("structural-embedding", id), |ui| {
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
                                    selected_embedding == Some(id)
                                        && selected_capture == Some(index),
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

/// Initial inner window size and minimum size of a run that supplied neither
/// `--size` nor `--fullscreen`. They are named so the no-argument guarantee is
/// one reviewable constant pair rather than literals inside the builder call.
const DEFAULT_INNER_SIZE: [f32; 2] = [1280.0, 820.0];
const DEFAULT_MIN_INNER_SIZE: [f32; 2] = [760.0, 520.0];

const USAGE: &str = "Usage: pyglot-visualizer [OPTIONS]

Startup options only seed the workbench's initial state and its initial window.
Analysis semantics, worker admission limits and the built-in default sources are
unchanged, and an option-free run starts exactly as it did before these options
existed.

  --mode grammar|csharp|state-machine
                        initial workbench mode (default: grammar)
  --pane <pane>         initial pane, kebab-case:
                        pilot, tokens, derivation, tree, structural-query,
                        captures, diagnostics, preview, recipe-results,
                        state-machine
  --grammar PATH        authored grammar source to edit and analyse
  --lexer PATH          lexical description source to edit and analyse
  --input PATH          target input to scan and parse
  --query TEXT          structural query text for the structural-query pane,
                        up to the pane's 16384-byte query limit
  --state <N>           pilot state to select in the pilot pane, numbered the way
                        the pane labels them (m<N>), in the pilot the grammar the
                        startup selects generates
  --size WxH            initial inner window size in logical pixels
  --fullscreen          start fullscreen, so a single-window capture is
                        unambiguous on a tiled compositor
  --help                print this usage

Grammar, lexer and input paths are read as UTF-8 and must fit the workbench's
existing 64 KiB source limits, and the query text must fit the structural-query
pane's own 16 KiB limit; an oversized file or query is a startup error, never a
silent truncation. The window never shrinks below its minimum size, so a --size
below 760x520 is raised to it. --grammar, --lexer and --query seed the
grammar-mode editors and the structural-query pane: with --mode csharp or
--mode state-machine they are stored but no widget of that mode renders them,
and a switch back to grammar mode shows them again. A pane that the
selected mode renders no view for falls back to that mode's default pane.
--state names the pilot's own state number, not a position in the pane's state
list, and is checked against the generated pilot only when the startup opens the
pilot pane: a number that pilot does not contain is a startup error naming the
state and the states the definition generates, and outside the pilot pane the
option stores nothing and is not judged; when the loaded definition builds no
pilot there is no range to check it against. In both cases the startup
continues, and one warning on stderr names the option it could not use, so an
ignored --state is never silent; warnings never change the exit status. The
selection survives into the first analysed frame and is cleared by a later
source edit or mode switch, exactly as clicking a state is.
Sources and query text are applied through the same transitions the widgets use,
so the workbench analyses them as a new revision and reports diagnostics in its
panes rather than on the terminal. Each option is accepted once, and the whole
invocation is checked before any file is read.
";

/// Mode names accepted by `--mode`, in the order the top bar presents them.
const MODES: [(&str, WorkbenchMode); 3] = [
    ("grammar", WorkbenchMode::Grammar),
    ("csharp", WorkbenchMode::CSharp),
    ("state-machine", WorkbenchMode::StateMachine),
];

/// Pane names accepted by `--pane`, kebab-case spellings of the real `Pane`
/// variants, in the order the central-panel tab bar offers them per mode.
const PANES: [(&str, Pane); 10] = [
    ("pilot", Pane::Pilot),
    ("tokens", Pane::Tokens),
    ("derivation", Pane::Derivation),
    ("tree", Pane::Tree),
    ("structural-query", Pane::StructuralQuery),
    ("captures", Pane::Captures),
    ("diagnostics", Pane::Diagnostics),
    ("preview", Pane::Preview),
    ("recipe-results", Pane::RecipeResults),
    ("state-machine", Pane::StateMachine),
];

/// Panes each mode actually renders. The tab bar offers exactly these, so a pane
/// outside the selected mode's set has no view to draw.
fn mode_accepts_pane(mode: WorkbenchMode, pane: Pane) -> bool {
    match mode {
        WorkbenchMode::Grammar => matches!(
            pane,
            Pane::Pilot
                | Pane::Tokens
                | Pane::Derivation
                | Pane::Tree
                | Pane::StructuralQuery
                | Pane::RecipeResults
        ),
        WorkbenchMode::CSharp => matches!(
            pane,
            Pane::Tokens | Pane::Tree | Pane::Captures | Pane::Diagnostics | Pane::Preview
        ),
        WorkbenchMode::StateMachine => pane == Pane::StateMachine,
    }
}

/// The pane a mode opens on, which is the pane its mode button selects together with the
/// mode and the pane a `--pane` the mode does not render falls back to. The startup's
/// `--state` gate asks for it because it decides whether the pilot pane is what the
/// startup ends on, and a second spelling of this choice could disagree with
/// `select_mode` about that.
fn default_pane(mode: WorkbenchMode) -> Pane {
    match mode {
        WorkbenchMode::Grammar => Pane::Pilot,
        WorkbenchMode::CSharp => Pane::Tokens,
        WorkbenchMode::StateMachine => Pane::StateMachine,
    }
}

/// The `--pane` spelling of a pane, from the same table `--pane` accepts, so a startup
/// warning names the pane the caller could have written and never a debug rendering.
fn pane_name(pane: Pane) -> &'static str {
    PANES
        .iter()
        .find(|(_, candidate)| *candidate == pane)
        .map(|(name, _)| *name)
        .unwrap_or("???")
}

/// One pilot state the `--state` option asked the pilot pane to select.
///
/// The number is the pilot's own state coordinate: `InspectedPilotState::index`, the `m<N>`
/// the pane labels, which is what the "Start state" button and a node click store in
/// `Workbench::selected_state`. It is deliberately not a position in the state list or in a
/// page: the list is a projection the operator can filter, page and narrow, so a position
/// would name a different state as soon as the pane's filter changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StartupState {
    index: usize,
    /// The page of the state list whose slice contains `index`. The first parse phase only
    /// has the number the caller typed, so `Startup::resolve_state` derives the page from
    /// the generated pilot; `parse_args` is what runs it, and nothing else builds a
    /// `StartupState`. The page travels with the state because the pane drops a selection
    /// its drawn slice does not contain.
    page: usize,
}

/// Initial workbench state and window requested on the command line.
///
/// A `None` field means "leave the built-in default alone", which is what keeps a
/// no-argument run on the compiled-in `GRAMMAR`/`LEXER`/`INPUT` constants and on
/// the pre-existing viewport. The query text has no compiled-in startup default:
/// `Workbench::default` owns the only default query, so `--query` never invents
/// one when it is absent.
#[derive(Default)]
struct Startup {
    mode: Option<WorkbenchMode>,
    pane: Option<Pane>,
    grammar: Option<String>,
    lexer: Option<String>,
    input: Option<String>,
    query: Option<String>,
    state: Option<StartupState>,
    inner_size: Option<[f32; 2]>,
    fullscreen: bool,
    /// One line per named option this invocation cannot use, which `main` reports on
    /// stderr as warnings. Today only `--state` produces one: it stores nothing when
    /// the startup ends on a pane that draws no pilot, and a stored-nowhere selection
    /// would otherwise be invisible to a caller whose whole point was the selection.
    /// The run stays valid, so a warning never changes the exit status.
    warnings: Vec<String>,
}

/// One option's accepted value as `parse_args` validates it, before it is stored into
/// the `Startup` field that option belongs to. A source value carries the path as the
/// caller spelled it, because reading the file is a later phase.
enum StartupValue {
    Mode(WorkbenchMode),
    Pane(Pane),
    Grammar(String),
    Lexer(String),
    Input(String),
    Query(String),
    State(usize),
    Size([f32; 2]),
}

impl Startup {
    /// Initial viewport: the inner size `--size` asked for, or the pre-existing
    /// 1280x820, together with the pre-existing 760x520 minimum and the `--fullscreen`
    /// flag. Nothing here clamps a small size upward: the minimum belongs to the
    /// windowing layer, and it is what the frame cannot shrink below, so a requested
    /// size only comes back unchanged if it is at least 760x520.
    fn viewport(&self) -> egui::ViewportBuilder {
        let viewport = egui::ViewportBuilder::default()
            .with_inner_size(self.inner_size.unwrap_or(DEFAULT_INNER_SIZE))
            .with_min_inner_size(DEFAULT_MIN_INNER_SIZE);
        if self.fullscreen {
            viewport.with_fullscreen(true)
        } else {
            viewport
        }
    }

    /// Store one accepted value in the field of the option it came from.
    ///
    /// Every value option stores through `set_once`, so the repeated-option contract is
    /// enforced by the store itself and by nothing that has to touch the filesystem or
    /// re-derive which fields are which. `--fullscreen` carries no value, so its own
    /// check stays with the flag in `parse_args`.
    fn set(&mut self, option: &str, value: StartupValue) -> Result<(), String> {
        match value {
            StartupValue::Mode(mode) => set_once(&mut self.mode, mode, option),
            StartupValue::Pane(pane) => set_once(&mut self.pane, pane, option),
            StartupValue::Grammar(path) => set_once(&mut self.grammar, path, option),
            StartupValue::Lexer(path) => set_once(&mut self.lexer, path, option),
            StartupValue::Input(path) => set_once(&mut self.input, path, option),
            StartupValue::Query(query) => set_once(&mut self.query, query, option),
            // The page is a placeholder here: only the second phase has the pilot that
            // decides which page draws this state, and `Startup::resolve_state` replaces the
            // value it stored with the pair the pilot supports.
            StartupValue::State(index) => {
                set_once(&mut self.state, StartupState { index, page: 0 }, option)
            }
            StartupValue::Size(size) => set_once(&mut self.inner_size, size, option),
        }
    }

    /// Validate one occurrence of `option` and store the value it names, without
    /// reading any file. This is the phase that decides whether the whole invocation
    /// is well formed, so a repeated option is refused even when an earlier
    /// occurrence named a path the filesystem would have rejected first.
    ///
    /// An occurrence's value is decoded before it is stored, so one that is both a
    /// repeat and malformed reports the malformed value it carried. The ordering
    /// promise the two parse phases carry is that no file is opened before the whole
    /// list has been walked, not that a repeat outranks every other kind of problem.
    fn accept(&mut self, option: &str, value: &str) -> Result<(), String> {
        let value = match option {
            "--mode" => StartupValue::Mode(
                MODES
                    .iter()
                    .find(|(name, _)| *name == value)
                    .map(|(_, mode)| *mode)
                    .ok_or_else(|| {
                        let names = MODES.map(|(name, _)| name).join(" | ");
                        format!("--mode must be one of {names}")
                    })?,
            ),
            "--pane" => StartupValue::Pane(
                PANES
                    .iter()
                    .find(|(name, _)| *name == value)
                    .map(|(_, pane)| *pane)
                    .ok_or_else(|| {
                        let names = PANES.map(|(name, _)| name).join(" | ");
                        format!("--pane must be one of {names}")
                    })?,
            ),
            "--grammar" => StartupValue::Grammar(value.to_owned()),
            "--lexer" => StartupValue::Lexer(value.to_owned()),
            "--input" => StartupValue::Input(value.to_owned()),
            // The number is decoded here and judged against the pilot in the second phase,
            // which is the first point the definition it is judged against is in hand: a
            // `--grammar` named after `--state` still decides which states exist.
            "--state" => StartupValue::State(parse_state_index(value)?),
            "--query" => {
                // The structural-query pane owns this limit: its editor caps the text it
                // will hold, and the two paths that publish the pane's view report a
                // longer text as a pane diagnostic — all of them only while that pane is
                // selected. A startup is not inside the pane, so a longer query would be
                // stored with no editor holding it and no view reporting it, which the
                // never-silently-truncated startup contract forbids. The pane's own byte
                // diagnostic stays reachable for text its editor can hold but its query
                // budget cannot cover.
                if value.len() > MAX_QUERY_BYTES {
                    return Err(format!(
                        "--query is {} bytes and exceeds the {MAX_QUERY_BYTES}-byte structural-query limit",
                        value.len()
                    ));
                }
                StartupValue::Query(value.to_owned())
            }
            // `--size` is the only value option whose value this function decodes
            // rather than stores as the caller spelled it.
            "--size" => StartupValue::Size(parse_size(value)?),
            // `parse_args` routes only the options above here, so an option without a
            // value form is a programming slip, not something the caller can supply.
            _ => unreachable!("every option parse_args routes here has a value form"),
        };
        self.set(option, value)
    }
    /// Judge the recorded `--state` against the pilot the stored definition generates, and
    /// replace it with the state and the state-list page that draws it.
    ///
    /// Only a startup that ends on the pilot pane is judged. Outside that pane the option
    /// changes nothing at all: `mode_accepts_pane` admits the pilot pane to Grammar mode
    /// alone, and `Workbench::selected_state` is read by no other view. Such an option is no
    /// longer silent — it reports a warning naming why it stores nothing — but it still does
    /// not fail a startup that asked for something it can do. The pane worked out here is the
    /// one `apply_startup` ends on — `--pane` when the selected mode renders it, that mode's
    /// own pane otherwise — because a `--pane` Grammar mode does not render falls back to
    /// the pilot pane, which is drawn.
    ///
    /// The state set is a function of the grammar alone, so only the parser stage is
    /// prepared, and through the same `AnalysisPlanCache::prepare_parser` the analysis worker
    /// prepares it with: the range reported here and the states the pane draws later come
    /// from one authority. This is the only startup step that runs the generator on the main
    /// thread, and only an invocation that named `--state` pays for it — a few milliseconds
    /// of generator work for the JSON grammar, measured.
    ///
    /// A definition that builds no pilot leaves the state unapplied rather than failing the
    /// startup, with a warning: there is no range to name for a pilot that does not exist,
    /// and the definition's diagnostic belongs to the panes, as every other source
    /// problem's does.
    fn resolve_state(&mut self) -> Result<(), String> {
        let index = match self.state {
            Some(state) => state.index,
            None => return Ok(()),
        };
        let mode = self.mode.unwrap_or_default();
        let pane = self
            .pane
            .filter(|pane| mode_accepts_pane(mode, *pane))
            .unwrap_or_else(|| default_pane(mode));
        // Whatever the outcome, the number the first phase stored is replaced here: a state
        // the pilot pane will not draw is dropped rather than left for `apply_startup` to
        // filter, so the startup record says on its own what the option ends up doing.
        if pane != Pane::Pilot {
            self.state = None;
            self.warnings.push(format!(
                "--state {index} was ignored: a startup that opens the {} pane selects no pilot state",
                pane_name(pane)
            ));
            return Ok(());
        }
        let mut cache = AnalysisPlanCache::default();
        let grammar = self.grammar.as_deref().unwrap_or(GRAMMAR);
        if cache.prepare_parser(grammar).is_err() || cache.parser_inspection().is_none() {
            // A failed prepare and a prepare that yields no pilot are one case here: the
            // option has no pilot to be judged against, and the grammar's own diagnostic
            // is published to the panes by the ordinary worker path, not duplicated here.
            self.state = None;
            self.warnings.push(format!(
                "--state {index} was not applied: the grammar this startup loads builds no pilot"
            ));
            return Ok(());
        }
        let inspection = cache
            .parser_inspection()
            .expect("the check above prepared a parser inspection");
        let matching: Vec<usize> = inspection.states.iter().map(|state| state.index).collect();
        let (Some(&first), Some(&last)) = (matching.first(), matching.last()) else {
            self.state = None;
            self.warnings.push(format!(
                "--state {index} was not applied: the grammar this startup loads builds no pilot"
            ));
            return Ok(());
        };
        let Some(position) = matching.iter().position(|state| *state == index) else {
            return Err(format!(
                "--state {index} is not a pilot state; the states this definition generates are m{first} to m{last}"
            ));
        };
        let page = state_page(position);
        // The pane's own visibility rule, applied to the page about to be handed to it. The
        // rule and this page are one arithmetic today, so the guard only fires if the two
        // stop agreeing; reporting then is what keeps the option from quietly selecting a
        // different state than the caller named.
        if !startup_shows_state(&matching, page, index) {
            return Err(format!(
                "--state {index} is a pilot state the state list cannot show at page {}; the list shows {MAX_VISIBLE_STATES} states per page",
                page + 1
            ));
        }
        self.state = Some(StartupState { index, page });
        Ok(())
    }
}

/// Parse the startup options. `Ok(None)` means the caller asked for usage text,
/// which the binary prints and exits 0 on; `Err` is the one-line message the
/// binary prints on stderr with a nonzero exit.
///
/// `--help` is recognised where a flag may appear, so a query or path that happens
/// to be spelled `--help` is still taken as that flag's value.
///
/// Parsing runs in two phases. The first walk takes every value in order, decodes
/// it and records it, so the whole invocation is known to be well formed — an
/// unknown flag, a missing value, a repeated option, an oversized query — before
/// anything touches the filesystem. The second phase is everything that can only be
/// judged once a value is stored: it reads the option files, and it judges `--state`
/// against the pilot the stored definition generates, so a `--grammar` named after the
/// `--state` still decides the range. The files are read here rather than inside the app
/// so a missing, unreadable or non-UTF-8 path is reported as a startup failure naming the
/// path and the operating-system error; the GUI never panics or silently falls back to a
/// default source because a path was wrong. Doing both as a second phase is what keeps the
/// repeated-option contract the first: `--grammar present --grammar missing` reports the
/// repeated option rather than whichever of the two paths the filesystem refused first.
fn parse_args(arguments: &[String]) -> Result<Option<Startup>, String> {
    if arguments.is_empty() {
        return Ok(Some(Startup::default()));
    }
    let mut startup = Startup::default();
    // The path options in the order the caller spelled them, so a second phase that
    // opens them reports the first argument's problem first.
    let mut path_options: Vec<&str> = Vec::new();
    let mut index = 0;
    while index < arguments.len() {
        let option = arguments[index].as_str();
        // Every option but `--help` and `--fullscreen` takes its value by position,
        // so an unknown flag falls to the catch-all arms below rather than first
        // demanding a value it never had.
        let value = || value_at(arguments, index, option);
        match option {
            "--help" => return Ok(None),
            "--fullscreen" => {
                if startup.fullscreen {
                    return Err("--fullscreen may be specified once".to_owned());
                }
                startup.fullscreen = true;
            }
            "--mode" | "--pane" | "--grammar" | "--lexer" | "--input" | "--query" | "--state"
            | "--size" => {
                startup.accept(option, value()?)?;
                // A source value was stored as the path the caller spelled; the second
                // phase turns it into the file's contents.
                if matches!(option, "--grammar" | "--lexer" | "--input") {
                    path_options.push(option);
                }
            }
            _ if option.starts_with("--") => return Err(format!("unknown option {option:?}")),
            _ => return Err(format!("unexpected argument {option:?}")),
        }
        // `--fullscreen` is the one flag with no value to step over.
        index += usize::from(option != "--fullscreen") + 1;
    }
    for option in path_options {
        // The slot holds the path the first phase recorded, and that store is what
        // already refused a repeated option. Taking the path out leaves the slot empty,
        // so the file's contents are recorded through the same once-only store instead
        // of silently replacing a value the first phase had accepted.
        let path = match option {
            "--grammar" => startup.grammar.take(),
            "--lexer" => startup.lexer.take(),
            _ => startup.input.take(),
        }
        .expect("the first phase recorded a path for every option it listed");
        // The same cap the workbench applies to its input buffer covers the C# mode
        // limit, because both are `MAX_CSHARP_INPUT_BYTES`.
        let (limit_bytes, kind) = match option {
            "--grammar" => (MAX_DEFINITION_BYTES, "grammar"),
            "--lexer" => (MAX_DEFINITION_BYTES, "lexer"),
            _ => (MAX_INPUT_BYTES, "input"),
        };
        let source = read_startup_source(&path, limit_bytes, kind)?;
        let value = match option {
            "--grammar" => StartupValue::Grammar(source),
            "--lexer" => StartupValue::Lexer(source),
            _ => StartupValue::Input(source),
        };
        startup.set(option, value)?;
    }
    // The second phase's other judgment, after the loop rather than inside the walk,
    // because it needs the definition the loop has just stored: `--state` is judged against
    // the pilot the whole invocation selects, not against whatever `--grammar` happened to
    // precede it on the command line. A state this invocation cannot use leaves its warning
    // recorded on the startup; there is no other route to an unjudged stored state, because
    // the state is judged against the grammar alone, and the only option that replaces the
    // grammar is `--grammar`, which `resolve_state` judges after.
    startup.resolve_state()?;
    Ok(Some(startup))
}

/// The value that follows the flag at `index`. A flag may take a value that itself
/// begins with `-`, so the value is taken by position and never re-examined as a
/// flag: quoted query patterns are ordinary text for this purpose.
fn value_at<'a>(arguments: &'a [String], index: usize, option: &str) -> Result<&'a str, String> {
    arguments
        .get(index + 1)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for {option}"))
}

/// Record a flag value, rejecting a repeat rather than letting the last spelling
/// silently win, as `pyglot-lab search` options do.
fn set_once<T>(slot: &mut Option<T>, value: T, option: &str) -> Result<(), String> {
    if slot.replace(value).is_some() {
        return Err(format!("{option} may be specified once"));
    }
    Ok(())
}

/// Read one startup source and check it against the workbench limit that its
/// buffer enforces, so an oversized file names the path, the kind and the byte
/// limit on the terminal instead of becoming a limit diagnostic inside a pane the
/// demonstration is not capturing.
///
/// The declared size is checked before the bytes are read: without it a path to a
/// multi-gigabyte file would be allocated into memory in full just to be refused a
/// few instructions later. The byte length of what was actually read is then checked
/// again, because the declared size is the filesystem's claim, not the content's —
/// and the message always names the length that was rejected.
fn read_startup_source(path: &str, limit_bytes: usize, kind: &str) -> Result<String, String> {
    let declared_bytes = match fs::metadata(path) {
        Ok(metadata) => Some(metadata.len() as usize),
        // Whatever is wrong with the path — absent, unreadable, not a file to stat —
        // is what the read itself reports, naming the path and the operating-system
        // error, so the metadata step never replaces that diagnostic with a guess.
        Err(_) => None,
    };
    if let Some(declared_bytes) = declared_bytes {
        if declared_bytes > limit_bytes {
            return Err(declared_oversized_error(
                path,
                kind,
                declared_bytes,
                limit_bytes,
            ));
        }
    }
    let source = fs::read_to_string(path)
        .map_err(|error| format!("could not read {kind} file {path:?}: {error}"))?;
    if source.len() > limit_bytes {
        return Err(declared_oversized_error(
            path,
            kind,
            source.len(),
            limit_bytes,
        ));
    }
    Ok(source)
}

fn declared_oversized_error(
    path: &str,
    kind: &str,
    actual_bytes: usize,
    limit_bytes: usize,
) -> String {
    format!(
        "{kind} file {path:?} is {actual_bytes} bytes and exceeds the {limit_bytes}-byte workbench limit"
    )
}

/// Parse `WxH` into a logical-pixel inner size. The `x` separator is
/// deliberately not whitespace tolerant and no unit is inferred: a size that has
/// to be guessed is not the reproducible window this flag exists to provide.
fn parse_size(value: &str) -> Result<[f32; 2], String> {
    fn malformed() -> String {
        "--size expects WxH with positive integers, for example --size 1600x900".to_owned()
    }
    fn edge(edge: &str) -> Option<f32> {
        edge.parse::<u32>()
            .ok()
            .filter(|pixels| *pixels > 0)
            .map(|pixels| pixels as f32)
    }
    let (width, height) = value.split_once('x').ok_or_else(malformed)?;
    Ok([
        edge(width).ok_or_else(malformed)?,
        edge(height).ok_or_else(malformed)?,
    ])
}

/// Parse a `--state` number: the pilot's own state coordinate, spelled as the `m<N>` label
/// the pane prints but without the `m`. Only the spelling is decided here, and no bound is
/// imposed on it: whether the number is a state at all is the generated pilot's question,
/// asked in the second phase, and the pilot's own range is a far more useful answer than any
/// bound this function could invent. Like `--size`, the value is taken exactly as spelled.
fn parse_state_index(value: &str) -> Result<usize, String> {
    value.parse::<usize>().map_err(|_| {
        "--state expects a non-negative pilot state number, for example --state 14".to_owned()
    })
}

/// The process arguments after the program name, as the UTF-8 strings `parse_args`
/// validates. `env::args` panics internally on an argument that is not valid UTF-8,
/// which would replace this binary's startup contract — one line on stderr and exit
/// 1 — with a panic and exit 101. `args_os` defers that decoding, so the invalid
/// argument becomes an ordinary startup error here. The message carries a
/// lossy rendering because a path is named to be found: the replaced bytes locate
/// the argument the caller has to fix.
fn startup_arguments() -> Result<Vec<String>, String> {
    env::args_os()
        .skip(1)
        .map(|argument| {
            argument.into_string().map_err(|raw| {
                format!(
                    "arguments must be valid UTF-8; {} is not",
                    PathBuf::from(raw).display()
                )
            })
        })
        .collect()
}

fn main() -> ExitCode {
    let arguments = match startup_arguments() {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("pyglot-visualizer: {error}");
            return ExitCode::FAILURE;
        }
    };
    let startup = match parse_args(&arguments) {
        Ok(Some(startup)) => startup,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("pyglot-visualizer: {error}");
            return ExitCode::FAILURE;
        }
    };
    // An option this invocation cannot use is reported rather than silently dropped:
    // a command line that will not open a window after this point is exactly where a
    // vacuous option would otherwise go unnoticed. The exit status is unchanged
    // because the run itself is valid.
    for warning in &startup.warnings {
        eprintln!("pyglot-visualizer: warning: {warning}");
    }
    // The workbench is built before the window is created so a startup option is
    // applied through `Workbench::default` rather than beside it. That constructor
    // already published a snapshot of the compiled-in sources, so the analysis worker
    // is running before `apply_startup` submits the requested ones: the requested
    // sources are a later submission to the same bounded worker, not the first thing
    // it analyses, and they reach the panes through the ordinary staleness checks.
    let mut workbench = Workbench::default();
    workbench.apply_startup(&startup);
    let options = eframe::NativeOptions {
        viewport: startup.viewport(),
        ..Default::default()
    };
    match eframe::run_native(
        "Pyglot — Visual Parser Workbench",
        options,
        Box::new(move |creation| {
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
            Ok(Box::new(workbench))
        }),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pyglot-visualizer: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyglot::parser::ParserBuildError;
    use std::path::PathBuf;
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

    /// A chain `N0 = N1`, `N1 = N2`, … , `N{k-1} = X` over `rule_count` productions.
    ///
    /// Recognition cost grows with the chain; the deployable plan's payload grows with its
    /// square, because a chain of `n` rules carries `n * n - 1` nonterminal-target entries.
    /// A plan whose payload exceeds the artifact codec's per-section item or byte limits is
    /// refused as a typed internal build error instead of deployed, and that refusal applies
    /// to every route a plan can take, not only the one an in-memory probe happens to use.
    /// So the callers below stay at or under 1_000 — the longest chain that still yields a
    /// deployable plan, at 999_999 entries — and raising them reintroduces a refusal rather
    /// than a larger measurement. A test that wants that refusal should assert the typed
    /// internal error directly; sizing a test about generation or admission past the bound
    /// reports the refusal under the wrong subject.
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
        // The longest chain that still yields a deployable plan; see generated_chain_grammar.
        const RULES: usize = 1_000;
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
    fn stale_real_parser_build_skips_scanner_and_latest_revision_reuses_plan() {
        type Probe = (u64, bool, usize, usize, usize, usize, Vec<u64>);

        let executor = Arc::new(AnalysisExecutor::new().expect("start local test executor"));
        let active = AnalysisWorker::with_executor(Arc::clone(&executor));
        let build_gate = Arc::new(Barrier::new(2));
        let (build_finished_tx, build_finished_rx) = mpsc::channel();
        let (probes_tx, probes_rx) = mpsc::channel::<Probe>();
        let latest_probes_tx = probes_tx.clone();
        let worker_gate = Arc::clone(&build_gate);
        active
            .submit(
                1,
                Box::new(move |session, cache, revision| {
                    cache.parser_build_finished = Some(build_finished_tx);
                    cache.parser_build_gate = Some(worker_gate);
                    let analysis =
                        analyze_with_session(session, cache, revision, GRAMMAR, LEXER, "(())");
                    probes_tx
                        .send((
                            revision,
                            analysis.is_some(),
                            cache.stats.parser_hits,
                            cache.stats.parser_misses,
                            cache.stats.scanner_hits,
                            cache.stats.scanner_misses,
                            cache.stats.analyzed_revisions.clone(),
                        ))
                        .unwrap();
                    analysis.map(|analysis| AnalysisResult {
                        analysis,
                        ..AnalysisResult::default()
                    })
                }),
            )
            .unwrap();

        build_finished_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the real parser plan is cached before the test releases generation");
        let admission = active.submit(
            2,
            Box::new(move |session, cache, revision| {
                let analysis =
                    analyze_with_session(session, cache, revision, GRAMMAR, LEXER, "(()())");
                latest_probes_tx
                    .send((
                        revision,
                        analysis.is_some(),
                        cache.stats.parser_hits,
                        cache.stats.parser_misses,
                        cache.stats.scanner_hits,
                        cache.stats.scanner_misses,
                        cache.stats.analyzed_revisions.clone(),
                    ))
                    .unwrap();
                analysis.map(|analysis| AnalysisResult {
                    analysis,
                    ..AnalysisResult::default()
                })
            }),
        );
        build_gate.wait();
        assert_eq!(admission.unwrap(), AnalysisAdmission::Queued);

        let (revision, result) = active
            .wait_for_result_timeout(Duration::from_secs(5))
            .expect("the latest snapshot completes after the real parser build");
        assert_eq!(revision, 2);
        assert_eq!(result.analysis.diagnostic, None);
        assert_eq!(result.analysis.tokens.len(), 6);
        assert_eq!(
            probes_rx.recv().unwrap(),
            (1, false, 0, 1, 0, 0, vec![1]),
            "stale revision stops after parser preparation and before scanner preparation"
        );
        assert_eq!(
            probes_rx.recv().unwrap(),
            (2, true, 1, 1, 0, 1, vec![1, 2]),
            "latest revision reuses the built parser and prepares the scanner once"
        );

        let shared = Arc::clone(&executor.shared);
        drop(active);
        drop(executor);
        shared.wait_for_thread_exit();
    }

    #[test]
    #[ignore = "time-sensitive large-grammar latency/RSS probe; run explicitly as stress evidence"]
    fn expensive_generation_keeps_admission_responsive_and_coalesces_to_one_latest_recompute() {
        // The longest chain that still yields a deployable plan; see generated_chain_grammar.
        const RULES: usize = 1_000;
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
        let frontend = crate::csharp_mode::test_frontend();
        let analysis = analyze_csharp(frontend, csharp);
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

    /// Scratch directory holding the authored sources a startup test needs. The
    /// visualizer has no dev-dependency for temporary paths, so the directory name
    /// is made unique by process id plus the test label and removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let directory = std::env::temp_dir().join(format!(
                "pyglot-visualizer-startup-{}-{label}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir_all(&directory).expect("the scratch directory is creatable");
            Self(directory)
        }

        /// Write one authored source and return the path exactly as a caller would
        /// type it on the command line.
        fn source(&self, name: &str, contents: &str) -> String {
            let path = self.0.join(name);
            fs::write(&path, contents).expect("the scratch source is writable");
            path.to_str().expect("scratch paths are UTF-8").to_owned()
        }

        /// A path inside the freshly created scratch directory that nothing writes,
        /// so the only outcome for reading it is the operating system's error.
        fn absent(&self, name: &str) -> String {
            self.0
                .join(name)
                .to_str()
                .expect("scratch paths are UTF-8")
                .to_owned()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Parse arguments a test expects to be accepted. Matching rather than
    /// `expect` keeps `Startup` out of any `Debug` requirement, because a parsed
    /// startup holds whole definition and input files that a test failure would
    /// otherwise print in full.
    fn startup_options(arguments: &[&str]) -> Startup {
        match parse_args(&owned(arguments)) {
            Ok(Some(startup)) => startup,
            Ok(None) => panic!("usage was not requested: {arguments:?}"),
            Err(error) => panic!("the startup options are accepted: {error}"),
        }
    }

    /// Parse arguments a test expects to be rejected and return the message.
    fn startup_error(arguments: &[&str]) -> String {
        match parse_args(&owned(arguments)) {
            Err(error) => error,
            Ok(_) => panic!("the invocation is rejected: {arguments:?}"),
        }
    }

    fn owned(arguments: &[&str]) -> Vec<String> {
        arguments
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect()
    }

    #[test]
    fn no_arguments_keep_the_pre_option_startup_state() {
        let startup = startup_options(&[]);
        assert_eq!(startup.mode, None);
        assert_eq!(startup.pane, None);
        assert_eq!(startup.grammar, None);
        assert_eq!(startup.lexer, None);
        assert_eq!(startup.input, None);
        assert_eq!(startup.query, None);
        assert_eq!(startup.state, None);
        assert_eq!(startup.inner_size, None);
        // No option was named, so there is nothing this run could have ignored.
        assert!(startup.warnings.is_empty());
        assert!(!startup.fullscreen);
        // The window that option-free run opens on is asserted on the viewport builder
        // itself in `size_and_fullscreen_options_seed_the_initial_window`, because the
        // builder's fields are what the window is created from.

        // And the workbench an option-free run builds still starts on the
        // compiled-in definitions, input, mode and pane.
        let workbench = Workbench::default();
        assert_eq!(workbench.grammar, GRAMMAR);
        assert_eq!(workbench.lexer, LEXER);
        assert_eq!(workbench.input, INPUT);
        assert_eq!(workbench.mode, WorkbenchMode::Grammar);
        assert_eq!(workbench.pane, Pane::Pilot);
        // The pilot pane the option-free run opens on shows no state selection and the
        // first page of its state list, which is what it showed before `--state` existed:
        // the selection appears only for an invocation that asked for one.
        let started = started_workbench(&[]);
        assert_eq!(started.selected_state, None);
        assert_eq!(started.state_page, 0);
    }

    #[test]
    fn applying_an_empty_startup_mutation_touches_no_workbench_state() {
        let mut workbench = Workbench::default();
        let revision = workbench.revision;
        let query_text = workbench.structural_query_text.clone();
        let structural_query_revision = workbench.structural_query_revision;
        workbench.apply_startup(&Startup::default());
        // The regression guarantee in one assertion pair: an option-free run does
        // not even pay for a redundant regeneration, and the built-in query keeps
        // the single revision the constructor gave it.
        assert_eq!(workbench.revision, revision);
        assert_eq!(workbench.structural_query_text, query_text);
        assert_eq!(
            workbench.structural_query_revision,
            structural_query_revision
        );
        assert!(workbench.structural_worker.is_none());
    }

    #[test]
    fn mode_option_accepts_each_documented_spelling() {
        assert_eq!(
            startup_options(&["--mode", "grammar"]).mode,
            Some(WorkbenchMode::Grammar)
        );
        assert_eq!(
            startup_options(&["--mode", "csharp"]).mode,
            Some(WorkbenchMode::CSharp)
        );
        assert_eq!(
            startup_options(&["--mode", "state-machine"]).mode,
            Some(WorkbenchMode::StateMachine)
        );
        assert_eq!(
            startup_error(&["--mode", "grammer"]),
            "--mode must be one of grammar | csharp | state-machine"
        );
    }

    #[test]
    fn pane_option_accepts_every_real_pane_variant() {
        for (name, pane) in PANES {
            assert_eq!(
                startup_options(&["--pane", name]).pane,
                Some(pane),
                "{name}"
            );
        }
        // The kebab-case spelling is the only accepted one, so a mistyped pane is a
        // startup error rather than a silently different view.
        for name in [
            "structural_query",
            "structuralquery",
            "RecipeResults",
            "pilot ",
        ] {
            let error = startup_error(&["--pane", name]);
            assert!(error.starts_with("--pane must be one of "), "{error}");
        }
    }

    #[test]
    fn source_options_load_the_authored_files_verbatim() {
        let scratch = Scratch::new("sources");
        let grammar = scratch.source(
            "member.pyglot",
            "axiom Member\nterminal STRING\nMember = STRING\n",
        );
        let lexer = scratch.source("member.lex", "STRING = [a-z]+ -> STRING\n");
        let input = scratch.source("sample.txt", "abc");
        let startup =
            startup_options(&["--grammar", &grammar, "--lexer", &lexer, "--input", &input]);
        assert_eq!(
            startup.grammar.as_deref(),
            Some("axiom Member\nterminal STRING\nMember = STRING\n")
        );
        assert_eq!(
            startup.lexer.as_deref(),
            Some("STRING = [a-z]+ -> STRING\n")
        );
        assert_eq!(startup.input.as_deref(), Some("abc"));
    }

    #[test]
    fn query_option_stores_the_caller_text_and_invents_no_default() {
        let query = "(component:Member (terminal:STRING) @key (component:Value) @value)";
        assert_eq!(
            startup_options(&["--query", query]).query.as_deref(),
            Some(query)
        );
        assert_eq!(startup_options(&[]).query, None);
        assert_eq!(startup_options(&["--mode", "csharp"]).query, None);
    }

    #[test]
    fn size_and_fullscreen_options_seed_the_initial_window() {
        // The window guarantee is asserted on the builder `main` hands to `eframe`,
        // because its fields are the values the window is created from. Reading the
        // two constants back would only restate the builder call.
        let default_window = Startup::default().viewport();
        assert_eq!(default_window.inner_size, Some(egui::vec2(1280.0, 820.0)));
        assert_eq!(
            default_window.min_inner_size,
            Some(egui::vec2(760.0, 520.0))
        );
        assert_eq!(default_window.fullscreen, None);

        let sized = startup_options(&["--size", "1600x900"]).viewport();
        assert_eq!(sized.inner_size, Some(egui::vec2(1600.0, 900.0)));
        // The minimum travels with any requested size, which is why a documented
        // reproducible size is at least 760x520: a smaller request is what the window
        // is not allowed to become.
        assert_eq!(sized.min_inner_size, Some(egui::vec2(760.0, 520.0)));
        assert_eq!(sized.fullscreen, None);

        let fullscreen = startup_options(&["--size", "1600x900", "--fullscreen"]).viewport();
        assert_eq!(fullscreen.fullscreen, Some(true));
        assert_eq!(fullscreen.inner_size, Some(egui::vec2(1600.0, 900.0)));
        assert_eq!(fullscreen.min_inner_size, Some(egui::vec2(760.0, 520.0)));

        // A size below the minimum is still the request the builder carries; nothing
        // clamps it here, and the documented minimum is the smallest size a capture is
        // reproducible at.
        let smallest = startup_options(&["--size", "1x1"]).viewport();
        assert_eq!(smallest.inner_size, Some(egui::vec2(1.0, 1.0)));
        assert_eq!(smallest.min_inner_size, Some(egui::vec2(760.0, 520.0)));
    }

    #[test]
    fn unknown_options_and_positional_arguments_are_rejected_in_one_line() {
        for arguments in [
            vec!["--colour", "red"],
            vec!["-mode", "grammar"],
            vec!["grammar"],
            vec!["--mode", "grammar", "extra"],
        ] {
            let error = startup_error(&arguments);
            assert_eq!(error.lines().count(), 1, "{error}");
        }
        assert_eq!(startup_error(&["--colour"]), "unknown option \"--colour\"");
        assert_eq!(
            startup_error(&["grammar"]),
            "unexpected argument \"grammar\""
        );
        assert_eq!(startup_error(&["--grammar"]), "missing value for --grammar");
        assert_eq!(
            startup_error(&["--mode", "grammar", "--mode", "csharp"]),
            "--mode may be specified once"
        );
        assert_eq!(
            startup_error(&["--fullscreen", "--fullscreen"]),
            "--fullscreen may be specified once"
        );
    }

    /// The repeated-option contract is decided by the argument list alone: the whole
    /// invocation is validated before any path is opened, so a caller who repeats a
    /// flag is told exactly that whatever the two values name.
    #[test]
    fn a_repeated_option_is_reported_before_any_path_is_read() {
        let scratch = Scratch::new("repeated");
        let first = scratch.source("first.pyglot", "axiom S\nterminal LEFT\nS = LEFT\n");
        let second = scratch.source("second.pyglot", "axiom T\nterminal LEFT\nT = LEFT\n");
        let absent = scratch.absent("absent.pyglot");
        for option in ["--grammar", "--lexer", "--input"] {
            // Both paths exist and are readable, so the only possible complaint is the
            // repeated option. This is the ordering the read-after-validation order
            // used to get wrong: the second read's failure preempted it.
            assert_eq!(
                startup_error(&[option, &first, option, &second]),
                format!("{option} may be specified once"),
                "{option} repeated with two readable paths"
            );
            // A path the filesystem cannot open must not preempt it either, in either
            // order, because no file is opened during validation at all.
            assert_eq!(
                startup_error(&[option, &first, option, &absent]),
                format!("{option} may be specified once"),
                "{option} repeated with an unreadable second path"
            );
            assert_eq!(
                startup_error(&[option, &absent, option, &first]),
                format!("{option} may be specified once"),
                "{option} repeated with an unreadable first path"
            );
        }
        for (option, first_value, second_value) in [
            ("--mode", "grammar", "csharp"),
            ("--pane", "pilot", "tokens"),
            ("--query", "(component:Group)", "(component:Document)"),
            ("--size", "1600x900", "800x600"),
        ] {
            assert_eq!(
                startup_error(&[option, first_value, option, second_value]),
                format!("{option} may be specified once"),
                "{option}"
            );
        }
        // Validation stops at the first problem in argument order. What the split
        // phases guarantee is that a path is never opened before that walk finishes,
        // not that a repeat outranks every other kind of problem: a bad flag between
        // the two occurrences is still the first problem, and an occurrence that is
        // both a repeat and malformed reports the malformed value it carried, because
        // `Startup::accept` decodes a value before it stores it.
        assert_eq!(
            startup_error(&[
                "--grammar",
                &first,
                "--mode",
                "grammer",
                "--grammar",
                &second
            ]),
            "--mode must be one of grammar | csharp | state-machine"
        );
        assert_eq!(
            startup_error(&["--size", "1600x900", "--size", "wide"]),
            "--size expects WxH with positive integers, for example --size 1600x900"
        );
    }

    #[test]
    fn malformed_sizes_are_rejected_in_one_line() {
        for value in [
            "1600",
            "1600x",
            "x900",
            "0x900",
            "1600x0",
            "-10x900",
            "1600x900x10",
            "1600 x 900",
            "wide x tall",
            "1600.0x900.0",
            "",
        ] {
            let error = startup_error(&["--size", value]);
            assert_eq!(
                error,
                "--size expects WxH with positive integers, for example --size 1600x900"
            );
            assert_eq!(error.lines().count(), 1);
        }
    }

    #[test]
    fn a_missing_source_path_is_a_startup_error_naming_the_path_and_os_error() {
        let scratch = Scratch::new("missing");
        for option in ["--grammar", "--lexer", "--input"] {
            let path = scratch.absent("absent.json");
            let error = startup_error(&[option, &path]);
            assert_eq!(error.lines().count(), 1, "{error}");
            assert!(error.contains(&path), "{error} must name {path}");
            // The operating-system reason is carried through rather than replaced by
            // a generic message, so the caller can tell a missing file from a
            // permission failure on a file that is there.
            assert!(
                error.contains("No such file or directory"),
                "{error} must carry the operating-system error"
            );
        }
    }

    /// The size limit refuses a file by its declared size before reading its content.
    /// A sparse file has a declared length and no content bytes, so the byte count in
    /// the refused message can only have come from the metadata — the multi-gigabyte
    /// path is turned into the same startup error without ever being allocated. The
    /// message is the exact one the content-length check produces, because the caller
    /// learns the same fact either way: the file does not fit the workbench limit.
    #[test]
    fn an_oversized_declared_size_is_refused_before_the_content_is_read() {
        let scratch = Scratch::new("declared-oversized");
        let path = scratch.source("sparse.pyglot", "");
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("the scratch file is openable");
        file.set_len(MAX_DEFINITION_BYTES as u64 + 1)
            .expect("the scratch file is extendable");
        assert_eq!(
            startup_error(&["--grammar", &path]),
            format!(
                "grammar file {path:?} is {} bytes and exceeds the {MAX_DEFINITION_BYTES}-byte workbench limit",
                MAX_DEFINITION_BYTES + 1
            )
        );
    }

    #[test]
    fn an_oversized_source_is_a_startup_error_rather_than_a_truncation() {
        let scratch = Scratch::new("oversized");
        let grammar = scratch.source("oversized.pyglot", &" ".repeat(MAX_DEFINITION_BYTES + 1));
        let input = scratch.source("oversized.txt", &"x".repeat(MAX_INPUT_BYTES + 1));
        assert_eq!(
            startup_error(&["--grammar", &grammar]),
            format!(
                "grammar file {:?} is {} bytes and exceeds the {MAX_DEFINITION_BYTES}-byte workbench limit",
                grammar,
                MAX_DEFINITION_BYTES + 1
            )
        );
        let error = startup_error(&["--input", &input]);
        assert_eq!(
            error,
            format!(
                "input file {:?} is {} bytes and exceeds the {MAX_INPUT_BYTES}-byte workbench limit",
                input,
                MAX_INPUT_BYTES + 1
            )
        );
        assert_eq!(error.lines().count(), 1);
    }

    #[test]
    fn help_option_requests_usage_without_starting_the_workbench() {
        assert!(matches!(parse_args(&[]), Ok(Some(_))));
        assert!(matches!(parse_args(&["--help".to_owned()]), Ok(None)));
        assert!(matches!(
            parse_args(&owned(&["--mode", "grammar", "--help"])),
            Ok(None)
        ));
        // `--help` is recognised where a flag may appear, so the same characters as
        // another flag's value are that value and not a request for usage.
        assert_eq!(
            startup_options(&["--query", "--help"]).query.as_deref(),
            Some("--help")
        );
    }

    /// The whole startup chain for a workbench: parse the flags the way `main`
    /// does, then apply them the way `main` does.
    fn started_workbench(arguments: &[&str]) -> Workbench {
        let mut workbench = Workbench::default();
        workbench.apply_startup(&startup_options(arguments));
        workbench
    }

    #[test]
    fn startup_sources_and_query_reach_the_workbench_as_one_new_revision() {
        let scratch = Scratch::new("apply");
        let grammar = scratch.source(
            "member.pyglot",
            "axiom Member\nterminal STRING\nMember = STRING\n",
        );
        let lexer = scratch.source("member.lex", "STRING = [a-z]+ -> STRING\n");
        let input = scratch.source("sample.txt", "abc");
        let query = "(component:Member (terminal:STRING) @key)";
        // The pilot `--state` is judged against is the one the replaced grammar generates, so
        // the test asks that same authority for its last state instead of hard-coding a
        // number that only holds while the generator numbers states the same way.
        let mut pilot = AnalysisPlanCache::default();
        pilot
            .prepare_parser("axiom Member\nterminal STRING\nMember = STRING\n")
            .expect("the startup grammar prepares");
        let requested = pilot
            .parser_inspection()
            .expect("a prepared parser carries its inspection")
            .states
            .last()
            .expect("the pilot has states")
            .index;
        let requested_text = requested.to_string();
        let mut workbench = Workbench::default();
        let revision = workbench.revision;
        workbench.apply_startup(&startup_options(&[
            "--grammar",
            &grammar,
            "--lexer",
            &lexer,
            "--input",
            &input,
            "--query",
            query,
            "--state",
            requested_text.as_str(),
        ]));
        assert_eq!(
            workbench.grammar,
            "axiom Member\nterminal STRING\nMember = STRING\n"
        );
        assert_eq!(workbench.lexer, "STRING = [a-z]+ -> STRING\n");
        assert_eq!(workbench.input, "abc");
        assert_eq!(workbench.structural_query_text, query);
        // The state selection was applied after the snapshot the replaced sources minted, so
        // the transition that clears an interactive selection had already run when it was
        // written: the state the startup named is the workbench's selection.
        assert_eq!(workbench.selected_state, Some(requested));
        // One regeneration for the whole startup snapshot, through the same edit
        // transition a keystroke uses: the revision advanced, and the new revision
        // is queued rather than already attributed a fabricated analysis.
        assert_eq!(workbench.revision, revision + 1);
        assert!(workbench.pending);
        assert_ne!(workbench.analyzed_revision, workbench.revision);
        assert!(workbench.analysis.inspection.is_none());
        // Drive the workbench's own collection path, the one `ui` calls each frame,
        // until the existing pipeline publishes. Startup never fabricates a result
        // and never clears a staleness check: the snapshot is analysed by the same
        // worker on the same terms as an interactive edit.
        let mut collected = false;
        for _ in 0..200 {
            workbench.collect_analysis();
            if !workbench.pending {
                collected = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(
            collected,
            "the analysis pipeline picks the startup snapshot up on its own"
        );
        assert_eq!(workbench.analyzed_revision, workbench.revision);
        assert!(workbench.analysis.diagnostic.is_none());
        // The startup's state selection is still the workbench's selection in the first
        // analysed frame, and it is a state the pane can report: the published pilot contains
        // it, and the page the startup asked for addresses it. That page is what keeps the
        // selection, because the state list drops a selection its drawn slice does not
        // contain, and would otherwise name the slice's first state instead.
        let inspection = workbench
            .analysis
            .inspection
            .as_ref()
            .expect("the startup snapshot published its pilot inspection");
        let position = inspection
            .states
            .iter()
            .position(|state| state.index == requested)
            .expect("the selected state is one the published pilot contains");
        assert_eq!(workbench.selected_state, Some(requested));
        assert_eq!(workbench.state_page, state_page(position));
        let matching = matching_state_ids(
            inspection,
            &PilotGraphQuery {
                revision: workbench.revision,
                page: workbench.state_page,
                filter: String::new(),
                focus: false,
                focus_root: None,
                focus_radius: 2,
            },
        );
        assert!(startup_shows_state(
            &matching,
            workbench.state_page,
            requested
        ));
    }

    /// A state number the generated pilot does not contain is a startup error naming the
    /// state the caller asked for and the range the definition actually generates — the
    /// pilot's own range, not a bound the message invents. `main` prints it as one line on
    /// stderr and exits before it builds a workbench or a viewport, so nothing opens.
    #[test]
    fn a_state_outside_the_generated_pilot_is_a_startup_error_naming_its_range() {
        let mut pilot = AnalysisPlanCache::default();
        pilot
            .prepare_parser(GRAMMAR)
            .expect("the built-in grammar prepares");
        let inspection = pilot
            .parser_inspection()
            .expect("a prepared parser carries its inspection");
        let states = &inspection.states;
        let (first, last) = (
            states.first().expect("the pilot has states").index,
            states.last().expect("the pilot has states").index,
        );
        let outside = (last + 1).to_string();
        assert_eq!(
            startup_error(&["--state", outside.as_str()]),
            format!(
                "--state {outside} is not a pilot state; the states this definition generates are m{first} to m{last}"
            )
        );
        // The spelling is decided in the first phase, so a number copied from the pane with
        // its `m` prefix is malformed rather than a range the pilot was asked about.
        assert_eq!(
            startup_error(&["--state", "m3"]),
            "--state expects a non-negative pilot state number, for example --state 14"
        );
        // The last state the pilot contains is accepted, so the range is inclusive at both
        // ends, and its page is the one addressing the last slot of the state list.
        let startup = startup_options(&["--state", last.to_string().as_str()]);
        assert_eq!(
            startup.state,
            Some(StartupState {
                index: last,
                page: state_page(states.len() - 1),
            })
        );
    }

    /// A state is the pilot pane's selection, so a startup that does not end on that pane
    /// stores nothing: not in another mode, whose pane set has no pilot at all, and not in a
    /// Grammar-mode pane that draws another view. A stored selection would surface the first
    /// time the operator opened the pilot pane, which is not what such an invocation asked
    /// for. It is not judged against a pilot either, so its number is accepted whatever it
    /// is — an option that can do nothing does not fail a startup — but it is not silent
    /// either: the run carries one warning naming the pane the startup opened on, the same
    /// warning through a `--pane` the mode falls back away from, because that pane is what
    /// the startup opens.
    #[test]
    fn a_state_for_a_pane_that_draws_no_pilot_warns_and_stores_nothing() {
        for (arguments, pane) in [
            (&["--pane", "tokens", "--state", "4000"][..], "tokens"),
            (&["--mode", "csharp", "--state", "4000"][..], "tokens"),
            (
                &["--mode", "state-machine", "--state", "4000"][..],
                "state-machine",
            ),
            // The pilot pane spelled in a mode that does not render it falls back to that
            // mode's own default pane, and the warning names the pane actually opened.
            (
                &["--mode", "csharp", "--pane", "pilot", "--state", "4000"][..],
                "tokens",
            ),
        ] {
            let startup = startup_options(arguments);
            assert_eq!(startup.state, None, "{arguments:?}");
            assert_eq!(
                startup.warnings,
                vec![format!(
                    "--state 4000 was ignored: a startup that opens the {pane} pane selects no pilot state"
                )],
                "{arguments:?}"
            );
            let workbench = started_workbench(arguments);
            assert_eq!(workbench.selected_state, None, "{arguments:?}");
            assert_eq!(workbench.state_page, 0, "{arguments:?}");
        }
        // A number the pilot would reject is reported as ignored, never as a bad number,
        // because no pilot was asked: the vacuousness outranks the value.
        assert!(!startup_options(&["--mode", "csharp", "--state", "4000"])
            .warnings
            .is_empty());
    }

    /// A definition that builds no pilot leaves the state unapplied rather than failing the
    /// startup, with a warning naming the unapplied option. There is no range to name for a
    /// pilot that does not exist, and the definition's own diagnostic belongs to the panes,
    /// as every other source problem's does — a startup that would have opened a window
    /// showing the grammar's error still opens one.
    #[test]
    fn a_state_for_a_definition_that_builds_no_pilot_is_left_unapplied() {
        let scratch = Scratch::new("no-pilot");
        let broken = scratch.source("broken.pyglot", "this is not a pyglot grammar {{{\n");
        let empty = scratch.source("empty.pyglot", "");
        for grammar in [&broken, &empty] {
            let arguments = ["--state", "5", "--grammar", grammar.as_str()];
            let startup = startup_options(&arguments);
            assert_eq!(startup.state, None, "{grammar}");
            assert_eq!(
                startup.warnings,
                vec![
                    "--state 5 was not applied: the grammar this startup loads builds no pilot"
                        .to_owned()
                ],
                "{grammar}"
            );
            assert_eq!(
                started_workbench(&arguments).selected_state,
                None,
                "the startup still builds the pilot pane for {grammar}"
            );
        }
    }

    /// The mode-default source route to a pilot is closed: a `--state` in C# or
    /// state-machine mode is refused by the pane rule before any grammar is judged, and a
    /// grammar-mode `--input` replaces the input buffer, not the grammar the state is
    /// judged against. So the only way to load a definition that builds no pilot while
    /// still opening the pilot pane is a spelled `--grammar`, whose warning
    /// `resolve_state` records itself. An invocation that named neither option carries no
    /// warning: it does exactly what it asked for.
    #[test]
    fn the_state_warning_attaches_only_to_invocations_that_named_the_options_it_earns() {
        for arguments in [
            &["--mode", "state-machine"][..],
            &["--mode", "csharp"][..],
            &[],
        ] {
            assert!(
                startup_options(arguments).warnings.is_empty(),
                "{arguments:?}"
            );
        }
        // A spelled `--state` in a mode without a pilot carries the pane rule's warning
        // once, named after the pane the startup opens on.
        let startup = startup_options(&["--state", "0", "--mode", "state-machine"]);
        assert_eq!(
            startup.warnings,
            vec![
                "--state 0 was ignored: a startup that opens the state-machine pane selects no pilot state"
                    .to_owned()
            ]
        );
    }

    /// A `--pane` the selected mode renders no view for falls back to that mode's own pane,
    /// and in Grammar mode that pane is the pilot. The state is judged and applied exactly as
    /// when `--pane pilot` was spelled, because the pilot pane is what the startup opens on.
    #[test]
    fn a_state_is_applied_when_the_named_pane_falls_back_to_the_pilot() {
        let startup = startup_options(&["--pane", "captures", "--state", "0"]);
        // The state was applied, so the option was not vacuous and carries no warning.
        assert!(startup.warnings.is_empty());
        let mut workbench = Workbench::default();
        workbench.apply_startup(&startup);
        assert_eq!(workbench.pane, Pane::Pilot);
        // State 0 is the pilot's start state, the state the pane's own "Start state" button
        // selects, so every generated pilot contains it.
        assert_eq!(workbench.selected_state, Some(0));
    }

    /// `--state` shares the once-per-invocation contract, and the first phase enforces it
    /// before the definition that would judge the number is read: a second `--state` written
    /// around a grammar path the filesystem would reject still reports the repeat.
    #[test]
    fn a_repeated_state_is_refused_before_the_definition_that_judges_it_is_read() {
        assert_eq!(
            startup_error(&["--state", "1", "--state", "2"]),
            "--state may be specified once"
        );
        assert_eq!(
            startup_error(&[
                "--state",
                "1",
                "--grammar",
                "missing.pyglot",
                "--state",
                "2"
            ]),
            "--state may be specified once"
        );
    }

    /// The page rule the startup and the state list share: a state is kept only while the
    /// slice its page addresses contains it, the slice follows the list's own order, and a
    /// page past the end is clamped the way the pane clamps it.
    #[test]
    fn a_startup_state_shows_only_on_the_page_addressing_it() {
        // One state more than a page holds, so the list spans two pages.
        let matching: Vec<usize> = (0..=MAX_VISIBLE_STATES).collect();
        assert_eq!(state_page_count(&matching), 2);
        assert_eq!(state_page(MAX_VISIBLE_STATES - 1), 0);
        assert_eq!(state_page(MAX_VISIBLE_STATES), 1);
        assert!(startup_shows_state(&matching, 0, 0));
        assert!(startup_shows_state(
            &matching,
            state_page(MAX_VISIBLE_STATES - 1),
            MAX_VISIBLE_STATES - 1
        ));
        assert!(startup_shows_state(
            &matching,
            state_page(MAX_VISIBLE_STATES),
            MAX_VISIBLE_STATES
        ));
        // A state's page is the only page that draws it. Naming another page is the silent
        // substitution the startup refuses to make, so it is an error rather than a selection.
        assert!(!startup_shows_state(&matching, 0, MAX_VISIBLE_STATES));
        assert!(!startup_shows_state(
            &matching,
            state_page(MAX_VISIBLE_STATES),
            MAX_VISIBLE_STATES - 1
        ));
        assert!(!startup_shows_state(&matching, 9, 0));
        // An empty state list still holds one page, so the pane's `page - 1` clamp cannot
        // underflow, and it shows nothing.
        assert_eq!(state_page_count(&[]), 1);
        assert!(!startup_shows_state(&[], 0, 0));
    }

    #[test]
    fn a_query_outside_the_structural_view_submits_no_structural_work() {
        // Selecting the pane at the end activates a real worker, which is a slot in the
        // process-global population the ceiling test measures.
        let _population = crate::structural_worker::exclusive_worker_population_for_test();
        let mut workbench = started_workbench(&["--query", "(component:Group)"]);
        // The default pane renders no query editor and no result view, so this is the
        // state the interactive workbench reaches when the pane is not selected: the
        // published view is `Disabled` with no revisions of its own, not a `Pending`
        // view attributed to the startup revision that nothing could ever resolve.
        assert!(workbench.structural_worker.is_none());
        assert_eq!(workbench.structural_query_revision, 0);
        assert_eq!(
            workbench.structural_view,
            StructuralQueryViewModel::disabled()
        );
        assert_eq!(workbench.structural_query_text, "(component:Group)");
        // The text is not submitted later either: entering the structural-query pane
        // publishes that pane's own view for the stored text, which is what the tab bar
        // does after its selection.
        workbench.set_pane(Pane::StructuralQuery);
        assert!(workbench.structural_worker.is_some());
        assert!(matches!(
            workbench.structural_view.status,
            StructuralQueryStatus::Pending
        ));
    }

    #[test]
    fn one_startup_mints_one_source_revision() {
        // The second workbench starts the structural pane with a query, so it holds a
        // slot of the process-global worker population while it runs.
        let _population = crate::structural_worker::exclusive_worker_population_for_test();
        let scratch = Scratch::new("single-revision");
        let input = scratch.source("sample.paren", "((()))");
        let mut workbench = Workbench::default();
        let revision = workbench.revision;
        // Mode, pane and source together: each of the first two would regenerate on its
        // own when it stands alone, and the replaced source needs a snapshot too.
        workbench.apply_startup(&startup_options(&[
            "--mode",
            "grammar",
            "--pane",
            "recipe-results",
            "--input",
            &input,
        ]));
        assert_eq!(
            workbench.revision,
            revision + 1,
            "one startup mints exactly one snapshot"
        );
        assert!(workbench.pending);
        assert_ne!(workbench.analyzed_revision, workbench.revision);
        // A query alongside them still adds only its own query revision.
        let mut query_workbench = Workbench::default();
        query_workbench.apply_startup(&startup_options(&[
            "--input",
            &input,
            "--pane",
            "structural-query",
            "--query",
            "(component:Group)",
        ]));
        assert_eq!(query_workbench.revision, revision + 1);
        assert_eq!(query_workbench.structural_query_revision, 1);
    }

    #[test]
    fn a_startup_mode_switch_alone_mints_one_new_revision() {
        let mut workbench = Workbench::default();
        let revision = workbench.revision;
        // The mode's default source is a different source, so the switch still needs a
        // snapshot of its own; it just does not get two.
        workbench.apply_startup(&startup_options(&["--mode", "state-machine"]));
        assert_eq!(workbench.revision, revision + 1);
        assert_eq!(workbench.pane, Pane::StateMachine);
        assert!(workbench.pending);
    }

    #[test]
    fn an_oversized_query_is_a_startup_error_rather_than_a_stored_text() {
        let query = "x".repeat(MAX_QUERY_BYTES + 1);
        let error = startup_error(&["--query", &query]);
        assert_eq!(
            error,
            format!(
                "--query is {} bytes and exceeds the {MAX_QUERY_BYTES}-byte structural-query limit",
                query.len()
            )
        );
        assert_eq!(error.lines().count(), 1);
        // Exactly at the limit is what the pane's own editor accepts.
        assert_eq!(
            startup_options(&["--query", &"x".repeat(MAX_QUERY_BYTES)])
                .query
                .map(|text| text.len()),
            Some(MAX_QUERY_BYTES)
        );
    }

    #[test]
    fn a_startup_structural_view_queries_the_startup_snapshot() {
        // This startup activates a real worker and waits for its publication, so it
        // holds a slot of the population the worker-ceiling test measures.
        let _population = crate::structural_worker::exclusive_worker_population_for_test();
        let workbench = started_workbench(&[
            "--pane",
            "structural-query",
            "--query",
            "(component:Group (terminal:LEFT) @open (terminal:RIGHT) @close)",
        ]);
        assert_eq!(workbench.pane, Pane::StructuralQuery);
        // No source buffer was replaced, so no new source revision was minted: the
        // query belongs to the revision the constructor published.
        assert_eq!(workbench.revision, 1);
        assert_eq!(workbench.structural_query_revision, 1);
        assert!(workbench.structural_worker.is_some());
        // Wait for the worker to publish the snapshot the startup applied. Only a
        // snapshot attributed to both the new document revision and the new query
        // revision counts, so an earlier submission cannot stand in for it.
        let mut published = None;
        for _ in 0..200 {
            let candidate = workbench
                .structural_worker
                .as_ref()
                .and_then(StructuralQueryWorker::take_latest);
            if let Some(snapshot) = candidate
                .filter(|snapshot| snapshot.query_revision == workbench.structural_query_revision)
            {
                published = Some(snapshot);
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let snapshot = published.expect("the structural worker publishes the startup snapshot");
        assert_eq!(snapshot.document_revision, workbench.revision);
        assert!(
            matches!(snapshot.status, StructuralQueryStatus::Matches { count } if count > 0),
            "the built-in parentheses input contains a group the query names: {:?}",
            snapshot.status
        );
        assert!(!snapshot.embeddings.is_empty());
    }

    #[test]
    fn a_startup_input_replaces_the_mode_default_source() {
        let scratch = Scratch::new("mode-input");
        let input = scratch.source("sample.cs", "class C { }\n");
        let workbench = started_workbench(&["--mode", "csharp", "--input", &input]);
        // The mode switch loads its corpus example through the same transition the
        // top-bar button uses; the requested input is applied after it, so a
        // demonstration's own file is what the pane actually analyses.
        assert_eq!(workbench.mode, WorkbenchMode::CSharp);
        assert_eq!(workbench.pane, Pane::Tokens);
        assert_eq!(workbench.input, "class C { }\n");
        assert_eq!(workbench.selected_csharp_example, Some(0));
        // The corpus labels belong to the fixture the corpus ships, so replacing the
        // input with a caller's file detaches them, exactly as an edit does.
        assert!(!workbench.csharp_metadata_matches_source);
    }

    #[test]
    fn a_startup_input_without_a_csharp_mode_keeps_the_grammar_defaults_alone() {
        let scratch = Scratch::new("grammar-input");
        let input = scratch.source("sample.paren", "((()))");
        let workbench = started_workbench(&["--input", &input]);
        assert_eq!(workbench.mode, WorkbenchMode::Grammar);
        assert_eq!(workbench.input, "((()))");
        // No mode switch happened, so the corpus metadata was never attached and the
        // detaching assignment above cannot misreport a fixture association.
        assert!(!workbench.csharp_metadata_matches_source);
    }

    #[test]
    fn a_pane_the_selected_mode_does_not_render_falls_back_to_the_mode_default() {
        let mut workbench = Workbench::default();
        workbench.apply_startup(&Startup {
            mode: Some(WorkbenchMode::StateMachine),
            pane: Some(Pane::StructuralQuery),
            ..Startup::default()
        });
        assert_eq!(workbench.mode, WorkbenchMode::StateMachine);
        assert_eq!(workbench.pane, Pane::StateMachine);
        assert!(workbench.input.contains("machine "));
        // The state-machine mode has exactly one view, so an accepted `--pane`
        // spelling from another mode must not leave a pane with no matching view.
        let mut grammar_workbench = Workbench::default();
        grammar_workbench.apply_startup(&Startup {
            pane: Some(Pane::Captures),
            ..Startup::default()
        });
        assert_eq!(grammar_workbench.pane, Pane::Pilot);
    }

    fn two_embedding_structural_view() -> StructuralQueryViewModel {
        let embedding = |ordinal: usize| structural_query::Embedding {
            id: EmbeddingId {
                document_revision: 1,
                query_revision: 1,
                ordinal,
            },
            root: structural_query::TargetNodeId {
                document_revision: 1,
                index: ordinal,
            },
            root_kind: "Member".into(),
            root_span: Some(TargetSpan { start: 0, end: 8 }),
            matched_nodes: vec![structural_query::MatchedPatternNode {
                occurrence: PatternOccurrenceId {
                    query_revision: 1,
                    ordinal: 0,
                },
                target: structural_query::TargetNodeId {
                    document_revision: 1,
                    index: ordinal,
                },
                kind: "Member".into(),
                span: Some(TargetSpan { start: 0, end: 8 }),
            }],
            captures: Vec::new(),
        };
        let embeddings = vec![embedding(0), embedding(1)];
        StructuralQueryViewModel {
            document_revision: 1,
            query_revision: 1,
            status: StructuralQueryStatus::Matches { count: 2 },
            display_order: embeddings.iter().map(|embedding| embedding.id).collect(),
            embeddings,
        }
    }

    /// Renders `contents` headlessly and counts the error-coloured rect strokes
    /// egui's duplicate-ID diagnostic paints when two different rects claim one
    /// widget `Id` in one pass. Those strokes are exactly what the red `A69B`
    /// annotations in a captured frame were, so counting them is the observable
    /// the structural-query pane must keep at zero.
    fn id_clash_warning_strokes(mut contents: impl FnMut(&mut egui::Ui)) -> usize {
        let ctx = egui::Context::default();
        let error_color = ctx.global_style().visuals.error_fg_color;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| contents(ui));
        let strokes = output
            .shapes
            .iter()
            .filter(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(rect) if rect.stroke.color == error_color)
            })
            .count();
        // This harness rasterizes nothing; declare the font-atlas uploads handled
        // so `TexturesDelta::drop`'s debug assertion does not fire on the frame.
        output.textures_delta.clear();
        strokes
    }

    #[test]
    fn the_duplicate_id_detector_used_below_actually_fires_on_a_clash() {
        // Two sibling group children without an id scope share the parent's
        // stable `Ui::id()`, so the identically titled CollapsingHeaders resolve
        // to one persistent Id — the pattern that produced the red duplicate-ID
        // diagnostic. If this probe ever stops firing, the next test asserts
        // nothing and has to be rethought rather than trusted.
        let strokes = id_clash_warning_strokes(|ui| {
            for label in ["a", "b"] {
                ui.group(|ui| {
                    ui.collapsing("Probe header", |ui| {
                        ui.label(label);
                    });
                });
            }
        });
        assert_eq!(
            strokes, 2,
            "one clash must paint the previous and the clashing rect"
        );
    }

    #[test]
    fn structural_query_embedding_groups_keep_their_own_widget_identities() {
        // Before each embedding group got a `push_id` keyed by its `EmbeddingId`,
        // both groups' "Matched pattern occurrences → target nodes" headers were
        // the same `Id`: the diagnostic fired and `CollapsingState` shared one
        // open/closed toggle across embeddings.
        let view = two_embedding_structural_view();
        let strokes = id_clash_warning_strokes(|ui| {
            let action = show_structural_query(&mut *ui, &view, None, None, None, None);
            assert!(action.is_none());
        });
        assert_eq!(strokes, 0, "embedding groups must not share widget ids");
    }
}
