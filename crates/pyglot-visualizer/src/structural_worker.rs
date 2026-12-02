use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
};

use pyglot::{lex::GlobalScannerPlan, lexer_source, parser::ParserPlan};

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

struct WorkerShared {
    pending: Mutex<PendingWork>,
    work_ready: Condvar,
    latest_document_revision: AtomicU64,
    latest_query_revision: AtomicU64,
    /// At most one result snapshot is retained; newer complete results replace
    /// stale ones if the UI has not polled between frames.
    latest_result: Mutex<Option<StructuralQueryViewModel>>,
}

impl WorkerShared {
    fn publish_rebuild(&self, request: RebuildRequest) {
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

    fn publish_query(&self, request: QueryRequest) {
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

    fn invalidate_query(&self, document_revision: u64, query_revision: u64) {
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
    }

    fn take_latest_result(&self) -> Option<StructuralQueryViewModel> {
        self.latest_result
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }

    fn publish_result(&self, result: StructuralQueryViewModel) {
        *self
            .latest_result
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(result);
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
            }
            if let Some(query) = pending_query.take() {
                if query.document_revision == document_revision
                    && self.latest_document_revision.load(Ordering::Acquire) == document_revision
                    && self.latest_query_revision.load(Ordering::Acquire) == query.query_revision
                {
                    return NextAction::Evaluate(query);
                }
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

/// One opt-in worker owns the borrowed plan and its document on the same thread.
/// Its mailbox coalesces pending edits, and no UI callback waits for parser
/// construction, document parsing, query execution, or worker shutdown.
pub(crate) struct StructuralQueryWorker {
    shared: Arc<WorkerShared>,
    _thread: Option<JoinHandle<()>>,
}

impl StructuralQueryWorker {
    pub(crate) fn new() -> Result<Self, String> {
        let shared = Arc::new(WorkerShared {
            pending: Mutex::new(PendingWork::default()),
            work_ready: Condvar::new(),
            latest_document_revision: AtomicU64::new(0),
            latest_query_revision: AtomicU64::new(0),
            latest_result: Mutex::new(None),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("pyglot-structural-query".into())
            .spawn(move || run_worker(worker_shared))
            .map_err(|error| format!("could not start structural-query worker: {error}"))?;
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
        self.shared.shutdown();
        // Dropping the handle detaches; the UI never joins behind in-flight
        // bounded query work or a source rebuild.
        self._thread.take();
    }
}

fn run_worker(shared: Arc<WorkerShared>) {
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
        return match shared.next_action(request.document_revision, None) {
            NextAction::Rebuild(request) => WorkerExit::Rebuild(request),
            NextAction::Shutdown => WorkerExit::Shutdown,
            NextAction::Evaluate(_) => {
                unreachable!("query update cannot supersede a stale document")
            }
        };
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
        return match shared.next_action(request.document_revision, None) {
            NextAction::Rebuild(request) => WorkerExit::Rebuild(request),
            NextAction::Shutdown => WorkerExit::Shutdown,
            NextAction::Evaluate(_) => {
                unreachable!("query update cannot supersede a stale document")
            }
        };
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

    fn shared() -> WorkerShared {
        WorkerShared {
            pending: Mutex::new(PendingWork::default()),
            work_ready: Condvar::new(),
            latest_document_revision: AtomicU64::new(0),
            latest_query_revision: AtomicU64::new(0),
            latest_result: Mutex::new(None),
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
}
