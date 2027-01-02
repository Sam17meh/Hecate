# HECATE architecture

HECATE is a modular Rust CLI application. Deterministic repository access and analysis produce typed evidence; discovery and planning use that evidence to create heuristic recommendations. The native agent runtime uses a mock provider in tests or a configurable OpenAI-compatible Chat Completions provider during proposal generation to request explicitly registered read-only tools. The runtime does not have a general-purpose agent command.

## Guided contribution

`src/cli/guided.rs` handles the two-argument shortcut and `start`. The home menu dispatches the same command. One discovery report supplies the selected PlanReview, its opportunity assessment and the plan transferred to workspace creation. The brief and technical views use the same evidence. The activity and relevance checks run before any new workspace preview.

Start offers receipt-verified resume for a matching issue scope and base commit. Resume keeps the approved plan and checks current readiness through `guided_issue` before sending data for generation and before interactive approval of either proposal type. The fresh assessment does not replace the saved plan or reconstruct its original live provenance. Changes to timestamps, comments or labels alone do not invalidate a workspace. The current decision, repository and issue identity, title, full issue description, interpretation, locations, change justifications and revision must still support continuing. The saved plan binds the complete description with SHA-256 even though it displays only an excerpt. Older plans without this digest require fresh preparation in a separate directory. Guided and resumed generation require typing `generate` after the disclosure. For new work, the home menu’s Contribute → Generate route and `contribute --generate` combine disclosure with preparation confirmation. Both presentation modes share the same validator, plan scope check, complete preview, one-use approval, application and verification.

## Activity and relevance checks

`application::guided_issue` retrieves one issue, including closed issues, and uses the same analysis and discovery pipeline as the repository-wide commands. A failed single-issue lookup stops with a recovery message. Only repository-wide discovery and planning enumerate open issues. Interactive Discover refreshes the selected issue before preparation and stops if its snapshot changed.

[GitHub acquisition](../src/github/activity.rs) checks the [issue timeline](https://docs.github.com/en/rest/issues/timeline), issue comments, [pull requests](https://docs.github.com/en/rest/pulls/pulls) and [commits](https://docs.github.com/en/rest/commits/commits). It checks up to three pages of open PRs and two pages each of timeline events and comments, with 100 rows per page. A full last page leaves coverage uncertain. Closed PRs are sampled by update time (100), with separate lookups for missing same-repository timeline links. When at least two specific terms remain, a separate repository PR title search joins up to three of the longest terms with `OR` (two pages of 100 hits). Category words such as BUG and FEATURE are excluded. Technical details show the query, page count, reported total and distinct hits. A single shared term alone does not trigger a separate PR lookup. Search hits that share multiple terms or mention the issue and timeline references are checked against the PR lists. Missing, newer or conflicting leads trigger individual PR lookups. Incomplete searches and unresolved state prevent progression. GitHub may omit records from all endpoints. Up to three selected PRs receive commit checks. If a direct reference or timeline-linked PR misses this cutoff, coverage remains incomplete and preparation pauses. Changed-file calls are reserved for cases with an implementation lead, a timeline link or a reference to the issue. Missing-detail lookups and enrichment share one ordering. Direct issue references in titles and bodies come first, followed by timeline links and distinctive title overlap. Recent history covers up to 30 commits at the analyzed revision and up to 10 for the unique implementation file identified by the same plan used for readiness. With no credible path or several distinct credible files, HECATE skips the file-specific request and pauses preparation. These samples cannot exclude other work. Discussion coverage consists of issue comments and cross-references, without a separate GitHub Discussions search.

[Readiness](../src/intelligence/readiness.rs) uses one in-memory decision for the brief and detailed views. It recognizes explicit fix or closing statements for the exact issue, distinctive descriptions of the same behavior (ignoring a leading `[BUG]` category) and relevant commit messages. A cross-reference, even with a shared file, or a partial title match can appear as a possible match without establishing competing work. An open match warns about duplicate work, a merged match warrants checking for a prior fix, and a closed unmerged attempt alone leaves the issue eligible. The PR record supplies current state even when the issue timestamp is older. Labels, assignees, comment wording and author association can signal a reason to pause. An explicit later withdrawal by the same contributor can release their claim. GitHub account IDs take precedence over logins. Login comparison is used only when both IDs are absent. A clear project-team reopening can supersede earlier holds. A different contributor, ambiguous wording, missing identity or unclear timing cannot release a claim by inference. Age alone does not clear a hold. These heuristics cannot authenticate maintainer intent or prove resolution.

Lexical matches stay hints. Direct references, imports and relationships can be investigation leads. An implementation path requires an exact identifier tied to behavioral wording in the report, a complete parse with an unambiguous declaration and source range, and no conflicting path for that identifier. Limited language support can still yield a complete parse of an individual file. The check is conservative for reports without code names and uses English wording. Truncated candidate evidence, incomplete inventory, unavailable or conflicting assessments and acquisition gaps can prevent preparation. Discovery rankings, stored plan schema, patch scope and approval checks remain independent. Activity records are transient and are never a patch authorization.

### GitHub request budget

Each guided investigation uses a fresh client. Successful JSON reads are reused by exact URL within that client, with a 64-entry, 56 MiB memory ceiling. The ceiling accommodates three initial JSON responses of up to 8 MiB and the 32 MiB activity budget. Reading a cached response still respects the caller's byte limit. Archive reuse is keyed by repository and commit. New and resumed contributions share one five-minute freshness window measured from the start of a successful investigation using a monotonic clock. No freshness state is persisted. Generation, approval and the return from the approval prompt require a current assessment. Expiry triggers a new investigation with its own existing request limits. Failures do not renew the window.

| Stage | REST requests |
|---|---:|
| Repository metadata, default branch commit and single issue | 3 core |
| Commit-pinned archive on a cache miss | 0–1 core |
| Issue timeline and linked issues embedded in it | 1–2 core |
| Open and recently closed PR lists | 1–3 open + 1 closed core |
| Independent PR title search | 0–2 search |
| Current PR details missing from lists or inconsistent with other records | 1 core per distinct unresolved PR, within the shared cap |
| Comments | 0 when distinct complete timeline comments agree with the issue count, otherwise up to 2 core |
| Selected PR commits and changed files | 0–3 core each |
| Recent history and optional focused file history | 1–2 core |
| Classification, plan, preview and approval of a new workspace | 0 |

The activity rows together share a 20-request ceiling. A cold guided run therefore starts at most 24 logical REST calls, excluding HTTP redirects and separate Git transport. The [counting fixture](../src/github/efficiency_tests.rs) expects **11 requests**. It uses four initial core calls, one timeline page containing the complete discussion, one open and one closed page, one search page, one linked PR's commit and file checks, and one recent-history call. The list already includes the current linked PR. No file is individually identified. Reusing the pinned archive saves one call. Interactive Discover uses its existing repository report and rechecks repository identity and public visibility with a fresh client before refreshing the selected issue and activity. Repository-wide listing is separately bounded to 1,000 pages, 10,000 issues and 64 MiB.

Quota observations are process-local. Core and search have separate primary budgets. The client checks quota before network access and checks the minimum remaining activity budget before starting that phase. Secondary limits pause both resources. There is no quota polling, automatic retry or background wait. A missing header leaves the estimate uncertain. The server may account for redirects or other applications sharing the same credentials or network.

## Components

| Component | Responsibility |
|---|---|
| `src/main.rs`, `src/cli.rs` | Minimal executable entry point; Clap command parsing, workflow selection, terminal prompts, and report rendering. |
| `src/application.rs` | Orchestrates inspection, analysis, discovery, and issue planning. |
| `src/inspection/` | Bounded, deterministic local repository inventory: file roles, language-extension detections, nested ecosystem manifest evidence, and visible directory/file exclusions. Detection is separate from structural analyzer support. |
| `src/analysis/` | Shared language identifiers, capability levels, analyzer contract, compile-time registry, structural result model and borrowed query index, and syntax adapters for registered structural languages; Go remains detection-only. |
| `src/github.rs` | Parses public GitHub targets; retrieves repository metadata, commit, source archives, and paginated open issues; filters pull requests; caches commit-pinned archives. |
| `src/discovery.rs` | Maps issue text to candidate files/symbols using deterministic text and repository relationships, then calculates an explainable heuristic ranking. |
| `src/planning.rs` | Builds a structured plan using issue metadata, legacy discovery matches, bounded structural evidence, explicit relationships, Rust test-gap signals, and relevant Markdown excerpts. It serializes a change-justification map without proposing edits. |
| `src/workspace.rs` | Requires approval to create a dedicated clone/issue branch, stores versioned plan and manifest metadata, and revalidates prepared workspaces. |
| `src/agent/` | Provider-independent request/response types, mock and OpenAI-compatible providers, runtime loop, session state, tool definitions/registry/policies, and prepared-workspace readers. |
| `src/agent/patch.rs`, `src/agent/patch_validation.rs` | Untrusted typed replace/create proposals and read-only validation against prepared workspace identity; calculates results and preview in memory without applying changes. |
| `src/agent/patch_approval.rs` | Interactive, full-hash confirmation and private, non-serializable, one-use `ApprovedPatch` bound to the validated patch and retained workspace context. |
| `src/agent/patch_application.rs` | Controlled application API that consumes `ApprovedPatch`, stages results and backups, verifies them, applies per-file changes, verifies outputs, and attempts reverse-order rollback with structured recovery reporting. It is not an agent tool. |
| `src/contribution_cli.rs` | Bounded proposal input and single-process orchestration of validation, review, approval, application, and result reporting. |
| `src/agent/proposal_generation.rs` | Runs the native runtime against a prepared contribution context, bounds plan and proposal content, and strictly parses model output into an untrusted `PatchProposal`. |

The compile-time registry provides structural adapters for Rust, Python, Java, JavaScript, TypeScript, C, C++, C#, PHP, Ruby, Kotlin, Swift, Dart, Shell, Lua, Scala, and R. Go remains deferred and detection-only. Inventory detection remains separate from structural capability. Rust delegates to its existing module, dependency, symbol, import, architecture, test-gap, and finding functions; its legacy typed results and Rust-specific report sections remain intact. Python retains its established parser and behavior. The other fifteen adapters use Tree-sitter grammar crates with the existing runtime and only inventoried, language-matched files. They project syntax ranges, common declarations/scopes, and selected imports/module references. JavaScript/TypeScript, managed-language, and language-specific details preserve available parameter, return-type, modifier, export, and base-type syntax where the grammar mapping recognizes it. Every non-Rust/Python adapter remains explicitly `Partial`: constructs and metadata are not exhaustive, parse recovery varies by grammar, and imports are not resolved. In particular, annotations, visibility rules, language-specific package/module relationships, inheritance, extension/given semantics, shell include forms, and C/C++ declarators are incomplete. The Shell adapter uses the Bash grammar for `.sh` and `.bash`; `.zsh` is explicitly not parsed by that grammar. Repository-intelligence capability is unsupported for every added language. Ambiguous `.h` inventory entries are not attributed to C or C++ unless the inventory identifies one language; they remain `NotParsed` with a diagnostic.

The current syntax projections are intentionally uneven and incomplete. This table describes the useful constructs the adapters recognize today; it is not a completeness claim.

| Language | Structural status | Current projection highlights and material gaps |
|---|---|---|
| Rust | Partial | Existing Rust module, dependency, symbol, import, architecture, test-gap, and finding pipeline plus shared structural projection; semantic and heuristic limits remain. |
| Python | Supported | Existing Python structural parser and its established declarations, scopes, imports, parameters, and diagnostics; no repository-intelligence layer. |
| Java | Partial | Packages/imports, classes/interfaces/enums/records, methods/constructors, parameters, return syntax, modifiers, and base clauses; annotation extraction and complete nested-type semantics are absent. |
| JavaScript | Partial | Imports, exports, classes, methods, functions, parameters, async syntax, and lexical scopes; inferred/dynamic types and complete variable binding semantics are absent. |
| TypeScript | Partial | JavaScript constructs plus interfaces/type aliases, type-only imports, parameter/return annotations, and base clauses; full TS/TSX typing and module resolution are absent. |
| C | Partial | Translation units/headers, includes, structs/enums, functions, and recognized parameter/return syntax; declarators, macros, typedef relationships, and linkage analysis are incomplete. |
| C++ | Partial | Translation units/headers, includes, namespaces, classes/structs/enums, methods, and base syntax; templates, overload identity, declarators, and macro expansion are incomplete. |
| C# | Partial | Namespaces, classes/interfaces/records/enums, methods/constructors/properties, using directives, parameters, and recognized modifiers/base syntax; attributes, partial-type merging, and full property/accessor semantics are absent. |
| PHP | Partial | Namespaces/imports, classes/traits/interfaces, functions/methods, parameters, return syntax, and modifiers; attributes, promoted-property semantics, and dynamic resolution are incomplete. |
| Ruby | Partial | Modules/classes, instance/singleton methods, `require` calls, and parameters; blocks, metaprogramming, mixin relationships, and visibility changes are incomplete. |
| Kotlin | Partial | Packages/imports, classes/objects/companions, functions/constructors, parameters, and some return annotations; extension receiver, annotations, and delegated/property semantics are incomplete. |
| Swift | Partial | Imports, protocols/structs/classes/extensions, initializers, methods, and parameter syntax; generic constraints, attributes, access control, and extension relationships are incomplete. |
| Dart | Partial | Imports, classes/mixins/extensions, functions/methods, parameters, and recognized type syntax; library/part relations, annotations, and accessor semantics are incomplete. |
| Shell | Partial | Bash functions and source/dot commands; `.zsh` is skipped, and shell scopes, dynamic command behavior, and dialect-specific constructs are not modeled. |
| Lua | Partial | Functions/local functions, top-level variable declarations, and `require` calls; table-based module/export conventions and lexical binding semantics are incomplete. |
| Scala | Partial | Package clauses, classes/objects/traits, methods, and selected given/extension syntax; indentation-sensitive constructs, modifiers, and type/implicit resolution are incomplete. |
| R | Partial | Function definitions, package-like clauses, and recognized `library`/`require`/`source` calls; namespace declarations and assignment-based binding/module patterns are incomplete. |

The complete capability matrix, including detection-only Go, is:

| Language | Detection | Structural | Repository intelligence |
|---|---|---|---|
| Rust | Supported | Partial | Partial |
| Python | Supported | Supported | Unsupported |
| Java | Supported | Partial | Unsupported |
| JavaScript | Supported | Partial | Unsupported |
| TypeScript | Supported | Partial | Unsupported |
| C | Supported | Partial | Unsupported |
| C++ | Supported | Partial | Unsupported |
| C# | Supported | Partial | Unsupported |
| PHP | Supported | Partial | Unsupported |
| Ruby | Supported | Partial | Unsupported |
| Kotlin | Supported | Partial | Unsupported |
| Swift | Supported | Partial | Unsupported |
| Dart | Supported | Partial | Unsupported |
| Shell | Supported | Partial | Unsupported |
| Lua | Supported | Partial | Unsupported |
| Scala | Supported | Partial | Unsupported |
| R | Supported | Partial | Unsupported |
| Go | Supported | Unsupported | Unsupported |

The CLI reports these three statuses separately for inventory languages. A registered grammar is not a claim of complete language understanding: `Partial` means a bounded syntax projection with known gaps. Rust's repository-intelligence status is `Partial` because its Rust-specific dependency/import analysis and discovery/test-gap evidence are implemented but incomplete and partly heuristic. Repository intelligence is `Unsupported` for Python and the fifteen additional analyzers. Discovery can still match issue references to indexed paths and declarations across languages. This bounded structural evidence adds no language-specific import resolution, test discovery, type checking or call graphs. Go is detection-only.

The added grammar crates are pinned through `Cargo.lock`, use the existing Tree-sitter runtime (no second runtime was introduced), and report MIT license metadata. The Kotlin grammar crate is `tree-sitter-kt`; its maintained-scope and dialect coverage are limited, so Kotlin remains partial. No grammar crate executes repository source. Dependency licenses are inventory metadata, not a legal compatibility determination.

The shared model represents files, declarations, symbols, scopes, imports, relationships, exact/line-precision source ranges, parse status, and stage-tagged diagnostics. Structural IDs include language, path, lexical identity, and syntax offsets and are sorted deterministically. Rust analysis remains confined to `.rs` files; foreign declarations are available through `RepositoryAnalysis.structural` and are not passed into Rust-only planning or agent symbol logic. Python limits are 1 MiB/file, 16 MiB aggregate, 10,000 files, 20,000 syntax nodes/file, 100,000 total nodes and parser callbacks, 128 lexical scopes, and 4,096 parameters/declaration. The Tree-sitter adapters use 1 MiB/file, 16 MiB aggregate, 10,000 files, 20,000 nodes/file, 100,000 nodes total, 100,000 parser callbacks, and 128 AST levels. Limit exhaustion is diagnosed and affected files are partial or not parsed. All adapters use the bounded inventory rather than traversing the repository themselves and revalidate path components against symlinks/reparse points before reads. No repository code is executed and analysis performs no network requests. Discovery retains its existing Rust-specific `CodeMatch` and ranking behavior, then adds bounded typed `StructuralEvidence` from one on-demand index per discovery batch. Exact path and identifier references are distinct from filename-token heuristics; declaration syntax does not establish issue causality. Explicit import and relationship records retain their recorded targets and ambiguous candidates without resolution or inference. Evidence includes language, path, IDs, source range, parse status, and whether evidence was truncated. Inventory-only paths are not presented as structurally analyzed. Milestone 7F.2B added structural evidence to discovery opportunities; it did not change CLI rendering or planning. The later 7F.3B planning work consumes the selected opportunity's existing matches and structural evidence and adds the CLI change-justification map. Milestone 7F.4C adds shared evidence terminology and per-language structural coverage to discovery and planning CLI reports. Coverage reports analyzer capability and inventory/parse states, not semantic understanding; uncertain-language exclusions remain repository-level and no overall percentage is reported. These reports do not affect ranking, plan serialization, or patch workflows. Inventory text-sample, traversal, exclusion, and warning limits remain as described below; their checks do not prove whole-file text or provide an OS sandbox.

`StructuralIndex` in `src/analysis/structural_index.rs` borrows these records and builds deterministic lookup maps to their positions. `RepositoryAnalysis::structural_index()` creates it on demand over the aggregated structural model and repository inventory; no borrowed index is stored inside `RepositoryAnalysis`. Index construction does not copy declarations, read source files, or parse source. Its separate coverage view combines analyzer capability, per-file parse status, and bounded inventory candidates, exclusions, and traversal warnings; inventory-only candidates are never represented as analyzed structural files. Structural diagnostics currently carry paths but not language IDs. The index attributes a diagnostic only when its exact path occurs in structural files for one language; collisions are exposed as ambiguous and paths with no structural file remain unassociated. Discovery consumes the index for supplemental evidence. Planning consumes the selected opportunity's existing legacy matches and structural evidence plus existing Rust test-gap signals; it does not rerun discovery, parse source, or build another structural analysis. The serialized, bounded change-justification map records candidate roles, provenance, parse/capability limitations, explicit unresolved or ambiguous targets, and heuristic test-path leads. It leaves legacy planned locations and Rust analysis fields intact. A complete parse status describes that parser's result for the file, not complete language or semantic understanding. An evidence-backed plan is not proof of correctness, causality, necessity, test relevance, or maintainer acceptance; candidates require human investigation. General cross-language test discovery, semantic resolution, and repository intelligence remain unsupported. See [ROADMAP.md](ROADMAP.md) for the 7F boundaries.

The current finding builder reports unresolved or ambiguous Rust imports, unresolved module declarations, and Rust parse errors. These findings are marked `NeedsValidation`; it is not a general bug detector. Test-gap analysis looks for a subset of direct Rust test calls and likewise does not establish that coverage is absent.

## Contribution intelligence contracts

Milestone 8A introduces internal, in-memory contracts in [src/intelligence.rs](../src/intelligence.rs). An `EvidenceId` compares the complete typed observation and its contribution snapshot by value. The snapshot records repository URL, commit, issue number, issue update time and a digest of the length-delimited issue title and body. Declaration observations retain language, structural ID, relative path, source range with its original precision, and recorded parse status. Plan lookups and patch operations can identify their specific artifact by digest. Evidence identity supports citation and deduplication. Correctness and relevance require separate assessment.

A `ContributionFinding` cites evidence and separately records claim support, impact and uncertainty. A `Recommendation` cites report-local findings and names a review action. The `IntelligenceReport` constructor validates references and snapshot membership, rejects duplicates and orders accepted entries deterministically. Each report admits up to 256 observations, 64 findings and 64 recommendations. Each finding or recommendation can cite up to 64 entries. Report and finding uncertainty lists each admit up to 32 entries. Missing evidence, ambiguity, truncation and unavailable legacy metadata have distinct representations.

The first characterization uses existing discovery records for an identifier found in two declarations. The direct claim cites the issue mention. The inferred relevance claim cites both declarations and records ambiguity. Distinct declarations can occur in different languages. If discovery records ambiguity and truncates the available declarations, the report cites the retained observations and flags truncation. The recommendation asks the reviewer to investigate which declaration is relevant. The CLI, stored plans and patch approval workflow continue to use their existing interfaces.

Milestone 8B.1 adds a read-only opportunity evaluator in `src/intelligence/opportunity.rs`. It consumes one existing ranked opportunity plus repository inventory and bounded coverage context. It reports exact path and identifier observations, filename-token leads, per-path language attribution, parse and inventory limitations, and explicit `duplicate` or `resolved` labels as items for human verification. Missing evidence produces no negative finding. Structural matches and labels do not establish relevance or disposition.

Milestone 8B.2 renders those reports for only the existing top ten displayed opportunities, after their ranking and ordering are complete. The added text links review suggestions to retained findings and evidence, escapes terminal controls, and bounds displayed text and report detail. This additive rendering does not change discovery ranking or ordering.

Milestone 8C.1 adds an in-memory Plan evaluator in [src/intelligence/plan.rs](../src/intelligence/plan.rs). Its generation adapter takes the selected opportunity's original issue and repository revision and binds their contribution subject to the SHA-256 of the validated schema-v1 artifact. Evaluating stored bytes requires the digest and subject retained together by the original producer. The stored schema alone lacks the original commit and full issue text. The evaluator joins distinct planned file paths to retained candidate rows. Exact path references cite candidate and evidence positions within the artifact. Other matches establish row presence. Lookup misses invite investigation. The report distinguishes missing legacy metadata, map truncation reasons, incomplete row evidence, and its own output limits.

The full plan display in `plan` and `prepare` includes Plan Intelligence after the change justification map. The application generates the plan once and evaluates it using the selected opportunity from the same discovery pass. Each displayed review suggestion points to visible findings and citations. Citation indices are zero-based positions in the plan identified by the displayed SHA-256 digest. The CLI bounds and escapes path text and distinguishes input truncation, evaluator limits, and display limits. If the review is unavailable, the CLI still displays the generated plan. The `contribute` path skips the full Plan display and retains the generated input with its Opportunity and Base Plan assessments for later review.

Milestone 8C.3.1 captures candidate-scope context inside the same generation binding. For each bounded planned path it keeps a representative candidate/evidence index per evidence kind, a competing declaration pair when established, and same-pass inventory and structural parse states. The evaluator checks the artifact digest and contribution subject before using this context. Scope citations share the existing report and CLI limits. Loading stored bytes supplies the artifact review only.

The in-memory explicit intent evaluator accepts up to 64 caller statements against one borrowed `PlanInput`. Each statement retains its exact slash-separated relative path, operation, and optional description. The resulting separate Plan report cites the statement, the first exact location index or a completed location lookup miss, and available scope or artifact evidence. A direct issue-path reference establishes path correspondence only. The CLI continues to request the location-based review.

Milestone 8C.3.3 Slice 1 adds an opt-in relationship evaluator in [src/intelligence/plan/consistency.rs](../src/intelligence/plan/consistency.rs). `PlanInput::generate_with_relationships` generates one plan and retains an immutable projection from that same discovery analysis, independently of planned locations. Capture selects at most 64 exact paths, 256 relationship facts and 256 endpoint descriptors, with at most 16 distinct candidate targets per fact and a 2 MiB conservative payload budget. Oversized or unattributable facts are omitted rather than shortened. Per-path coverage distinguishes omitted facts, unsupported or incomplete analysis, matching observations and no match within the complete retained Rust relationship model. A complete parse does not establish complete language semantics. Unattributable relationship sources conservatively prevent negative lookups; repository exclusions and traversal limits remain report-level limitations.

Up to 32 explicit checks borrow the originating plan input and the exact bound intent. Substituted inputs or intents are rejected by pointer identity; pointers never enter evidence identities. Each check receives a separate finding with its statement, typed check and lookup citations, plus at most five retained matching facts. Findings keep impact unassessed and recommend inspection, not acceptance or rejection. Stored plans and normal generation do not recreate relationship context. Evaluation performs no repository reads or provider calls. These are original-pass analyzer observations, not verified Git tree contents: the commit-addressed source cache is mutable, and a revision label does not establish content identity.

Slice 2 adds two opt-in typed comparisons over that retained context: Rust sibling module file versus `mod.rs` layout, and the leading qualifier of Rust `use` imports (`crate`, `self`, `super`, or bare). A check names the exact stated edit and module context; module checks also name the proposed module and path, while import checks name the proposed qualifier. Only complete eligible source-path coverage and at least two independent agreeing declarations support a match or difference. Repeated projections of one source fact and grouped import leaves on one line count once. Rust's current line-only import ranges can also merge separate declarations on the same line, conservatively reducing the example count. Conflicting examples, custom module paths, unsupported import forms such as aliases or globs, incomplete analysis, and truncated scope leave the comparison unavailable or inconclusive. The original Rust pass flags `#[path]`, conditional `cfg_attr` overrides (conservatively including other `cfg_attr` uses), and competing conventional files. Layout checks also require a coherent structural target. Import checks require a unique module owner and consistent parent scope. They accept whitespace around qualifiers and withhold comparisons for unrecognized prefixes in the selected context. The report cites at most five examples after assessing the full retained eligible set, including contrasting witnesses for a conflict. Results describe only those local examples; they do not establish a repository-wide rule.

Slice 3 implements opt-in [Cargo dependency checks](../src/intelligence/plan/cargo.rs). A trusted bare Git store supplies commit, tree and blob identities for bounded reads of the selected package, supported literal workspace manifests and owning lockfile. Negative declaration lookups require complete supported manifest coverage. Lockfile evidence is separate. Citations bind observations to the originating generated plan and exact accepted intent. These checks leave dependency necessity, feature activation and successful resolution open. Automatic callers and CLI integration for all three slices remain deferred.

### 8D.2 — Advisory patch correspondence

The [validation adapter](../src/application/patch_review.rs) calls the existing validator once and retains the validated patch with the prepared workspace's original generated `PlanInput` and an optional borrowed `BoundChangeIntent`. When supplied, the intent must originate from that exact input. A mismatched or missing plan makes review unavailable and leaves the validated patch available to its caller. A standalone patch and a separately supplied plan cannot establish this association after validation. The adapter returns the validator for the existing approval workflow.

The [evaluator](../src/intelligence/patch/correspondence.rs) uses only memory. It reuses 8D.1 operation capture and the retained plan's location indices, change-justification witnesses, language and parse observations, and uncertainty flags. Scope outside the retained planned-path context uses the original artifact's evidence. Relationship leads are limited to recorded witnesses. No parser, repository read, dependency check, model call or command runs during evaluation.

Paths compare exactly. Create corresponds directly to Add and Replace to Modify. Delete has no compatible validated operation. Unspecified supplies no kind. Compatible and conflicting statements on one path get separate citations, grouping repeated statements of each kind. An incompatible explicit kind prompts reconciliation even at a planned location. Otherwise an exact planned path establishes file-level correspondence only. Candidate witnesses, including exact issue references, structural facts, explicit relationships and filename leads, provide at most indirect support for an operation. Ambiguous or incomplete evidence can leave that assessment unavailable. A path outside recorded scope requires a nonempty scope and a completed lookup without relevant coverage limitations. Direct kind matches and recorded locations remain observable even with limited supporting analysis.

Each untouched path gets one review prompt, prioritizing accepted statements, then planned locations, then candidate-only paths. Each absence cites the full validated operation set. Operations take priority over these prompts at the 64-finding limit. At most 20 operations and 64 sealed comparisons fit the existing evidence budget. The report distinguishes input truncation, omitted analysis details and output truncation. Impact stays unassessed. A correspondence cannot establish correctness, and an omission cannot establish that a required edit was missed.

The shared report constructor accepts operation-only reports without findings or recommendations and rejects generic supplemental observations. Correspondence requires sealed comparisons from one capture, the complete operation set, the same intent acceptance when present, and matching findings, citations, limitations and recommendations. Allocation identity checks are separate from deterministic evidence equality. No report confers application authority.

### 8D.3 — Contribution CLI review

Both `contribute --proposal FILE` and `contribute --generate` use the [same workflow](../src/contribution_cli.rs). After the single proposal validation, the [Patch Intelligence section](../src/contribution_cli/patch_review.rs) compares the validated operations with the original plan in memory. Findings cite the patch operation number in preview order or a lookup over the full patch, plus applicable zero-based plan location, candidate and evidence indices. The section shows the plan digest, recorded limitations and a suggested human check. Missing provenance or an unavailable assessment is disclosed and leaves the approval decision with the contributor.

Neither CLI source collects accepted intent. The review states that intent correspondence is unavailable and still checks recorded plan scope. The workflow also supports an existing in-memory intent bound to that exact plan input. It displays explicit matches and conflicts separately, preserves description-only statements as context and flags unmatched paths for investigation. Proposal text never supplies accepted intent.

The advisory section is bounded to 12,000 characters. It prioritizes kind conflicts and operations over untouched paths, escapes terminal controls, marks shortened paths and descriptions, and reports omitted findings and descriptions. Input truncation and evaluator limits are separate from display limits. Correspondence cannot establish semantic correctness, edit necessity or maintainer acceptance. The complete escaped diff and full-hash confirmation follow independently. Only the resulting one-use approval permits application, with existing rollback and recovery handling.

### 9B — Single-report decision selection

The private [decision module](../src/intelligence/decision.rs) selects one existing human check or abstains for one stage and one required assessment. It borrows the original report and recommendation, keeping finding IDs local and retaining all citations and limits. The caller must know the producer. Observable report shape alone cannot authenticate it. Discover uses this in-memory selection for each displayed issue. Authorization never depends on selection. See [Milestone 9B](MILESTONE_9B.md) for precedence and outcomes.

### 9C.1 — Same-discovery Opportunity and Base Plan

The private [assembly module](../src/intelligence/plan/assembly.rs) can capture two bounded assessments on one generated `PlanInput` before discovery is dropped. Opportunity uses the planner's selected member and the same analysis. Assembly borrows both slots only from the same live generated owner and checks each available report's layer and subject. Finding IDs stay local to their source role. Stored plans and independent generations cannot substitute. Plan, Prepare and Contribute use this capture path. See [Milestone 9C.1](MILESTONE_9C.md).

### 9C.2 — Bound Plan, intent and Patch sources

The private [review chain](../src/intelligence/plan/assembly/chain.rs) borrows the admitted 9C.1 pair, its generated input, any accepted intent and any validated review. Relationship and local pattern checks use the original analysis projection. Cargo checks use an already captured context. Each supplied check must belong to the exact acceptance. A supplied patch must be the object held by the review, with the same input and intent presence and identity. Only the existing sealed correspondence evaluator produces Patch advice.

Seven fixed slots preserve the original reports and distinguish skipped work, failure and available results. Finding references borrow their issuing assembly. The CLI borrows this chain for synthesis. Chain assembly performs no new evidence acquisition or authorization. See [Milestone 9C.2](MILESTONE_9C.md#milestone-9c2--exact-plan-intent-and-patch-assembly).

### 9C.3 — Bounded advisory synthesis

The private [synthesis view](../src/intelligence/plan/assembly/chain/synthesis.rs) borrows an admitted chain. Plan and Prepare require Base Plan and exclude Patch Correspondence. Contribute requires Patch Correspondence. Discover remains standalone. The view resolves complete recommendation citations in their original roles and orders the existing checks for human review. Only matching, unambiguous issue-reference inspections can share a group.

One [analysis pass](../src/intelligence/plan/assembly/chain/synthesis/bounds.rs) classifies unary observations and at most 100,128 unordered pairs. The selected question and its original citation determine which relationships affect its outcome. Up to 256 relationships survive in priority order, including any selected conflict. The outcome borrows that conflict inside the limit. A reconciliation request leaves the conflict open.

Pair coverage, omissions by relationship class and producer limitations are independent. An unexamined comparison that could change the selected answer requires abstention unless a selected conflict is already established. Retention pressure alone leaves the outcome unchanged. All original sources remain accessible. See [9C.3 synthesis](MILESTONE_9C.md#bounded-synthesis) for the exact rules. CLI presentation consumes this result without affecting authorization.

### Guided Discover explanations

[Guided Discover](../src/cli/discover.rs) keeps the first ten ranked opportunities paired with their own assessment results. The advisory formatter retains the status and the selected recommendation's index by identity in that immutable report. [Explain](../src/cli/discover/explanation.rs) borrows the same entry and renders selected findings first with their original one-based Opportunity/F numbers. These numbers are local to each report. Navigation performs no further evaluation, selection or acquisition.

Ranking factors and legacy match reasons come from discovery. Structural context is supplemental. Observations, inferred leads, uncertainty and investigation advice come from the original assessment. Competing observations remain open. Discover performs no cross-stage contradiction analysis. Collection limits, missing evidence, assessment failure and display omissions have separate messages. The explicit command retains its existing output.

### Guided planning continuity

Discovery captures coverage from the same structural index used for matching. Each guided entry borrows the original discovery report and retains its member position, assessment and Discover decision. The internal [guided review](../src/intelligence/plan/assembly.rs) builds a plan only on first request. It uses the selected member even when issue numbers repeat. Standalone commands retain their first-match lookup.

The [planner](../src/planning.rs) uses retained analysis and reads local documentation and checks manifests during generation. The review shares the original coverage snapshot. Successful binding moves the original opportunity assessment into the generated input alongside the new Base Plan assessment. If binding fails, the entry keeps the assessment for Explain and caches the ordinary plan. Repeated access reuses the review in either case. This internal transition adds no menu action.

### 9D — Advisory CLI integration

The [advisory formatter](../src/cli/advisory.rs) presents one outcome and at most one primary check. Discover shares one Opportunity evaluation per displayed issue with the detailed renderer. Plan and Prepare borrow the original assessments through the [scoped adapter](../src/intelligence/plan/assembly/chain/synthesis/advisory.rs). Prepare releases those borrows before workspace confirmation.

Fresh contributions move the assessment-bearing input into the workspace. After validation, controlled capture evaluates correspondence once for an eligible review. The Contribute analysis and [Patch Intelligence](../src/contribution_cli/patch_review.rs) borrow that same assessment. If assembly fails, only the retained original can supply standalone detail. Resume has no original assessment binding. When comparison is unavailable, the contributor must check the diff against the verified saved plan manually. The complete preview and interactive approval follow independently.

Labels identify original report members within one review. A Patch citation ordinal can differ from the sorted detail number, preview operation number and zero-based plan index. The formatter distinguishes acquisition, producer coverage and truncation, pair processing, retention omissions and display omissions. See [9D](MILESTONE_9D.md#limits-and-terminal-safety) for display budgets.

### 9E — Windows evidence boundary

The [Windows-first review](MILESTONE_9E.md#windows-first-acceptance-scope)
covers native x64 MSVC. It includes the corrected Windows job-accounting
fixture and an elevated reparse-point exclusion check. Only the focused exclusion
check required elevation on the validation host. Advisory output cannot grant
approval. Workspace path races and non-atomic multi-file recovery remain
limitations. Linux x64 and Apple silicon macOS were deferred for that review. Later [CI results](ROADMAP.md#milestone-9--windows-first-acceptance-review) are separate from formal platform acceptance.

## CLI data flow

```mermaid
flowchart LR
    CLI["CLI: start / inspect / discover / plan / prepare / contribute"] --> APP["application.rs"]
    GHACCESS["github"] --> SETTINGS["Local access settings"]
    RESUME["resume or Start with an existing workspace"] --> VERIFY["Verify receipt, saved plan and clean checkout"]
    VERIFY --> PROPOSAL
    APP --> GH["GitHub client and commit-pinned source cache"]
    APP --> INSPECT["local repository inventory"]
    INSPECT --> ANALYSIS["Rust legacy analysis + shared multi-language structural records"]
    ANALYSIS --> DISCOVERY["issue mapping and heuristic ranking"]
    DISCOVERY --> PLAN["contribution plan"]
    PLAN --> CHECK["activity and relevance checks"]
    CHECK --> APPROVAL["explicit prepare confirmation"]
    APPROVAL --> WORKSPACE["dedicated clone, branch, plan and manifest"]
    WORKSPACE --> PROPOSAL["bounded user-supplied or runtime-generated proposal"]
    PROPOSAL --> VALIDATE["read-only patch validation"]
    VALIDATE --> ADVICE["advisory Patch Intelligence or unavailable notice"]
    ADVICE --> REVIEW["complete preview + full-hash approval"]
    REVIEW --> APPLY["controlled application + recovery report"]
```

`inspect` accepts a local directory or GitHub repository. `discover` obtains open issues and ranks possible code matches. `plan` investigates one issue and prints a draft plan. `prepare` obtains the current issue/plan, previews the workspace and asks before creating the local clone and branch. `contribute REPOSITORY ISSUE --proposal FILE` uses a bounded user-supplied proposal, while `--generate` invokes the native runtime with only registered read-only repository tools. Both paths validate, preview completely, require full-hash interactive approval, and apply through the existing one-use controlled application API. The actual `WorkspaceResult` remains live during the operation; the CLI does not reconstruct trust from a workspace path. Model output is still untrusted. No repository build/test code is run.

GitHub requests use the blocking `reqwest` client with authentication resolved once per client. `src/github/transport.rs` enforces destinations and classifies HTTP failures. `src/github.rs` validates repository metadata before fetching source or using cached source. The optional numeric repository ID stays with the in-memory repository and prepared contribution. A fresh client reassessing a known ID must receive the same ID, even when the owner, name and URL match. Workspace metadata does not store this ID. Legacy models and standalone resume after restart cannot establish historical numeric identity. They retain the existing canonical repository, revision and scope checks where applicable. JSON responses are limited to 8 MiB each, error details are read up to 4 KiB, and issue pagination is bounded to 64 MiB of response data and 10,000 issues. Source archives are cached by repository and commit; issue data is fetched from the API when requested. Source extraction has archive and expanded-size bounds and skips archive links.

Quota state remains process-wide. Separating quotas by authentication context is deferred until account switching is supported. Transport decisions use typed errors, while some activity summaries still use fixed diagnostic strings. A broader presentation migration is deferred.

## Native agent data flow

Start, Resume and Contribute invoke the internal agent subsystem for proposal generation. It has no standalone command.

1. An `AgentSession` is initialized with repository/issue context, a plan reference marked approved, and initial messages.
2. `AgentRuntime` sends typed messages and the tool registry's definitions to a `ModelProvider`.
3. The provider returns text or typed tool-call requests and optional token usage.
4. The runtime preflights calls (IDs, registered names, permission policy, and tool-specific arguments) before dispatch.
5. The registry dispatches only to an explicitly registered `Tool`; result/error records are added to the session.
6. The loop ends in a terminal state or reaches iteration/tool-call limits.

`MockProvider` supports deterministic tests; `OpenAiCompatibleProvider` translates Chat Completions requests and responses behind the same provider interface. The six registered repository tools are read-only and validate the workspace manifest and stored plan before access. See [AGENT_RUNTIME.md](AGENT_RUNTIME.md), [PROVIDERS.md](PROVIDERS.md), and [SECURITY.md](SECURITY.md).

Patch handling follows a trust-gated workflow: a user or model supplies an untrusted `PatchProposal`; it is fully validated into a private `ValidatedPatch`; interactive full-hash confirmation produces a non-serializable `ApprovedPatch`; the application layer consumes it by value, stages and verifies results/backups, applies each file operation, then verifies results or reports rollback/recovery. `proposal_generation.rs` can only return the untrusted proposal type. `contribution_cli.rs` orchestrates the same validation and approval path for both input modes. No model tool can invoke the application API.

## Current boundaries

- No model-agent CLI command, MCP support, or persistent session store. The configurable provider targets the OpenAI-compatible Chat Completions protocol; other API protocols are not implemented.
- No arbitrary file-writing tool, model patch-generation tool, arbitrary command tool, repository-code execution, or validation runner. The `contribute` CLI can write only the exact operations in a consumed human-approved `ApprovedPatch`; it is not available to the model.
- A patch's files are staged and verified before the first target change. Each individual replacement/creation uses a platform-specific operation, but the group is not atomic. Failure triggers guarded reverse-order rollback; failed or unsafe recovery preserves artifacts and is reported. Process termination or machine/power failure can leave partial changes.
- Discovery and test-gap results are heuristic leads, not confirmation of a defect or absent coverage.
- A Git clone is workspace isolation from the user's original checkout, not an operating-system security sandbox.
- Preparation and Git use path-based operations. Lifecycle identity checks detect many substitutions but cannot prevent every concurrent path replacement. A malicious same-user process with write access to the selected workspace parent is outside the bounded local-CLI threat model. Capability-relative patch validation protects reads only after capabilities have been established; it does not secure preparation retroactively. Windows ordinal path comparison is not universal filesystem equivalence.

The current implementation status and proposed work are tracked in [ROADMAP.md](ROADMAP.md). The source code is authoritative when documentation and implementation disagree.
