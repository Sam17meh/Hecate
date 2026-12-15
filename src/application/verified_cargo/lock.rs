use super::*;

const PACKAGES: usize = 4096;
const EDGES: usize = 16_384;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Package {
    pub name: String,
    pub version: String,
    pub source: Option<String>,
}

pub(crate) struct Lock<'a> {
    pub file: &'a VerifiedFile,
    pub version: i64,
    pub packages: Vec<Package>,
    direct: Result<BTreeSet<usize>>,
}

impl Lock<'_> {
    // Only edges recorded by this lockfile. Aliases, features and freshness remain unknown.
    pub(crate) fn direct(&self) -> Result<impl Iterator<Item = &Package>> {
        Ok(self
            .direct
            .as_ref()
            .map_err(|e| *e)?
            .iter()
            .map(|&i| &self.packages[i]))
    }
}

pub(super) fn read<'a>(
    snapshot: &'a Snapshot,
    base: &str,
    name: &str,
    version: Option<&str>,
    remaining: &mut usize,
    budget: &mut Budget,
) -> Result<Lock<'a>> {
    let file = file(snapshot, &join(base, "Cargo.lock"))?;
    let (_, _, bytes) = file.blob().ok_or(Missing)?;
    let doc = parse(bytes, LOCK, remaining)?;
    let (version, packages, direct) = records(&doc, name, version, budget)?;
    Ok(Lock {
        file,
        version,
        packages,
        direct,
    })
}

type Records = (i64, Vec<Package>, Result<BTreeSet<usize>>);

fn records(doc: &Table, name: &str, version: Option<&str>, budget: &mut Budget) -> Result<Records> {
    keys(doc, &["version", "package"])?;
    let format = doc
        .get("version")
        .and_then(Value::as_integer)
        .ok_or(Malformed)?;
    if !matches!(format, 3 | 4) {
        return Err(Unsupported);
    }
    let rows = list(doc, "package", PACKAGES)?;
    if rows.is_empty() {
        return Err(Malformed);
    }
    let mut packages = Vec::new();
    let mut index = BTreeMap::new();
    let mut identities = BTreeSet::new();
    let mut owner = None;
    let mut remaining = EDGES;
    for (i, row) in rows.iter().enumerate() {
        let t = table(row)?;
        keys(
            t,
            &["name", "version", "source", "checksum", "dependencies"],
        )?;
        let n = identifier(text(t, "name")?.ok_or(Malformed)?)?;
        let v = text(t, "version")?.ok_or(Malformed)?;
        semver::Version::parse(v).map_err(|_| Malformed)?;
        let source = text(t, "source")?;
        if let Some(s) = source {
            let (kind, url) = s.split_once('+').ok_or(Malformed)?;
            https(url)?;
            if url.contains(['(', ')']) {
                return Err(Unsupported);
            }
            match kind {
                "registry" | "sparse" if !url.contains(['?', '#']) => (),
                "git"
                    if url.split_once('#').is_some_and(|(_, id)| {
                        id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
                    }) =>
                {
                    ()
                }
                _ => return Err(Unsupported),
            }
        }
        if let Some(hash) = text(t, "checksum")? {
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Malformed);
            }
        }
        if !identities.insert((n, v, source)) {
            return Err(Ambiguous);
        }
        remaining = remaining
            .checked_sub(list(t, "dependencies", remaining)?.len())
            .ok_or(Limit)?;
        if n == name && source.is_none() && version == Some(v) {
            owner = Some(i);
        }
        budget.charge(size_of::<Package>() + n.len() + v.len() + source.map_or(0, str::len))?;
        let mut add = |key| {
            index
                .entry(key)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(i));
        };
        add(n.to_owned());
        add(format!("{n} {v}"));
        if let Some(s) = source {
            add(format!("{n} {v} ({s})"));
        }
        packages.push(Package {
            name: n.into(),
            version: v.into(),
            source: source.map(str::to_owned),
        });
    }
    let mut direct = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let mut seen = BTreeSet::new();
        for edge in list(table(row)?, "dependencies", EDGES)? {
            let key = edge.as_str().ok_or(Malformed)?;
            limit(key.len(), FIELD)?;
            let to = index.get(key).ok_or(Missing)?.ok_or(Ambiguous)?;
            if Some(i) == owner {
                budget.charge(size_of::<usize>())?;
            }
            if to == i || !seen.insert(to) {
                return Err(Malformed);
            }
        }
        if Some(i) == owner {
            direct = seen;
        }
    }
    Ok((format, packages, owner.map(|_| direct).ok_or(Missing)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check(s: &str) -> Result<Records> {
        records(
            &parse(s.as_bytes(), LOCK, &mut TOTAL.clone())?,
            "app",
            Some("1.0.0"),
            &mut Budget::new(),
        )
    }
    const DOC: &str = "version=3\n[[package]]\nname='app'\nversion='1.0.0'\ndependencies=['dep 2.0.0']\n[[package]]\nname='dep'\nversion='2.0.0'\n[[package]]\nname='other'\nversion='2.0.0'\n";
    #[test]
    fn formats_and_exact_owner_edges() {
        for v in [3, 4] {
            let (format, packages, direct) =
                check(&DOC.replace("version=3", &format!("version={v}"))).unwrap();
            assert_eq!(format, v);
            assert_eq!(packages.len(), 3);
            assert_eq!(direct.unwrap(), BTreeSet::from([1]));
        }
        for bad in ["version=2", "version=5", "version='4'"] {
            assert!(check(&DOC.replace("version=3", bad)).is_err());
        }
        for bad in ["dep 3.0.0", "dep 2.0.0 (wrong)", "app", "missing"] {
            assert!(check(&DOC.replace("dep 2.0.0", bad)).is_err());
        }
        let external = DOC.replace(
            "name='app'",
            "name='app'\nsource='registry+https://example.org'",
        );
        assert_eq!(check(&external).unwrap().2, Err(Missing));
        assert_eq!(
            check(&DOC.replace("1.0.0", "1.0.1")).unwrap().2,
            Err(Missing)
        );
    }

    #[test]
    fn exact_reference_length_and_first_over() {
        for len in [FIELD, FIELD + 1] {
            let prefix = "dep 2.0.0 (registry+https://example.org/";
            let suffix = "x".repeat(len - prefix.len() - 1);
            let doc = DOC
                .replace("dep 2.0.0", &format!("{prefix}{suffix})"))
                .replace(
                    "name='dep'",
                    &format!("name='dep'\nsource='registry+https://example.org/{suffix}'"),
                );
            assert_eq!(
                check(&doc).map(|_| ()),
                if len == FIELD { Ok(()) } else { Err(Limit) }
            );
        }
    }

    #[test]
    fn source_disambiguates_equal_versions() {
        let both = DOC.replace(
            "name='other'",
            "name='dep'\nsource='registry+https://example.org'",
        );
        assert_eq!(check(&both), Err(Ambiguous));
        let qualified = both.replace("dep 2.0.0", "dep 2.0.0 (registry+https://example.org)");
        assert_eq!(check(&qualified).unwrap().2.unwrap(), BTreeSet::from([2]));
        assert_eq!(check(&DOC.replace("other", "dep")), Err(Ambiguous));
    }

    #[test]
    fn package_and_edge_budgets() {
        let mut doc = "version=4\n".to_owned();
        for i in 0..PACKAGES {
            doc.push_str(&format!("[[package]]\nname='p{i}'\nversion='1.0.0'\n"));
        }
        let mut t = parse(doc.as_bytes(), LOCK, &mut TOTAL.clone()).unwrap();
        let rows = t.get_mut("package").unwrap().as_array_mut().unwrap();
        rows.push(rows[0].clone());
        assert_eq!(
            records(&t, "p0", Some("1.0.0"), &mut Budget::new()),
            Err(Limit)
        );
        let rows = t.get_mut("package").unwrap().as_array_mut().unwrap();
        rows.pop();
        for i in 0..4 {
            rows[i].as_table_mut().unwrap().insert(
                "dependencies".into(),
                Value::Array(
                    (0..PACKAGES)
                        .filter(|&j| j != i)
                        .map(|j| Value::String(format!("p{j}")))
                        .collect(),
                ),
            );
        }
        rows[4].as_table_mut().unwrap().insert(
            "dependencies".into(),
            Value::Array((0..4).map(|j| Value::String(format!("p{j}"))).collect()),
        );
        assert!(records(&t, "p0", Some("1.0.0"), &mut Budget::new()).is_ok());
        t.get_mut("package").unwrap().as_array_mut().unwrap()[5]
            .as_table_mut()
            .unwrap()
            .insert("dependencies".into(), Value::Array(vec!["p1".into()]));
        assert_eq!(
            records(&t, "p0", Some("1.0.0"), &mut Budget::new()),
            Err(Limit)
        );
    }
}
