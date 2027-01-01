use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp_root(label: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "hecate-terminal-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

#[test]
fn inspection_completes_deep_rust_expressions_in_an_indexed_module() {
    use std::time::{Duration, Instant};

    let root = temp_root("deep-rust");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "mod deep; pub fn start() {}").unwrap();
    let chain = ".f()".repeat(4000);
    fs::write(
        root.join("src/deep.rs"),
        format!(
            "fn ordinary() {{ x{chain}; }}
            #[cfg(test)] mod checks {{
                #[test] fn run() {{ crate::start(){chain}; }}
                use crate::start;
            }}
            fn after() {{}}"
        ),
    )
    .unwrap();

    let stdout = root.join("stdout");
    let stderr = root.join("stderr");
    let mut child = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["inspect", "."])
        .current_dir(&root)
        .stdout(fs::File::create(&stdout).unwrap())
        .stderr(fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("inspect timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = fs::read_to_string(stdout).unwrap();
    let stderr = fs::read_to_string(stderr).unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(status.success(), "{status} {stderr}\n{stdout}");
    for expected in [
        "Rust modules indexed: 2",
        "Rust symbols: 6",
        "function after:",
        "Imports analyzed: 1",
        "Potential test gaps (heuristic): 0",
        "total diagnostics: 0",
        "Analysis is static",
    ] {
        assert!(stdout.contains(expected), "missing {expected}\n{stdout}");
    }
}

#[test]
fn cli_errors_render_terminal_controls_as_visible_text() {
    let root = temp_root("error");
    fs::create_dir_all(&root).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["inspect", "bad\u{1b}[2J\u{1b}]0;title\u{7}"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains('\u{1b}'));
    assert!(!stderr.contains('\u{7}'));
    assert!(stderr.contains("bad\\x1b[2J\\x1b]0;title\\u{7}"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn inspection_never_echoes_url_credentials_or_queries() {
    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args([
            "inspect",
            "https://user:synthetic-password@github.com/org/repo?synthetic-query",
        ])
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Invalid repository target"));
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("synthetic-"));
    }
}

#[test]
fn inspection_reports_detection_and_analysis_capabilities_separately() {
    let root = temp_root("capability-matrix");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.rs"), "pub fn rust_entry() {}\n").unwrap();
    fs::write(
        root.join("module.py"),
        "def python_entry():\n    return True\n",
    )
    .unwrap();
    fs::write(root.join("module.java"), "class Example {}\n").unwrap();
    fs::write(root.join("main.go"), "package main\nfunc main() {}\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["inspect", "."])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Analyzer capabilities (detection does not imply structural support):")
    );
    assert!(stdout.contains(
        "rust: detection=Supported, structural=Partial, repository_intelligence=Partial"
    ));
    assert!(stdout.contains(
        "python: detection=Supported, structural=Supported, repository_intelligence=Unsupported"
    ));
    assert!(stdout.contains(
        "java: detection=Supported, structural=Partial, repository_intelligence=Unsupported"
    ));
    assert!(stdout.contains(
        "go: detection=Supported, structural=Unsupported, repository_intelligence=Unsupported"
    ));
    assert!(stdout.contains("Partial structural support is a bounded syntax projection, not full language understanding."));
    assert!(!stdout.contains("structural analysis remains Rust-only"));
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn repository_inspection_renders_hostile_path_text_visibly() {
    let root = temp_root("repo-\u{1b}[2J\u{202e}");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("sample.rs"), "pub fn sample() {}\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["inspect", "."])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains('\u{1b}'));
    assert!(stdout.contains("\\x1b[2J"));
    assert!(stdout.contains("\\u{202e}"));
    let _ = fs::remove_dir_all(root);
}
