//! Literal Cargo facts from one immutable Git capture. No resolution or feature activation.
use super::verified_git::{Snapshot, VerifiedFile};
use crate::agent::repository_tools::safe_relative_path;
use crate::analysis::import_resolution::CargoDependencyKind as Kind;
use std::collections::{BTreeMap, BTreeSet};
use toml::{Table, Value};

mod lock;
pub(crate) use lock::Package;
#[cfg(test)]
mod tests;

const MANIFEST: usize = 256 * 1024;
const LOCK: usize = 1024 * 1024;
const TOTAL: usize = 4 * LOCK;
const CONTEXT: usize = 2 * LOCK;
const FILES: usize = 32;
const MEMBERS: usize = 128;
const PATH: usize = 4096;
const COMPONENTS: usize = 32;
const DEPTH: usize = 16;
const FIELD: usize = 4096;
const FEATURES: usize = 64;
const RECORDS: usize = 2048;
const TARGETS: usize = 1024;
const SYNTAX: usize = 65_536;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub(crate) enum Issue {
    NotCaptured,
    Missing,
    Malformed,
    Unsupported,
    Ambiguous,
    Limit,
}
use Issue::*;
type Result<T> = std::result::Result<T, Issue>;

pub(crate) struct Evidence<'a> {
    snapshot: &'a Snapshot,
    package: &'a VerifiedFile,
    workspace: Option<&'a VerifiedFile>,
    name: String,
    version: Option<String>,
    declarations: Vec<Declaration>,
    lock: Result<lock::Lock<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Declaration {
    pub alias: String,
    pub package: String,
    pub kind: Kind,
    pub target: Option<String>,
    pub inherited: bool,
    pub optional: bool,
    pub features: BTreeSet<String>,
    pub default_features: bool,
    pub version: Option<String>,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Source {
    Registry(Option<String>),
    Git {
        url: String,
        selector: Option<(String, String)>,
    },
    Path(String),
}

pub(crate) enum Lookup<'a> {
    Declared(Vec<&'a Declaration>),
    NoMatchingDeclaration,
}

impl Evidence<'_> {
    pub(crate) fn provenance(&self) -> (&Snapshot, &VerifiedFile, Option<&VerifiedFile>) {
        (self.snapshot, self.package, self.workspace)
    }

    pub(crate) fn lock(&self) -> Result<&lock::Lock<'_>> {
        self.lock.as_ref().map_err(|e| *e)
    }

    pub(crate) fn package(&self) -> (&str, Option<&str>) {
        (&self.name, self.version.as_deref())
    }

    // Exact manifest spelling, without Rust crate-name normalization.
    pub(crate) fn lookup(&self, name: &str) -> Result<Lookup<'_>> {
        identifier(name)?;
        let matches: Vec<_> = self
            .declarations
            .iter()
            .filter(|d| d.alias == name || d.package == name)
            .collect();
        Ok(if matches.is_empty() {
            Lookup::NoMatchingDeclaration
        } else {
            Lookup::Declared(matches)
        })
    }
}

fn limit(n: usize, max: usize) -> Result<()> {
    if n > max { Err(Limit) } else { Ok(()) }
}

// Charge typed payload, including repeated inherited fields. Parser storage is separate.
struct Budget {
    records: usize,
    bytes: usize,
}

impl Budget {
    fn new() -> Self {
        Self {
            records: RECORDS,
            bytes: CONTEXT,
        }
    }
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(Limit)?;
        Ok(())
    }
}

fn field(s: &str) -> Result<&str> {
    limit(s.len(), FIELD)?;
    if s.is_empty() || s.trim() != s || s.chars().any(char::is_control) {
        return Err(Malformed);
    }
    Ok(s)
}

fn identifier(s: &str) -> Result<&str> {
    if !field(s)?
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(Unsupported);
    }
    Ok(s)
}

fn string(v: &Value) -> Result<&str> {
    field(v.as_str().ok_or(Malformed)?)
}
fn table(v: &Value) -> Result<&Table> {
    v.as_table().ok_or(Malformed)
}
fn text<'a>(t: &'a Table, key: &str) -> Result<Option<&'a str>> {
    t.get(key).map(string).transpose()
}
fn section<'a>(t: &'a Table, key: &str) -> Result<Option<&'a Table>> {
    t.get(key).map(table).transpose()
}
fn list<'a>(t: &'a Table, key: &str, max: usize) -> Result<&'a [Value]> {
    let Some(v) = t.get(key) else { return Ok(&[]) };
    let a = v.as_array().ok_or(Malformed)?;
    limit(a.len(), max)?;
    Ok(a)
}
fn keys(t: &Table, allowed: &[&str]) -> Result<()> {
    if t.keys().all(|k| allowed.contains(&k.as_str())) {
        Ok(())
    } else {
        Err(Unsupported)
    }
}

// Bound structural expansion before TOML allocates tables. Multiline strings are outside this subset.
fn parse(bytes: &[u8], max: usize, remaining: &mut usize) -> Result<Table> {
    limit(bytes.len(), max)?;
    *remaining = remaining.checked_sub(bytes.len()).ok_or(Limit)?;
    let s = std::str::from_utf8(bytes).map_err(|_| Malformed)?;
    let mut syntax = 0;
    let mut nesting = Vec::new();
    let mut depth = 0usize;
    for line in s.lines() {
        let mut quote = None;
        let mut dots = 0;
        let mut chars = line.bytes().peekable();
        while let Some(b) = chars.next() {
            if let Some(q) = quote {
                if q == b'"' && b == b'\\' {
                    chars.next();
                } else if q == b {
                    quote = None;
                }
                continue;
            }
            match b {
                b'#' => break,
                b'"' | b'\'' => {
                    if chars.clone().take(2).eq([b, b]) {
                        return Err(Unsupported);
                    }
                    quote = Some(b);
                }
                b'[' | b'{' => {
                    nesting.push(depth);
                    depth += 1 + dots;
                    dots = 0;
                    limit(depth, DEPTH)?;
                }
                b']' | b'}' => depth = nesting.pop().ok_or(Malformed)?,
                b'.' => {
                    dots += 1;
                    limit(depth + dots, DEPTH)?;
                }
                b',' => dots = 0,
                b'=' => (),
                _ => continue,
            }
            syntax += 1;
            limit(syntax, SYNTAX)?;
        }
        if quote.is_some() {
            return Err(Unsupported);
        }
    }
    if depth != 0 {
        return Err(Malformed);
    }
    let doc: Table = toml::from_str(s).map_err(|_| Malformed)?;
    for value in doc.values() {
        check_depth(value, 0)?;
    }
    Ok(doc)
}

// Count every container below the document root, including implicit dotted tables.
fn check_depth(value: &Value, depth: usize) -> Result<()> {
    match value {
        Value::Table(t) => {
            limit(depth + 1, DEPTH)?;
            for child in t.values() {
                check_depth(child, depth + 1)?;
            }
        }
        Value::Array(a) => {
            limit(depth + 1, DEPTH)?;
            for child in a {
                check_depth(child, depth + 1)?;
            }
        }
        _ => (),
    }
    Ok(())
}

fn path(s: &str) -> Result<()> {
    limit(s.len(), PATH)?;
    limit(s.split('/').count(), COMPONENTS)?;
    if s.trim() != s
        || s.contains(['\\', '*', '?', '[', ']', '{', '}'])
        || s.chars().any(char::is_control)
        || safe_relative_path(s).is_err()
    {
        return Err(Unsupported);
    }
    Ok(())
}

fn parent(s: &str) -> &str {
    s.rsplit_once('/').map_or("", |(p, _)| p)
}
fn join(dir: &str, child: &str) -> String {
    if dir.is_empty() {
        child.to_owned()
    } else {
        format!("{dir}/{child}")
    }
}

fn relative(base: &str, value: &str) -> Result<String> {
    limit(value.len(), PATH)?;
    limit(value.split('/').count(), COMPONENTS)?;
    let mut dir = base;
    let mut rest = value;
    while rest == ".." || rest.starts_with("../") {
        if dir.is_empty() || rest == "../" {
            return Err(Unsupported);
        }
        dir = parent(dir);
        rest = rest.get(3..).unwrap_or("");
    }
    if rest.is_empty() {
        return Ok(dir.to_owned());
    }
    path(rest)?;
    let resolved = join(dir, rest);
    path(&resolved)?;
    Ok(resolved)
}

fn file<'a>(s: &'a Snapshot, name: &str) -> Result<&'a VerifiedFile> {
    path(name)?;
    s.files()
        .iter()
        .find(|f| f.path() == name)
        .ok_or(NotCaptured)
}

struct Scope<'a> {
    snapshot: &'a Snapshot,
    docs: BTreeMap<String, Option<Table>>,
    remaining: usize,
}

impl Scope<'_> {
    fn load(&mut self, dir: &str) -> Result<Option<&Table>> {
        if !self.docs.contains_key(dir) {
            limit(self.docs.len() + 1, FILES)?;
            let f = file(self.snapshot, &join(dir, "Cargo.toml"))?;
            let doc = f
                .blob()
                .map(|(_, _, b)| parse(b, MANIFEST, &mut self.remaining))
                .transpose()?;
            self.docs.insert(dir.to_owned(), doc);
        }
        Ok(self.docs[dir].as_ref())
    }

    fn root(&mut self, dir: &str) -> Result<Option<String>> {
        let mut root = None;
        let mut p = dir;
        loop {
            if let Some(doc) = self.load(p)? {
                if doc.contains_key("project") || doc.contains_key("cargo-features") {
                    return Err(Unsupported);
                }
                let workspace = section(doc, "workspace")?;
                let package = section(doc, "package")?;
                if workspace.is_none() && package.is_none() {
                    return Err(Malformed);
                }
                if workspace.is_some() {
                    if root.is_some() || package.is_some_and(|t| t.contains_key("workspace")) {
                        return Err(Ambiguous);
                    }
                    root = Some(p.to_owned());
                } else if p != dir && package.is_some_and(|t| t.contains_key("workspace")) {
                    return Err(Ambiguous);
                }
            } else if p == dir {
                return Err(Missing);
            }
            if p.is_empty() {
                break;
            }
            p = parent(p);
        }
        Ok(root)
    }
}

fn literal_paths(t: &Table, key: &str, base: &str) -> Result<BTreeSet<String>> {
    let mut dirs = BTreeSet::new();
    for v in list(t, key, MEMBERS)? {
        let s = v.as_str().ok_or(Malformed)?;
        path(s)?;
        let dir = join(base, s);
        path(&dir)?;
        if !dirs.insert(dir) {
            return Err(Ambiguous);
        }
    }
    Ok(dirs)
}

pub(crate) fn interpret<'a>(snapshot: &'a Snapshot, manifest: &str) -> Result<Evidence<'a>> {
    path(manifest)?;
    let dir = parent(manifest);
    if join(dir, "Cargo.toml") != manifest {
        return Err(Unsupported);
    }
    let mut scope = Scope {
        snapshot,
        docs: BTreeMap::new(),
        remaining: TOTAL,
    };
    let root = scope.root(dir)?;
    let base = root.as_deref().unwrap_or(dir);
    let mut members = BTreeSet::new();
    if let Some(ref root) = root {
        let doc = scope.docs[root].as_ref().ok_or(Missing)?;
        let ws = section(doc, "workspace")?.ok_or(Missing)?;
        keys(
            ws,
            &[
                "members",
                "exclude",
                "dependencies",
                "resolver",
                "package",
                "metadata",
                "lints",
            ],
        )?;
        if !matches!(text(ws, "resolver")?, None | Some("1" | "2" | "3")) {
            return Err(Unsupported);
        }
        let excluded = literal_paths(ws, "exclude", root)?;
        members = literal_paths(ws, "members", root)?;
        if members.iter().any(|m| {
            excluded
                .iter()
                .any(|e| m == e || m.strip_prefix(e).is_some_and(|rest| rest.starts_with('/')))
        }) {
            return Err(Ambiguous);
        }
        if !members.contains(dir) && dir != root {
            return Err(Ambiguous);
        }
        for member in &members {
            if scope.root(member)?.as_ref() != Some(root) {
                return Err(Ambiguous);
            }
        }
    }
    let root_doc = scope.docs[base].as_ref().ok_or(Missing)?;
    let ws = section(root_doc, "workspace")?;
    if root_doc.contains_key("package") {
        members.insert(base.to_owned());
    } else {
        keys(root_doc, &["workspace", "profile"])?;
    }
    if !members.contains(dir) {
        return Err(Ambiguous);
    }
    let mut packages = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut version = None;
    for member in &members {
        let doc = scope.docs[member].as_ref().ok_or(Missing)?;
        let pkg = section(doc, "package")?.ok_or(Malformed)?;
        if pkg
            .keys()
            .any(|key| key.ends_with("dependencies") || key == "target")
        {
            return Err(Unsupported);
        }
        let name = identifier(text(pkg, "name")?.ok_or(Malformed)?)?;
        if !names.insert(name) {
            return Err(Ambiguous);
        }
        if let Some(w) = text(pkg, "workspace")? {
            if root.is_none() || relative(member, w)? != base {
                return Err(Ambiguous);
            }
        }
        let v = match pkg.get("version") {
            Some(Value::Table(t)) if t.len() == 1 && flag(t, "workspace", false)? => {
                let defaults = section(ws.ok_or(Missing)?, "package")?.ok_or(Missing)?;
                Some(text(defaults, "version")?.ok_or(Missing)?)
            }
            _ => text(pkg, "version")?,
        };
        if let Some(v) = v {
            semver::Version::parse(v).map_err(|_| Malformed)?;
        }
        if member == dir {
            version = v;
        }
        packages.insert(member.as_str(), name);
    }
    let name = packages[dir];
    let shared = ws
        .map(|w| section(w, "dependencies"))
        .transpose()?
        .flatten();
    let mut budget = Budget::new();
    budget.charge(size_of::<Evidence>() + name.len() + version.map_or(0, str::len))?;
    if let Some(shared) = shared {
        budget.records = budget.records.checked_sub(shared.len()).ok_or(Limit)?;
        for (alias, v) in shared {
            if v.get("optional").is_some() {
                return Err(Unsupported);
            }
            spec(alias, v, base, &packages, &mut budget)?;
        }
    }
    // A path dependency in any member can introduce implicit membership.
    let mut selected = Vec::new();
    for member in &members {
        let manifest = scope.docs[member].as_ref().ok_or(Missing)?;
        let rows = declarations(manifest, member, base, shared, &packages, &mut budget)?;
        if member == dir {
            selected = rows;
        }
    }
    // Only the owning root's lockfile can corroborate this package.
    let lock = lock::read(
        snapshot,
        base,
        name,
        version,
        &mut scope.remaining,
        &mut budget,
    );
    Ok(Evidence {
        snapshot,
        package: file(snapshot, manifest)?,
        workspace: root
            .map(|r| file(snapshot, &join(&r, "Cargo.toml")))
            .transpose()?,
        name: name.into(),
        version: version.map(str::to_owned),
        declarations: selected,
        lock,
    })
}

fn flag(t: &Table, key: &str, default: bool) -> Result<bool> {
    t.get(key)
        .map(|v| v.as_bool().ok_or(Malformed))
        .unwrap_or(Ok(default))
}

fn features(t: &Table, into: &mut BTreeSet<String>, budget: &mut Budget) -> Result<()> {
    let requested = list(t, "features", FEATURES)?;
    limit(into.len() + requested.len(), FEATURES)?;
    for v in requested {
        let s = string(v)?;
        if !s
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || b == b'_' || (i > 0 && b"-.+".contains(&b)))
        {
            return Err(Unsupported);
        }
        budget.charge(size_of::<String>() + s.len())?;
        into.insert(s.to_owned());
    }
    Ok(())
}

fn https(s: &str) -> Result<()> {
    if !s.starts_with("https://") || s.contains(['@', '\\']) || s.chars().any(char::is_whitespace) {
        return Err(Unsupported);
    }
    reqwest::Url::parse(s).map_err(|_| Malformed)?;
    Ok(())
}

fn spec(
    alias: &str,
    v: &Value,
    dir: &str,
    packages: &BTreeMap<&str, &str>,
    budget: &mut Budget,
) -> Result<Declaration> {
    let empty = Table::new();
    let (t, version) = if v.is_str() {
        (&empty, Some(string(v)?))
    } else {
        let t = table(v)?;
        (t, text(t, "version")?)
    };
    keys(
        t,
        &[
            "package",
            "version",
            "path",
            "git",
            "registry",
            "branch",
            "tag",
            "rev",
            "features",
            "optional",
            "default-features",
        ],
    )?;
    let package = identifier(text(t, "package")?.unwrap_or(alias))?;
    identifier(alias)?;
    budget.charge(
        size_of::<Declaration>() + alias.len() + package.len() + version.map_or(0, str::len),
    )?;
    if let Some(req) = version {
        semver::VersionReq::parse(req).map_err(|_| Malformed)?;
    }
    let mut selector = None;
    for key in ["branch", "tag", "rev"] {
        if let Some(s) = text(t, key)? {
            if selector.is_some() {
                return Err(Ambiguous);
            }
            budget.charge(key.len() + s.len())?;
            selector = Some((key.to_owned(), s.to_owned()));
        }
    }
    let source = match (text(t, "git")?, text(t, "path")?, text(t, "registry")?) {
        (Some(url), None, None) => {
            https(url)?;
            let rest = url.strip_prefix("https://").ok_or(Unsupported)?;
            if rest.contains(['?', '#'])
                || !rest
                    .split_once('/')
                    .is_some_and(|(host, p)| !host.is_empty() && !p.is_empty())
            {
                return Err(Unsupported);
            }
            budget.charge(url.len())?;
            Source::Git {
                url: url.into(),
                selector,
            }
        }
        (None, Some(p), None) if selector.is_none() => {
            let target = relative(dir, p)?;
            if target == dir || packages.get(target.as_str()).copied() != Some(package) {
                return Err(Ambiguous);
            }
            budget.charge(target.len())?;
            Source::Path(target)
        }
        (None, None, registry) if selector.is_none() && version.is_some() => {
            budget.charge(registry.map_or(0, str::len))?;
            Source::Registry(registry.map(identifier).transpose()?.map(str::to_owned))
        }
        _ => return Err(Unsupported),
    };
    let mut requested = BTreeSet::new();
    features(t, &mut requested, budget)?;
    Ok(Declaration {
        alias: alias.into(),
        package: package.into(),
        kind: Kind::Normal,
        target: None,
        inherited: false,
        optional: flag(t, "optional", false)?,
        features: requested,
        default_features: flag(t, "default-features", true)?,
        version: version.map(str::to_owned),
        source,
    })
}

fn target_name(s: &str) -> Result<()> {
    let s = field(s)?;
    if let Some(cfg) = s.strip_prefix("cfg(").and_then(|v| v.strip_suffix(')')) {
        if !predicate(cfg, 0)?.is_empty() {
            return Err(Unsupported);
        }
    } else if s == "cfg"
        || !s.split('-').all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    {
        return Err(Unsupported);
    }
    Ok(())
}

// Consume one predicate and leave its delimiter to the enclosing operator.
fn predicate(s: &str, depth: usize) -> Result<&str> {
    let s = s.trim_start_matches(' ');
    let end = s
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(s.len());
    let key = &s[..end];
    let rest = s[end..].trim_start_matches(' ');
    match key {
        "all" | "any" | "not" => {
            limit(depth + 1, DEPTH)?;
            let mut args = rest.strip_prefix('(').ok_or(Unsupported)?;
            loop {
                let tail = predicate(args, depth + 1)?;
                if let Some(end) = tail.strip_prefix(')') {
                    return Ok(end.trim_start_matches(' '));
                }
                if key == "not" {
                    return Err(Unsupported);
                }
                args = tail.strip_prefix(',').ok_or(Unsupported)?;
            }
        }
        "unix" | "windows" => Ok(rest),
        "target_arch"
        | "target_os"
        | "target_env"
        | "target_family"
        | "target_vendor"
        | "target_endian"
        | "target_pointer_width"
        | "target_feature"
        | "target_abi" => {
            let quoted = rest
                .strip_prefix('=')
                .ok_or(Unsupported)?
                .trim_start_matches(' ');
            let (value, tail) = quoted
                .strip_prefix('"')
                .and_then(|v| v.split_once('"'))
                .ok_or(Unsupported)?;
            if (value.is_empty() && !matches!(key, "target_env" | "target_abi"))
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.+".contains(&b))
            {
                return Err(Unsupported);
            }
            Ok(tail.trim_start_matches(' '))
        }
        _ => Err(Unsupported),
    }
}

const SECTIONS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

fn declarations(
    doc: &Table,
    dir: &str,
    base: &str,
    shared: Option<&Table>,
    packages: &BTreeMap<&str, &str>,
    budget: &mut Budget,
) -> Result<Vec<Declaration>> {
    keys(
        doc,
        &[
            "package",
            "workspace",
            "dependencies",
            "dev-dependencies",
            "build-dependencies",
            "target",
            "features",
            "lib",
            "bin",
            "example",
            "test",
            "bench",
            "profile",
            "lints",
            "badges",
        ],
    )?;
    let mut out: Vec<Declaration> = Vec::new();
    let mut identities = BTreeMap::new();
    let mut collect = |t: &Table, target: Option<&str>| -> Result<()> {
        for kind in [Kind::Normal, Kind::Development, Kind::Build] {
            let Some(deps) = section(t, kind.manifest_section())? else {
                continue;
            };
            budget.records = budget.records.checked_sub(deps.len()).ok_or(Limit)?;
            for (alias, v) in deps {
                let mut d = if v.get("workspace").is_some() {
                    let local = table(v)?;
                    keys(
                        local,
                        &["workspace", "optional", "features", "default-features"],
                    )?;
                    if !flag(local, "workspace", false)? {
                        return Err(Unsupported);
                    }
                    let mut d = spec(
                        alias,
                        shared.and_then(|s| s.get(alias)).ok_or(Missing)?,
                        base,
                        packages,
                        budget,
                    )?;
                    d.inherited = true;
                    d.optional = flag(local, "optional", false)?;
                    let default_features = flag(local, "default-features", d.default_features)?;
                    if !default_features && d.default_features {
                        return Err(Unsupported);
                    }
                    d.default_features = default_features;
                    features(local, &mut d.features, budget)?;
                    d
                } else {
                    spec(alias, v, dir, packages, budget)?
                };
                if kind == Kind::Development && d.optional {
                    return Err(Unsupported);
                }
                if matches!(&d.source, Source::Path(p) if p == dir) {
                    return Err(Ambiguous);
                }
                if let Some(&i) = identities.get(alias) {
                    let previous: &Declaration = &out[i];
                    if previous.package != d.package || previous.source != d.source {
                        return Err(Ambiguous);
                    }
                } else {
                    identities.insert(alias.clone(), out.len());
                }
                d.kind = kind;
                budget.charge(target.map_or(0, str::len))?;
                d.target = target.map(str::to_owned);
                out.push(d);
            }
        }
        Ok(())
    };
    collect(doc, None)?;
    if let Some(targets) = section(doc, "target")? {
        limit(targets.len(), TARGETS)?;
        for (target, v) in targets {
            target_name(target)?;
            let t = table(v)?;
            keys(t, &SECTIONS)?;
            collect(t, Some(target))?;
        }
    }
    Ok(out)
}
