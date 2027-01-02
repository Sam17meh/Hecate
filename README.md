<div align="center">

# HECATE

### Navigate. Understand. Improve.

**An open-source repository intelligence tool for discovering meaningful software contributions.*

[![Status: Early implementation](https://img.shields.io/badge/status-early%20implementation-8b5cf6.svg)](#project-status)
[![Language: Rust](https://img.shields.io/badge/core-Rust-orange.svg)](https://www.rust-lang.org/)
[![Interface: CLI](https://img.shields.io/badge/interface-CLI-64748b.svg)](#the-current-cli)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

*Every codebase is a labyrinth. Hecate helps you find the path to a worthwhile contribution.*

</div>

---

## Getting started

HECATE helps you decide whether to work on a GitHub issue. It checks for existing work, looks for relevant code and explains when the evidence is too weak to proceed. You decide whether to create a workspace and whether to apply a proposed patch.

**Version 0.2.0.** Check [GitHub Releases](https://github.com/Sam17meh/Hecate/releases) for published builds. The [published 0.1.0 release](https://github.com/Sam17meh/Hecate/releases/tag/v0.1.0) predates the guided commands below. The [Windows x64 installation guide](WINDOWS.md) covers the ZIP. If you downloaded the ZIP, use the [online documentation](https://github.com/Sam17meh/Hecate/tree/main/docs) for guides outside the archive. Windows x64, Linux x64 and Apple silicon macOS have source builds tested in CI.

From a checkout of this version, install current stable Rust, the native C/C++ build tools for your platform and Git. On Windows use the MSVC toolchain and Windows SDK. Then run:

```sh
cargo install --locked --path .
hecate --version
hecate inspect .
hecate https://github.com/owner/repo 123
```

Make sure Cargo's bin directory is on your `PATH`. Replace the URL and number with a public repository and an open issue. Use an interactive terminal for the guided command. Investigating GitHub repositories requires a network connection. You can check local access settings offline with `hecate github`. You can investigate without a model provider.

## The idea

Contributing to an unfamiliar open-source project takes more than finding an issue and asking an AI to write code. A contributor has to understand the architecture, trace behaviour across files, investigate existing discussions, identify a problem that actually matters, implement a suitable change, and prove that the change works.

That discovery process is often the hardest part.

**Hecate is being built to help contributors move from an unfamiliar repository to an evidence-backed contribution opportunity.**

Give Hecate a GitHub repository. It will aim to map the codebase, investigate its history and ecosystem, discover improvement opportunities, and help turn a selected opportunity into a tested change—with the contributor in control.

## How Hecate is envisioned to work

```mermaid
flowchart TD
    A(["Developer provides a repository"]) --> B["Repository ingestion"]
    B --> C["Codebase understanding"]
    C --> D["Research and discovery"]

    subgraph H["HECATE INTELLIGENCE"]
      direction TB
      E["Repository Mapper"]
      F["Architecture Analyst"]
      G["Research Agent"]
      I["Opportunity Discovery"]
      E --> F
      F --> I
      G --> I
    end

    D --> H1["Orchestrator delegates investigations"]
    H1 --> H
    H --> J["Independent validation"]
    J --> K{"Evidence sufficient?"}
    K -- "No" --> H1
    K -- "Yes" --> L["Ranked opportunity report"]
    L --> M{"Contributor selects an opportunity"}
    M -- "Not yet" --> N(["Review, save or dismiss findings"])
    M -- "Approve" --> O["Implementation plan"]
    O --> P["Isolated working environment"]
    P --> Q["Implement and run checks"]
    Q --> R["Verification report and proposed patch"]
    R --> S{"Human approval"}
    S -- "Request changes" --> O
    S -- "Approve" --> T(["Contributor prepares the pull request"])

    classDef input fill:#172554,stroke:#60a5fa,color:#eff6ff
    classDef agent fill:#312e81,stroke:#a78bfa,color:#f5f3ff
    classDef verify fill:#064e3b,stroke:#34d399,color:#ecfdf5
    classDef decision fill:#78350f,stroke:#fbbf24,color:#fffbeb
    classDef output fill:#27272a,stroke:#a1a1aa,color:#fafafa

    class A input
    class E,F,G,I,H1 agent
    class J,R verify
    class K,M,S decision
    class L,N,T output
```

The diagram represents the **intended workflow**. HECATE supports local repository inspection, heuristic discovery from public GitHub issues, contribution planning, approved local workspace preparation, and a CLI flow for validating and applying user-supplied or model-generated structured patches after explicit human review. Repository test execution and independent validation remain future work.

## What Hecate aims to do

| Capability | Purpose |
|---|---|
| Repository reconnaissance | Inspect files, documentation, dependencies, metadata and history |
| Architectural understanding | Map modules, symbols, imports and important relationships |
| Contextual research | Examine issues, pull requests, discussions and relevant documentation |
| Opportunity discovery | Find potential bugs, performance bottlenecks, testing gaps and design improvements |
| Evidence-based ranking | Prioritise findings by impact, confidence, effort and risk |
| Assisted implementation | Plan and implement a contributor-selected change in isolation |
| Verification | Run relevant checks and report exactly what passed, failed, or remains unknown |
| Contribution preparation | Help the contributor prepare a clear, reviewable patch and pull request |

## Design principles

### 1. Understand before acting
Hecate should build a useful model of the repository before recommending changes. File names and isolated snippets are not enough.

### 2. Evidence before confidence
Every finding should point to supporting evidence: relevant code, tests, documentation, repository history or external references. A hypothesis must not be presented as a reproduced bug.

### 3. Independent validation
Discovery agents should not be the final judges of their own findings. Important opportunities should be challenged and checked independently.

### 4. Human authority
Hecate may investigate, plan, implement, and verify. The contributor decides what to pursue, reviews changes, and controls whether anything is submitted upstream.

### 5. Isolation by default
Contribution preparation uses a dedicated local clone and issue branch, separate from the contributor's existing checkout. Future implementation work must also use restricted execution environments. Untrusted repository code must never be treated as safe, merely because an AI agent selected it.

### 6. Useful over impressive
The goal is not to produce a long report or maximise the number of agents. The goal is to identify a small number of changes that genuinely help a project.

## The current CLI

To try this checkout without installing, run `cargo run --locked -- --help`. The examples below use the installed command.

### Start with one issue

In an interactive terminal, replace the example URL and number with a public GitHub repository and an open issue.

```powershell
hecate https://github.com/owner/repo 123
```

You can also run `hecate start owner/repo 123` or select **Start** on the home screen. For a report you can redirect to a file, use `hecate plan owner/repo 123`.

1. Read the recommendation. HECATE checks current work and whether the reported behavior points to specific code. Choose **Show technical details** for sources, search limits and supporting evidence. If preparation stops, you can still review the findings.
2. Preview the local copy and branch. Press Enter to cancel or type `yes` to create it. Save the receipt outside the workspace. If the folder exists, resume a clean copy using your own receipt or set `HECATE_WORKSPACE_DIR` to a different folder. Start checks that the saved issue scope and revision match the current review.
3. Choose **Generate** to see the [provider configuration](docs/PROVIDERS.md) requirements. Type `generate` only if you trust the provider with the plan, tool definitions and requested repository excerpts. You can also inspect a file, use a proposal JSON file, or stop and return with `hecate resume <issue-workspace>`.
4. Review every line of the proposed change. Press Enter to reject or enter the exact `approve` command with the full hash shown. HECATE verifies the written files and checks Git status. You still need to check behavior yourself. HECATE runs no project tests and makes no commits, pushes or pull requests.

### Reading terminal reports

The guided view shows the issue, decision, activity, code evidence and next action. Choose **Show technical details** for the underlying records. Tables wrap long cells and switch to labeled rows when space is tight. A question mark indicates uncertainty. A check mark or `+` indicates a positive result, while `×` or `x` marks a stop. Read the label beside each marker for its meaning.

Set `$env:NO_COLOR = '1'` in PowerShell to disable colour and use plain markers. Redirected reports stay plain. Approval hashes, receipts and complete diffs retain their original text even when the terminal wraps them.

### Why preparation may stop

A pull request (PR) is someone’s proposed change. HECATE checks the issue and its discussion, recent commits, and open and recently closed PRs. It follows up on timeline links and searches PR titles separately when the issue has enough specific words. The title search accepts alternative words and ignores category tags such as `[BUG]` and `[FEATURE]`. Similar wording may surface a possible match for review. A search hit alone cannot establish a PR's current state or block preparation. Choose **Show technical details** to see the query, coverage and evidence. The search is bounded and may miss work. Check the linked discussion before you start.

| Finding | Recommended next step |
|---|---|
| A matching PR is open | Review that change and offer help there. HECATE stops before creating a duplicate workspace. |
| A matching change merged | Test the current version yourself and report any remaining problem. A merge alone cannot prove a fix. |
| A previous attempt closed without merging | Read the discussion. This alone leaves preparation available. |
| Only words, filenames or nearby code match | Ask for a failing example and the function involved. The technical view keeps these hints. |
| GitHub checks failed or required results were incomplete | Check access, wait out rate limits and retry. Missing data cannot clear the issue for work. |

If GitHub asks HECATE to pause, wait for the displayed interval and rerun the same command. If a repository is inaccessible, verify its URL and confirm that it is public. HECATE does not support private repositories, even with broader token permissions. HECATE does not scan all open issues after a failed issue lookup. A partial investigation cannot authorize a workspace. Technical details show which checks returned evidence and the last known core and search budgets. See the [request budget](docs/ARCHITECTURE.md#github-request-budget).

Preparation requires an open issue, sufficiently complete checks and a specific connection between reported behavior and a declaration found in the code. For example, a report that `refresh_cache` returns stale entries gives HECATE a concrete function to look for. Assignment, a maintainer request to wait, conflicting evidence or signs of a prior fix can also stop preparation.

This check applies to **Start**, **Review plan and prepare**, `prepare` and `contribute`. The standalone `plan` command remains an investigation report. You can inspect a resumed workspace offline. New and resumed sessions require current GitHub evidence before generation and patch approval. A successful check can be reused for up to five minutes in the same session. A standalone `resume` starts without a live check. If the check expires during review, HECATE reassesses before applying. An unavailable check or a changed recommendation pauses the workflow and preserves your workspace. Retry after restoring access. If the revision or scope changed, review a new copy under a different `HECATE_WORKSPACE_DIR`. See [activity and relevance checks](docs/ARCHITECTURE.md#activity-and-relevance-checks) for limits.

### Individual commands

Inspect a local repository or public GitHub repository:

```bash
hecate inspect ./path/to/repository
hecate inspect owner/repo
hecate inspect https://github.com/owner/repo
```

Discover contribution opportunities from a public repository's open issues:

```bash
hecate discover owner/repo
```

Discovery retrieves the default-branch source archive and paginated open issues, excludes pull requests, then ranks issues using Rust analysis and text matching. Bounded structural evidence can also connect issue text to paths and declarations in other languages. Go support is detection only. Results include factor scores and matching evidence. GitHub JSON responses are limited to 8 MiB each. Issue pagination is limited to 64 MiB of aggregate response data and 10,000 issues.

For each of the top ten issues, `discover` shows a review advisory before the detailed evidence. The advisory highlights an existing check or explains why the available evidence is insufficient. It leaves the issue ranking unchanged.

From the interactive home menu, choose **Discover**, open an issue and select **Explain**. The screen shows ranking factors, heuristic matches, the selected investigation and its original evidence. Ranking confidence reflects text matching. A matching declaration or import cannot establish the cause of a failure. Use **Code locations** for individual structural records and **Coverage** for repository-wide limits.

Opening Explain reuses the current results. It needs no model, API key, additional GitHub request or repository scan. The initial Discover search still uses GitHub.

In the same opportunity, choose **Review plan and prepare** to check activity for the selected issue. If the checks pass, review the plan and preview a new workspace at the analyzed commit. Check the destination, branch, scope and open questions. Press Enter to cancel and return to the issue, or type `yes` to authorize preparation. The guided path uses the default workspace root or `HECATE_WORKSPACE_DIR`. To choose a different root for one command, use `prepare --workspace-dir`.

After approval, HECATE checks the clone's origin, branch, commit, Git status and stored metadata. A failed check stops preparation and leaves any reserved workspace for inspection. On success, open the reported checkout and review the suggested checks yourself. Preparing a workspace never authorizes a patch.

Select an issue number from the discovery results to investigate it and generate a reviewable contribution plan:

```bash
hecate plan owner/repo 123
hecate plan https://github.com/owner/repo 123
```

Planning retrieves the same cached repository snapshot and current open issues, then includes issue metadata, candidate code locations, module/import relationships, applicable heuristic test-gap signals, and relevant README/CONTRIBUTING/docs excerpts. It proposes implementation steps, test recommendations, validation commands, risks, assumptions, and unresolved questions. The command only reads and analyzes repository content; it does not implement the issue or modify the target repository. Review the plan and confirm issue scope before any future implementation.

Both `plan` and eligible `prepare` reviews show the advisory after the change justification map. Labels such as `Opportunity/F1` and `BasePlan/F1` refer to separate findings in this review. Missing evidence, omitted results and unresolved conflicts limit what you can conclude. You still decide whether to create the workspace.

Run `hecate prepare` in an interactive terminal with neither input nor output redirected. HECATE retrieves and analyzes the repository (which may populate its source cache), then shows the target and asks for explicit confirmation before creating the contribution workspace. The command exits with code `0` after preparation, `3` if you decline (no workspace or receipt created), `1` for operational errors, and `2` for invalid command-line arguments.

```bash
hecate prepare owner/repo 123
hecate prepare owner/repo 123 --workspace-dir ./hecate-workspaces
```

### Continue in a prepared workspace

Keep the preparation receipt outside the workspace. After you approve a new workspace, HECATE on Windows tries to save a separate local copy of that receipt. If saving fails, you can continue in this session. **Keep the printed receipt** for your next visit. Linux and macOS use manual receipts only.

Choose **Resume**, type `resume` under **Contribute**, or run `hecate resume <issue-workspace>`. Select the folder containing both `.hecate` and `repository`. If you used a custom workspace root, set `HECATE_WORKSPACE_DIR` as before or run `hecate resume <issue-workspace> --workspace-dir <root>`.

**If the destination already exists**, HECATE leaves it in place. Start offers to check whether it can resume or stop. Preparation commands stop without overwriting the folder. If setup was interrupted, even a folder containing a clone may be incomplete. Resume checks existing work and cannot finish a partial setup.

**After restarting**, choose Resume again. Windows checks for a saved receipt first. If prompted, enter only the original receipt you kept independently. Press Enter to cancel. HECATE verifies the receipt, workspace identity, saved plan and manifest, then checks the branch, revision and Git status. A verified clean workspace can be inspected offline. Previous approvals do not carry over.

If Git reports local changes, stop and inspect your work manually. If preparation files are missing, the branch or revision changed, or the original receipt cannot be verified, check that you selected the correct folder. Keep the existing files and use a different workspace root for a fresh copy if needed. Rebuilding a receipt from today's files would trust the very files being checked.

Resume verifies the saved plan but cannot restore the original live evidence comparison. A fresh GitHub check reassesses readiness. If the advisory comparison is unavailable, compare every proposed edit with the saved plan yourself. Validation, scope checks and full-hash approval still apply.

Review the stored plan and inspect repository-relative source paths. Choose a regular schema-v1 proposal JSON file or explicitly request provider generation. Generation sends plan and tool context to your configured endpoint. HECATE lists the paths recorded in the plan. Only those existing files can be modified. For a new test source file in an existing `tests/` or `test/` directory or beside a planned file (for example `src/cache_test.rs`), check the proposed path and type `include src/cache_test.rs` only if the test is needed. This permission covers one proposal and leaves the saved plan unchanged. Press Enter to refuse. All file checks and separate full-hash approval still apply. Check reporter constraints and intent yourself. Reject by declining the full-hash prompt. After application, HECATE checks the written contents, workspace and Git-visible changes. It does not establish issue resolution, passing tests or maintainer acceptance. Review Git status and run appropriate checks in a trusted environment. See [workspace trust limits](docs/SECURITY.md).

To apply a patch proposal you prepared yourself, use `contribute`:

```bash
hecate contribute owner/repo 123 --proposal ./proposal.json
hecate contribute owner/repo 123 --proposal ./proposal.json --workspace-dir ./hecate-workspaces
hecate contribute owner/repo 123 --generate
```

The two proposal inputs are exclusive. `--proposal` takes UTF-8 JSON `PatchProposal` schema version `1`, with exact `replace` operations (original SHA-256 and text edits) or `create` operations (new UTF-8 content). Input is capped at 8 MiB before parsing. `--generate` uses the configured OpenAI-compatible provider and HECATE's native runtime with only the six registered read-only repository tools; set `HECATE_API_KEY`, `HECATE_BASE_URL`, and `HECATE_MODEL`. The plan, tool definitions, and repository excerpts/results may be sent to that provider. Configure only a provider trusted with the repository data; workspace creation confirmation is not a separate provider disclosure consent prompt.

After validation, both proposal modes show an advisory before a contextual diff. Each `@@` header gives the old and new starting lines and line counts. A space marks unchanged context, `-` a removal and `+` an addition. Backslashes and control characters are escaped. All changes are shown or approval stops. Very large rewrites can show the entire changed region. Clearing a file leaves an empty file. File deletion is unsupported. Neither mode supplies accepted change intent or requests relationship, local pattern or Cargo checks. If the combined advisory is unavailable, HECATE shows any original correspondence detail it can verify. No advisory grants approval.

Both direct `contribute` modes prepare a fresh workspace. Confirm creation in an interactive terminal, then review the complete escaped preview and enter the full hash only if you approve the exact patch. There is no `--yes` or environment approval. Failed or rejected workflows preserve the prepared workspace. Multi-file changes are not atomic as a group. Follow any recovery instructions and inspect preserved artifacts.

By default, workspaces are stored in the platform user-data directory under `.hecate/workspaces`. `HECATE_WORKSPACE_DIR` or `--workspace-dir` can override the root. Each workspace contains a dedicated Git clone in `repository/`, a branch named `hecate/issue-<number>` at the exact commit used for planning, and versioned plan/audit metadata under `.hecate/`. New preparation refuses existing destinations and matching remote branch names. Start and Resume can reopen an eligible workspace after receipt and workspace verification. Preparation contacts GitHub to clone the public source and check for a branch-name collision. Git hooks and configured external checkout filters are disabled for the clone and branch checkout, and Git LFS smudging is skipped. Preparation makes no source edits. Approved patches change files inside the prepared clone and leave your original checkout unchanged. If an operation fails after reserving the workspace directory, HECATE preserves it for inspection and reports its path.

All issue-to-code mappings and rankings are heuristic suggestions, not confirmed bugs or validated fixes. Current source analysis is Rust-focused. The discovery and planning commands do not modify source code or create pull requests.

## GitHub access

Run `hecate github` or choose **GitHub access** on the main menu. This checks local settings without contacting GitHub or showing the token. **Anonymous** works for public repositories. **Configured** identifies the selected variable. Only a request to GitHub can establish whether GitHub accepts the token.

An optional token may raise API limits. Use only the read access needed. HECATE reads `GITHUB_TOKEN` first and uses `GH_TOKEN` only if the first is missing or blank, once per GitHub client. If GitHub rejects a token, correct or unset it before retrying. HECATE does not automatically switch credentials or retry anonymously. Private repositories remain unsupported. GitHub access is separate from the AI provider key (`HECATE_API_KEY`). If a project moved, use its current GitHub URL.

For temporary access in PowerShell 5.1, run these lines in PowerShell. Enter the token only at the masked prompt.

```powershell
$secureToken = Read-Host "Enter your GitHub token" -AsSecureString
$credential = [System.Net.NetworkCredential]::new("", $secureToken)
$env:GITHUB_TOKEN = $credential.Password
Remove-Variable credential, secureToken
```

The environment variable holds the token in plain text. Programs started from this session can read it. To return to anonymous access in this session, remove both variables.

```powershell
Remove-Item Env:GITHUB_TOKEN -ErrorAction SilentlyContinue
Remove-Item Env:GH_TOKEN -ErrorAction SilentlyContinue
```

After changing settings, start `hecate github` again from the same PowerShell session. Already running programs keep their own environment. Removing a variable does not revoke a token. Never paste a token into HECATE, a chat or an issue report.

### Troubleshooting GitHub checks

| What happened | What to do |
|---|---|
| Invalid local configuration or rejected token | Run `hecate github` for removal or replacement steps. You can use public repositories anonymously. |
| Anonymous request denied, or resource missing or inaccessible | Check the current public repository URL and issue number. A token cannot enable private repositories in HECATE. |
| Core or search quota too low | Wait at least as long as indicated. For anonymous access, optional token setup may increase the allowance. |
| Secondary limit or temporary restriction | Pause requests and respect the suggested wait. GitHub may still restrict requests afterward. |
| Connection failed | Check your network, proxy or firewall settings. |
| Timeout, interrupted download or GitHub service failure | Retry later. If archive extraction fails locally, check disk space and cache permissions. |
| Public source archive denied | Verify the repository is still public. HECATE sends no API token to the archive host. |
| Activity checks incomplete | Retry the investigation before preparing a workspace. If a refresh fails, keep your existing workspace and resume when the checks can complete. |

## Planned architecture

Hecate is intended to be a Rust-first application with a single CLI entry point and a modular internal architecture.

```mermaid
flowchart TB
    CLI["CLI"]
    ORCH["Orchestrator"]

    subgraph CORE["Hecate Core"]
      STATE["Workflow state and task graph"]
      ART["Typed artifacts and evidence"]
      POLICY["Budgets, permissions and approval gates"]
    end

    subgraph AGENTS["Specialist agents"]
      REPO["Repository intelligence"]
      ARCH["Architecture analysis"]
      RES["Research"]
      DISC["Opportunity discovery"]
      VAL["Independent validation"]
      ENG["Engineering (later milestone)"]
    end

    subgraph TOOLS["Deterministic tools"]
      GIT["Git and GitHub"]
      PARSE["Tree-sitter and code indexes"]
      FS["Filesystem and repository metadata"]
      TEST["Test and benchmark runner"]
      SANDBOX["Sandbox and worktree manager"]
    end

    LLM["LLM provider abstraction"]
    STORE[("Local state and artifact store")]

    CLI --> ORCH
    ORCH --> CORE
    ORCH --> AGENTS
    AGENTS --> TOOLS
    AGENTS <--> LLM
    CORE <--> STORE

    classDef app fill:#172554,stroke:#60a5fa,color:#eff6ff
    classDef agent fill:#312e81,stroke:#a78bfa,color:#f5f3ff
    classDef tool fill:#064e3b,stroke:#34d399,color:#ecfdf5
    classDef data fill:#3f3f46,stroke:#a1a1aa,color:#fafafa

    class CLI,ORCH app
    class REPO,ARCH,RES,DISC,VAL,ENG agent
    class GIT,PARSE,FS,TEST,SANDBOX,LLM tool
    class STATE,ART,POLICY,STORE data
```

The architecture is a direction, not a locked implementation specification. A key distinction: deterministic operations—Git commands, parsing, file access and test execution—belong in tools. Agents reason over the results and produce structured findings. The orchestrator controls workflow, budgets and permissions.

## Engineering direction

The current direction is:

- **Rust** for the core application, CLI, orchestration and execution infrastructure.
- **Synchronous Rust CLI** in the current implementation; an async runtime has not been selected.
- **Tree-sitter** for language-aware source parsing.
- **Dedicated local clones** for approved workspace preparation; future execution isolation is not implemented.
- **SQLite** as a possible local persistence layer for early versions.
- **Serde** for typed, serialisable artifacts.
- **LLM provider abstraction** to avoid tying the project to one model vendor.
- **MCP support** as a possible additional interface after the core workflow is established.

SQLite and MCP remain possibilities, not current dependencies or implemented features. Hecate will avoid unnecessary microservices and dependencies.

## Documentation

The canonical implementation documentation is in [`docs/`](docs/):

- [Architecture and data flow](docs/ARCHITECTURE.md)
- [Native agent runtime](docs/AGENT_RUNTIME.md)
- [Security boundaries](docs/SECURITY.md)
- [Provider contract](docs/PROVIDERS.md)
- [Implementation status and roadmap](docs/ROADMAP.md)
- [Instructions for coding agents](AGENTS.md)
- [Windows quick start](WINDOWS.md)

[`docs/MVP.md`](docs/MVP.md) is an earlier product specification. The canonical roadmap and current source describe implemented behavior.

## Roadmap

Repository inspection, GitHub contribution discovery, planning, approved workspace preparation, the native agent runtime, and both user-supplied and model-generated proposal modes in `contribute` are implemented. Generated changes still require deterministic validation and full-hash human approval. The Milestone 5 engineering review and hardening are recorded in the [release-readiness report](docs/MILESTONE5_AUDIT.md); independent review of proposed changes remains future work. See the [detailed roadmap](docs/ROADMAP.md).

## Safety and trust

Repositories are untrusted input. Source files, documentation, build scripts and dependencies can contain malicious instructions or executable behaviour. The read-only tools below do not execute repository content. Any later execution capability must:

- Separate reading and static analysis from code execution.
- Run untrusted commands in disposable, restricted environments.
- Avoid exposing personal credentials, API keys or host secrets to repository code.
- Restrict network access and resource consumption during execution.
- Keep implementation attempts isolated from one another.
- Require explicit human approval before upstream submission.

The current native agent foundation includes six registered, read-only repository tools: `list_files`, `read_file`, `search_code`, `inspect_symbol`, `find_references`, and `read_diff`. They are bound to a prepared HECATE checkout, revalidate its workspace manifest and stored plan, and use a capability-scoped filesystem root. File access rejects absolute paths, traversal, symlinks and HECATE/Git metadata; scans and returned data have limits. Common credential filenames and recognizable secret lines are filtered or redacted.

The contribution workflow connects patch proposal validation, interactive approval, and controlled application. It accepts user-supplied schema-versioned JSON proposals up to 8 MiB or uses Generate (or `contribute --generate`) to request an untrusted proposal from the configured native provider through six read-only repository tools. Both modes support only exact text replacements and new-file proposals, compute a deterministic SHA-256 hash, and display a complete review preview. Approval requires a real interactive terminal and the full patch hash. The CLI retains the prepared workspace capability in-process and consumes the private one-use approval through the application API. Application stages and verifies results before modifying targets, then verifies each result and attempts reverse-order rollback after failure. Multi-file changes are not atomic as a group, and process or machine failure can leave partial changes. See [SECURITY.md](docs/SECURITY.md).

Start (including the repository and issue shortcut), Resume and Contribute can all reach patch approval from the CLI or home menu. The model cannot approve or apply patches. HECATE uses fixed Git operations for preparation, inspection and verification. It does not run arbitrary shell commands, project builds, tests or model-selected executables. HECATE does not commit, push or open pull requests. Secret detection is heuristic and can miss credentials in source files.

Workspace preparation and Git operations still use path-based operations. Identity checks before and after these operations detect many workspace, checkout, or metadata substitutions, but cannot prevent every concurrent path replacement. A malicious concurrent process running as the same OS user with write access to the selected workspace parent is outside HECATE's current threat model. Capability-relative patch validation protects reads after its capabilities are established; it does not retroactively secure preparation. A prepared workspace is not an OS security sandbox. Windows path duplicate checks use ordinal case-insensitive comparison and do not prove equivalence under every volume's filesystem rules. See [SECURITY.md](docs/SECURITY.md) for the precise boundaries.

Generation sends the plan, tool definitions and requested repository excerpts or results to the configured provider. Exact configured-key redaction cannot replace secret management. Choose a provider you trust with this data. Start and Resume ask you to type `generate` after disclosure. For a new workspace, **Contribute → Generate** on the home menu follows `contribute --generate`. Confirming preparation there also authorizes sharing, with no later `generate` prompt. Sharing never approves a patch. See the [provider guide](docs/PROVIDERS.md) for request limits and timeouts.

The runtime includes a real provider adapter and deterministic reliability/integration coverage. The `contribute --generate` workflow lets the model inspect through read-only tools and propose a patch, but HECATE validation and human approval are still mandatory before application. Independent review/verification is not implemented.

## Project status

[CI for commit `b4f013f`](https://github.com/Sam17meh/Hecate/actions/runs/52359712508)
passed formatting, compilation and tests on Windows x64 MSVC (629 tests),
Ubuntu x64 GNU and Apple silicon macOS (630 tests each, including one Unix-only test).
The Windows packaging workflow targets only `v0.2.0` and creates a draft for manual review.
Hosted packaging for v0.2.0 and clean-machine Windows 10 compatibility remain unverified. See the [roadmap](docs/ROADMAP.md#milestone-9--windows-first-acceptance-review) for the source evidence by candidate.

**Hecate is in early implementation.** The CLI supports local inspection, public GitHub repository retrieval, Rust source analysis, open-issue retrieval, heuristic issue-to-code mapping and contribution ranking, evidence-backed draft plans, explicitly approved isolated local Git workspaces, and `contribute` flows for user-supplied or model-generated replacement/new-file proposals with full-hash approval. The model agent is limited to six read-only repository tools; patch application is restricted to validated human-approved operations. There is no general-purpose write tool, shell tool, or validation runner. Planning and reference matching remain heuristic; HECATE does not execute repository code or tests. HECATE is dual-licensed under MIT OR Apache-2.0.

This repository will evolve alongside the implementation. Design decisions, milestones and limitations should remain visible rather than being hidden behind ambitious claims.

## Contributing

Early feedback on the product direction, architecture, threat model, and discovery quality is welcome. Contribution guidelines will be added as the codebase takes shape.

## License

HECATE is dual-licensed under the MIT License or Apache License, Version 2.0, at your option. The full license texts are in [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).

## Name

In Greek mythology, Hecate is associated with crossroads, thresholds, torches and guidance through darkness.

The name reflects the project's purpose: helping developers navigate unfamiliar software and find a path toward meaningful work.

---

<div align="center">

**HECATE**

*Find the path. Prove the change.*

</div>
