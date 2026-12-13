# Pyglot Examples

This repository contains standalone, public-facing examples that consume Pyglot as an external dependency. Keep examples independently buildable, based on conventional public parsing problems, and within the documented public API. Do not copy examples between this repository and the canonical library; link to a library-owned example when it already demonstrates the same behavior.

## Implementation-language convention

Prefer Rust for substantive implementation, reusable language analysis, and source-backed editor tooling. Keep language recognition and analysis in shared Rust code rather than duplicating it in editor languages. Use Lua for Neovim-specific setup, filetype registration, buffer lifecycle, diagnostics, extmarks, and lightweight presentation. Avoid Vimscript for modern Neovim work unless a concrete compatibility or technical requirement justifies it. A public example may use another ecosystem when that is itself the point of the demonstration.

## Technical figure ownership

Editable Typst figures are owned per repository according to what a figure illustrates.
This repository owns application-specific illustrations — visualizer and editor
architecture, tutorials, observed-derivation views and external-consumer workflows —
registered under `design/`, and the Kaleidoscope tutorial figures under `crates/`.
Pyglot's public fundamental architecture, algorithms, implementation contracts,
representation boundaries and API illustrations belong to the `pyglot` core repository
(`docs/figures/`); language-specific illustrations belong to `pyglot-languages`;
potentially original or reserved research, unpublished candidate mechanisms and private
experiments default to `nonpublic research repository`. Disclosure eligibility stays unresolved until
classified; never introduce private-repository references into public documentation.

The shared component toolkit `design/techdoc-components.typ` is a copy-only vendored copy
of the core repository's canonical toolkit: refresh it by re-copying the canonical source,
never by local edits. Classify new figures by content, not by convenience. The full
convention is recorded in the core repository's `AGENTS.md` and `docs/figures/README.md`.

## Semantic commentary

Maintain sufficient semantic and algorithmic commentary throughout complex implementations. Explain conceptual operations, semantic phases, motivation, invariants and correctness constraints rather than narrating mechanical code operations. The conceptual meaning of an algorithm should be understandable without reverse-engineering individual assignments, loops and data structures. Apply this to new implementations and to existing algorithms when substantially modifying them; comment density follows semantic complexity, not line count.

Preserve substantive implementation understanding while it is available: before completing a subfeature, handing work to another agent, retiring a workspace, or losing the working context, capture algorithmic intent, representation choices, subtle invariants, correctness constraints, counterexamples, and important negative knowledge where a future maintainer could not cheaply reconstruct them. The scope covers all substantial work of the session's lifetime, not only the current campaign, including knowledge recovered from worker reports and design evidence. Verify recovered understanding against the current implementation before writing it down; comments state current semantics only, established guarantees stay distinguishable from hypotheses, and public/private knowledge boundaries apply. This is preservation at subfeature checkpoints, not a mechanical repository-wide pass, and it must not interrupt productive implementation.

A worker's completion report names where that preserved knowledge now lives: the
implementation comments and contracts, and the canonical documentation, design,
research or test owner updated, with paths and the change ids carrying the update,
or an explicit statement that nothing needed recording and why. Knowledge that is
merely understood, or merely narrated in the report, is unpreserved: a report is a
pointer to preservation, never the preservation itself.

Proxy metrics are not evidence of any of this. Comment counts, comment-to-code
ratios, documentation line counts, coverage percentages and files-touched totals
must not be used as review or completion substitutes, targets or incentives; they
reward padding and penalise the concise statement of a hard invariant. Review reads
content: whether a capable maintainer learns the invariant, the semantic phase, the
identity domain, the rejected simplification and the limitation, and where the
executable evidence lives.

## Checks

From the workspace root:

```sh
cargo fmt --all -- --check
cargo test --locked --workspace
cargo run --locked -p calculator -- "2 + 3 * 4"
cargo run --locked -p convergence -- crates/convergence/fixtures/assignment.pyglot
```

Kaleidoscope is a standalone package with its own lockfile and is not a workspace member, so the
workspace run above does not include it; run its suite separately:

```sh
cd crates/kaleidoscope && cargo test --locked
```

Keep the lockfile in sync with the pinned Pyglot Git revision and run the suite against the current public implementation before changing examples.

## Development and integration workflow

- Use `draft` as the development and integration branch.
- Develop independently where appropriate.
- Integrate useful, coherent, reviewed and sufficiently verified development
  increments regularly, even when the overall feature is not yet complete.
  Continue subsequent development after integration. Maintain an advancing
  common development branch containing the best coherent current
  implementation. Verify the combined state after each integration. The
  coordinator is responsible for integration, not the user. Distinguish
  integration readiness, feature completeness and release readiness.
- Prefer linear history and fast-forward integration where practical.
  Use merges when required to preserve meaningful history.
- Validate the integrated development revision, including relevant
  tests and cross-repository compatibility checks.
- Keep `main` as the accepted, validated project baseline.
- Promotion from `draft` to `main` is a separate, deliberate
  operation, not an automatic consequence of development integration.
- Do not rewrite published history or bypass branch protection.

## Publication boundary

The publication rules apply to every local development bookmark. Agents
never publish, by any mechanism, on any bookmark: work ends at a local commit on
the development bookmark, followed by a receipt naming the bookmark, the current
remote revision and the proposed local revision. The user performs every push and
every promotion. These rules apply independently of any external workflow configuration.

### API composition policy

Compose Pyglot's supported semantic primitives; prefer the native frontend and reusable high-level helpers when they fit, but do not replicate generation, acquisition, artifact validation or structural semantics in applications. Repeated workarounds indicate a core API gap to correct at its owner. Keep genuine independent conformance oracles independent. Maintain runnable examples against explicit compatible revisions, and route application/language-specific policy to this repository rather than core.
 Prefer deep modules and meaningful capability boundaries over maximal decomposition; composability does not require public internals or speculative extensibility.
## Engineering practices

### Implementation quality

- Add semantic comments near non-obvious implementation details
  to explain reasoning, invariants, assumptions, algorithmic
  choices, correctness conditions and subtle interactions.
- Match comment density to conceptual complexity. Explain complex
  algorithms within their implementation, not just in introductory
  documentation. Avoid narrating obvious operations or repeating
  what the code already expresses. Keep comments accurate.
- Prefer simple, maintainable designs. Introduce abstractions,
  dependencies and infrastructure only for justified needs.
- Architectural improvement belongs at the actual semantic owner: when a
  needed capability is missing, repair the implementation that owns the
  data and invariants (in core, where core owns them) rather than adding
  surrounding wrappers or recomputing semantics in editor or application
  layers; repeated consumer-side workarounds are evidence the owner's
  interface is the defect.
- Keep repositories curated. Remove obsolete implementations,
  redundant files and superseded documentation. Preserve valuable
  knowledge and evidence, not unnecessary artifacts or exact
  historical implementations.
- Extract, improve and consolidate useful portions of existing work.
  Extend canonical implementations and documentation rather than
  creating competing versions.
- Do not confuse redundant production implementations with independent
  verification implementations. Handwritten oracles (for example the
  handwritten meta-lexer kept independent of the generated front end),
  generated-versus-handwritten differential pairs and reference fallback
  paths are evidence, not duplication; before consolidating implementations,
  assess which semantics and failure modes the independent counterpart
  actually verifies, and never make an oracle depend on the implementation
  it verifies merely to remove apparent duplication.

### Feature completion, documentation and discoverability

Implementation, verification, documentation, examples and discoverability are
integral parts of feature completion, not a later phase.

- For meaningful features and independently usable subfeatures, update the
  applicable user-facing, API, CLI, configuration and architectural
  documentation: what the feature does, how to use it, when it is
  appropriate, and its limitations.
- Provide representative runnable examples or practical usage workflows
  where appropriate, preferably executable and covered by regression tests
  so documented behavior cannot go stale. Add diagrams or figures only where
  they materially improve understanding; prefer editable Typst sources for
  authored figures, reusing this repository's existing Typst rendering
  infrastructure. Never commit generated figure renderings (SVG, PNG, PDF)
  or generated-output branches; commit figure sources, rendering scripts and
  dependency specifications, and generate outputs into ignored build
  directories. Persistent hosted-figure infrastructure is a deferred
  post-promotion task.
- Document important assumptions, invariants, trade-offs, design rationale
  and unresolved issues in the owning design documentation.
- Keep capabilities discoverable from the README, documentation index and
  tutorials. Maintain a capability overview distinguishing implemented,
  integrated, verified, experimental and planned functionality.
- Keep documentation proportional to the change; extend existing canonical
  documentation and tutorials instead of creating redundant new documents.
  Close significant documentation gaps in existing functionality
  retrospectively at integration milestones.
- For research and performance work, preserve reproducible experiments,
  commands, environment information, results and primary literature
  references.
- For grammar-driven demonstrations, document syntax, semantics, supported
  cases, limitations and representative grammar/input examples; keep the
  example's demonstrated behavior distinguishable from aspirational claims.

Editor and development-infrastructure specifics:

- Document user-facing commands, keybindings, configuration options,
  prerequisites and practical workflows.
- For workspace restoration and agent integration, explain persistence
  behavior, identity preservation, recovery procedures, limitations and
  failure handling.
- For language workflows, distinguish configured capabilities from
  functionality actually verified through representative editing,
  navigation, formatting, debugging or testing operations.
- Maintain a concise, discoverable everyday user guide.

### Supplied knowledge and designs

Treat supplied research, brainstorming results, technical supplements,
implementation proposals, algorithms, documentation drafts, examples and
experimental evidence as substantive engineering inputs. Read and reuse them
instead of repeating the research or reconstructing developed proposals. When
delegating, transfer the concrete knowledge, design details, code, examples,
constraints and acceptance criteria to the implementing worker instead of
reducing a rich proposal to an abstract assignment. Preserve useful supplied
knowledge, including research candidates and negative results that are not
immediately implemented, in their canonical owner. Supplied designs may be
corrected or improved based on source evidence, implementation experience or
better alternatives; distinguish established requirements from exploratory
proposals.

### Continuity across compaction and replacement

Context compaction, worker retirement, session replacement and archiving of supplied
material do not cancel outstanding accepted work, and an archived package is
transport, never evidence that its requested functionality shipped. Before moving
past a substantial checkpoint or archiving material, keep genuinely outstanding
accepted work discoverable through the durable task/roadmap mechanism, with its
design path, dependencies, evidence and completion criterion. After any context
loss, recover from the durable roadmap/inbox state, live worker/workspace state and
the actual integrated revisions, and reread the relevant original design sections and
executable evidence before new dispatch or completion decisions — focused on the
active milestone, not a historical-corpus rescan. Green tests, a documentation
commit, a worker report or an archive alone do not close a broader milestone.
Canonical rule: the assistant-context delegation and live-steering operations doc,
"Continuity across compaction and replacement".

### Research integrity and disclosure

Canonical rule: the shared evidence-and-experiment doctrine, "Auditability of
substantive technical claims" and "Disclosure is separate from correctness".
Locally enforceable:

- Label definitions, established results, own derivations (with open proof
  obligations), conjectures, design hypotheses, source observations and
  executed evidence as such in code comments, docs, commit bodies and
  figures; carry notation, assumptions, scope and open obligations across
  handoffs and compaction; before treating a model result as a production
  correctness invariant, demonstrate native correspondence; correct
  overstrong inherited claims at the canonical owner — inherited
  contributions are not exempt.
- New research mechanisms and their revealing assets (proofs, conjectures,
  alternative algorithms, revealing figures, experiments) belong to the
  authorized nonpublic research owner until explicit maintainer publication
  authorization; proven does not mean approved, and pushing a public draft
  is not publication authorization. Ordinary public contracts and examples
  may cover already-authorized behavior only.
- Prefer durable queued contributions consumed at integration checkpoints;
  interrupt running work only for consequential current divergence, risk or
  a concrete blocker.
- Substantial algorithms — including in experimental code — get precise
  scientific credit in the implementing module documentation: primary
  literature with authors, year, venue, stable DOI and the relevant
  section/theorem, the verified correspondence class (faithful, adapted,
  inspired, reference-use) with differences and open obligations; similar
  terminology or results prove neither implementation nor originality.
  Canonical: implementation-quality doctrine, "Scientific attribution and
  literature correspondence".

### Commits

- Organize commits into coherent, reasonably sized engineering
  units. Complete the associated implementation, testing, review,
  corrections and documentation before finalizing each unit.
- Avoid microcommits for intermediate attempts or minor corrections
  belonging to the same unfinished change. Avoid oversized commits
  combining unrelated changes.
- Use Conventional Commits with an informative summary line,
  a blank line and a substantive bullet-point body.
  Trivial changes may use a summary line alone.
- Explain important changes, motivation, design decisions,
  correctness properties, verification and limitations where
  relevant. Avoid boilerplate.

### Integration and workspace lifecycle

- Parallel implementation uses a workspace of this repository's canonical colocated
  checkout rather than a second clone: `jj workspace add <destination> --name
  <worker> -r <base>`, with the base the work starts from named in the assignment.
  Workspaces share one store, so every change, change id and bookmark is visible to
  the coordinator without a fetch and integration stays a local bookmark move plus
  verification of the combined tree.
- Verify shared-store identity before accepting an implementation location:
  `jj workspace list` in this repository, and `git -C <destination>
  rev-parse --git-common-dir` resolving to this repository's own git directory. A
  directory failing the check is an independent repository needing explicit
  reconciliation, not a workspace.
- A shared store shares history and bookmarks: a workspace gives a separate working
  copy, not write isolation or authority. Write scope is claimed explicitly, and one
  worker's history rewrite is visible from every workspace.
- An independent clone is exceptional and never an implicit implementation
  repository: record its purpose, the route by which its commits reach the
  development bookmark, and what removes it once preserved. Mechanisms that genuinely
  fit better (another machine, another filesystem, container checkouts) remain
  supported under the same recording duty.
- Integration accepts knowledge as well as behaviour: semantic commentary and
  canonical knowledge preservation are assessed alongside correctness, behavioural
  tests, performance, dependency compatibility and repository hygiene, and missing
  knowledge is corrected before integration or assigned explicitly rather than
  absorbed silently. Green tests are not completion.
- Retire a workspace only after its content is demonstrably preserved on the
  development bookmark, or explicitly abandoned with a recorded rationale, with
  untracked campaign evidence and unique changes accounted for first.
- Coordinators own integration ordering, dependency coordination,
  conflict resolution and combined verification, including verifying the
  combined implementation, documentation and examples after each
  integration.
- Resolve outstanding development work by integrating useful changes or
  discarding superseded, redundant or unsuccessful implementations.
  Preserve valuable findings, including negative research results, in
  their appropriate canonical documentation and tests. Do not retain
  obsolete branches, bookmarks, workspaces, clones or recovery artifacts
  by default. Temporary retention requires a concrete purpose and an
  explicit removal condition or deadline. Review and remove temporary
  development artifacts once their purpose has been fulfilled. The
  coordinator is responsible for completing this cleanup as part of
  integration, while preserving unique useful work and respecting
  existing safeguards.
- Reconcile retained workspaces after history rewriting before
  resuming work.

### Test-suite performance

Test-suite performance is part of implementation quality. Keep the normal
build and test feedback cycle fast. Measure test execution and compilation
costs when introducing substantial tests or noticing slow verification.
Investigate disproportionate costs rather than allowing them to accumulate.
Prefer small discriminating fixtures, shared immutable preparation,
deterministic operation-count assertions and inexpensive boundary tests.
Separate genuinely expensive stress tests, exhaustive experiments and
benchmarks from the frequent development test suite, while retaining
documented execution and appropriate verification coverage. Never improve
test performance by silently weakening correctness assertions or removing
valuable coverage.

### Technical communication

Source code, technical documentation and commit descriptions should
communicate substantive engineering knowledge: algorithms, semantics,
architectural decisions, invariants, motivation, verification, limitations
and usage. Keep internal coordination, administrative classifications,
publication-approval procedures and temporary workspace references out of
public-facing technical material. Preserve necessary operational policies in
their appropriate instruction or workflow documentation.

### Execution and verification

- Execute substantial work packages autonomously, including
  implementation, testing, review, correction and integration.
- Prioritize engineering progress and the user's time. Minimize
  unnecessary user intervention and consolidate commands and
  repetitive procedures where practical.
- Escalate genuine blockers and consequential decisions rather
  than routine implementation choices.
- Keep disposable experiments, review exports and generated
  artifacts outside tracked repository content unless justified.
- Verify correctness, repository boundaries and unintended changes
  before finalizing or integrating commits.
- Distinguish verified results from assumptions and unverified
  claims. Report remaining limitations.

### Publication authority

- Agents may implement, review, integrate and commit locally.
- Never push or otherwise publish repository changes remotely,
  directly or indirectly, regardless of repository visibility,
  branch name or whether the operation is fast-forward.
  Publication belongs exclusively to the user.
- Do not rewrite finalized history without explicit user
  authorization. Refining unfinished working changes and
  coordinated integration through new commits are permitted.
