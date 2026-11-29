# HECATE architecture

HECATE is a modular Rust CLI application. Deterministic repository access and analysis produce typed evidence; discovery and planning use that evidence to create heuristic recommendations. The native agent runtime uses a mock provider in tests or a configurable OpenAI-compatible Chat Completions provider in `contribute --generate` to request explicitly registered read-only tools. The runtime does not have a general-purpose agent command.

## Components

| Component | Responsibility |
|---|---|
| `src/main.rs`, `src/cli.rs` | Minimal executable entry point; Clap command parsing, workflow selection, terminal prompts, and report rendering. |
| `src/application.rs` | Orchestrates inspection, analysis, discovery, and issue planning. |
| `src/inspection/` | Bounded, deterministic local repository inventory: file roles, language-extension detections, nested ecosystem manifest evidence, and visible directory/file exclusions. Detection is separate from structural analyzer support. |
| `src/analysis/` | Shared language identifiers, capability levels, analyzer contract, compile-time registry, owned structural result model, and the registered Rust adapter. |
| `src/github.rs` | Parses public GitHub targets; retrieves repository metadata, commit, source archives, and paginated open issues; filters pull requests; caches commit-pinned archives. |
| `src/discovery.rs` | Maps issue text to candidate files/symbols using deterministic text and repository relationships, then calculates an explainable heuristic ranking. |
| `src/planning.rs` | Builds a structured, reviewable plan using issue metadata, discovery matches, repository relationships, test-gap signals, and relevant Markdown excerpts. |
| `src/workspace.rs` | Requires approval to create a dedicated clone/issue branch, stores versioned plan and manifest metadata, and revalidates prepared workspaces. |
| `src/agent/` | Provider-independent request/response types, mock and OpenAI-compatible providers, runtime loop, session state, tool definitions/registry/policies, and prepared-workspace readers. |
| `src/agent/patch.rs`, `src/agent/patch_validation.rs` | Untrusted typed replace/create proposals and read-only validation against prepared workspace identity; calculates results and preview in memory without applying changes. |
| `src/agent/patch_approval.rs` | Interactive, full-hash confirmation and private, non-serializable, one-use `ApprovedPatch` bound to the validated patch and retained workspace context. |
| `src/agent/patch_application.rs` | Controlled application API that consumes `ApprovedPatch`, stages results and backups, verifies them, applies per-file changes, verifies outputs, and attempts reverse-order rollback with structured recovery reporting. It is not an agent tool. |
| `src/contribution_cli.rs` | Bounded proposal input and single-process orchestration of validation, review, approval, application, and result reporting. |
| `src/agent/proposal_generation.rs` | Runs the native runtime against a prepared contribution context, bounds plan and proposal content, and strictly parses model output into an untrusted `PatchProposal`. |

The analysis registry currently provides Rust and Python structural analyzers. Inventory still detects the wider language catalog from extension and manifest evidence; detection does not imply structural support. The Rust adapter delegates to the existing module, dependency, symbol, import, architecture, test-gap, and finding functions and adds an owned language-neutral projection; legacy Rust structures and CLI rendering remain unchanged. Python structural analysis parses only `.py` and `.pyi` source files supplied by the bounded repository inventory. It extracts modules/packages, classes, functions, methods, parameters, decorators, async status, and import syntax into the shared model. It reports syntax errors and resource limits as partial, failed, or not-parsed status; relative imports are retained as unresolved, and absolute imports remain external candidates. It does not execute Python code, resolve imports, type-check, or provide repository-intelligence support. Rust structural and repository-intelligence capabilities remain partial because resolution, test-gap coverage, and downstream recommendations are heuristic and incomplete. Python repository-intelligence capability remains unsupported. All other catalog languages are detection-supported and structural/repository-intelligence-unsupported.

The shared model represents files, declarations, symbol references, scopes, imports, relationships, source ranges, parse status, and stage-tagged diagnostics. Structural IDs are deterministic and include language and lexical identity; Rust declarations in files shared across crate roots retain separate module-scope identities. Ambiguous Rust references retain all candidates within the resolved module and have no singular target; unresolved or insufficient module context produces no declaration target. Source-unit and scope kinds preserve distinctions such as C/C++ headers and translation units, Java packages, Python modules/packages, JavaScript/TypeScript modules, Go packages, and Rust modules; those model variants alone do not imply analyzer support. Rust projection records line-precision ranges because legacy Rust results do not retain exact byte offsets or columns. Rust analysis projects only `.rs` files; mixed-language inventory entries are not parsed into Rust symbols or module edges. Python parser limits are 1 MiB per file, 16 MiB aggregate source bytes, 10,000 files, 20,000 syntax nodes per file, 100,000 nodes total, 128 lexical scopes, 4,096 parameters per declaration, and 100,000 Tree-sitter progress callbacks across the repository. Limit exhaustion is reported and affected files are not represented as complete. The analyzer performs no repository traversal and does not run Python code. Cargo dependency enrichment is attempted when `Cargo.toml` is present; absence of that optional manifest does not produce a Cargo-specific diagnostic, while a present unreadable or invalid manifest remains diagnosable. Repository inventory preserves ambiguous C/C++ `.h` files, records unknown files, conservatively classifies roles, gathers nested ecosystem manifest evidence, and reports excluded paths. Discovery and planning still consume Rust-specific structural evidence plus existing general path/text heuristics; this is not language-specific repository intelligence for Python or other detection-only languages. Language counts distinguish 4 KiB text-sample-checked extension matches, ambiguous headers, and unverified candidates. Binary, unreadable, and content-budget-limited recognized candidates are marked unverified with an exclusion reason and withheld from legacy source inputs. The aggregate inventory content-sample budget is 16 MiB; candidates after exhaustion are not assumed to be text. The sample check detects NUL bytes in the inspected prefix; it does not prove the entire file is text. Traversal limits are depth 64, 20,000 entries per directory, 200,000 total entries, and 50,000 inventory/source candidates. Every triggered traversal limit is reported, and CLI output warns that legacy Rust inputs may be incomplete. Symlinks and Windows reparse points are not followed during inventory; Python reads revalidate each supplied path component before opening it. Other inventoried files may still be searched as text by repository tools.

The current finding builder reports unresolved or ambiguous Rust imports, unresolved module declarations, and Rust parse errors. These findings are marked `NeedsValidation`; it is not a general bug detector. Test-gap analysis looks for a subset of direct Rust test calls and likewise does not establish that coverage is absent.

## CLI data flow

```mermaid
flowchart LR
    CLI["CLI: inspect / discover / plan / prepare / contribute"] --> APP["application.rs"]
    APP --> GH["GitHub client and commit-pinned source cache"]
    APP --> INSPECT["local repository inventory"]
    INSPECT --> ANALYSIS["Rust analyzers and typed evidence"]
    ANALYSIS --> DISCOVERY["issue mapping and heuristic ranking"]
    DISCOVERY --> PLAN["contribution plan"]
    PLAN --> APPROVAL["explicit prepare confirmation"]
    APPROVAL --> WORKSPACE["dedicated clone, branch, plan and manifest"]
    WORKSPACE --> PROPOSAL["bounded user-supplied or runtime-generated proposal"]
    PROPOSAL --> VALIDATE["read-only patch validation"]
    VALIDATE --> REVIEW["complete preview + full-hash approval"]
    REVIEW --> APPLY["controlled application + recovery report"]
```

`inspect` accepts a local directory or GitHub repository. `discover` obtains open issues and ranks possible code matches. `plan` investigates one issue and prints a draft plan. `prepare` obtains the current issue/plan, previews the workspace and asks before creating the local clone and branch. `contribute REPOSITORY ISSUE --proposal FILE` uses a bounded user-supplied proposal, while `--generate` invokes the native runtime with only registered read-only repository tools. Both paths validate, preview completely, require full-hash interactive approval, and apply through the existing one-use controlled application API. The actual `WorkspaceResult` remains live during the operation; the CLI does not reconstruct trust from a workspace path. Model output is still untrusted. No repository build/test code is run.

GitHub requests use the blocking `reqwest` client and optional `GITHUB_TOKEN`/`GH_TOKEN`. JSON responses are limited to 8 MiB each, error details are read up to 4 KiB, and issue pagination is bounded to 64 MiB of response data and 10,000 issues. Source archives are cached by repository and commit; issue data is fetched from the API when requested. Source extraction has archive and expanded-size bounds and skips archive links.

## Native agent data flow

The agent subsystem is currently a library-like internal module in the binary, not a user-facing agent workflow:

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
