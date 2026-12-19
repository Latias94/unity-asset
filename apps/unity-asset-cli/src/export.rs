use crate::{
    cli::Export,
    commands::registry::{self, Resolver},
    scan,
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};
use unity_asset::{ObjectId, class_name, save::destination_key};
use unity_asset_binary::{ReadOptions, sniff_unity_file_kind_with_len};
#[cfg(feature = "decode")]
mod media;
mod publish;

/// Allocate before dispatching workers. Append extensions to the complete stem,
/// including any dots in the original name and the signed identity suffix.
#[derive(Default)]
struct PathAllocator(HashSet<String>);
impl PathAllocator {
    fn allocate(&mut self, name: &str, suffix: &str) -> String {
        let mut base: String = name
            .chars()
            .take(48)
            .map(|c| {
                if c.is_alphanumeric() || "-_.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        base = base.trim_matches('.').to_owned();
        let first = base
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if base.is_empty()
            || matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || first.starts_with("COM")
            || first.starts_with("LPT")
        {
            base.insert(0, '_')
        }
        let mut candidate = format!("{base}{suffix}");
        for n in 2.. {
            if self.0.insert(candidate.to_lowercase()) {
                break;
            }
            candidate = format!("{base}_{n}{suffix}");
        }
        candidate
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Raw,
    NotApplicable,
    Decoded,
    Partial,
    ExtractedContainer,
    DecodeError,
    SourceError,
    WriteError,
}
impl Status {
    fn failed(self) -> bool {
        matches!(
            self,
            Self::DecodeError | Self::SourceError | Self::WriteError
        )
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    source: PathBuf,
    fingerprint: String,
    decode: bool,
    // Hash of the decoder version, options and ordered registry file fingerprints.
    #[serde(default)]
    settings: String,
    #[serde(default)]
    dependencies: BTreeMap<PathBuf, String>,
    #[serde(default)]
    streams: BTreeMap<PathBuf, String>,
    #[serde(default)]
    related: Vec<PathBuf>,
    key: String,
    path_id: Option<i64>,
    class_id: Option<i32>,
    output: Option<PathBuf>,
    status: Status,
    reason: Option<String>,
}
impl Record {
    fn fail(&mut self, status: Status, error: anyhow::Error) {
        self.status = status;
        self.reason = Some(format!("{error:#}"));
    }
}
// A stable content checksum catches replacements even with unchanged mtime and length.
fn fingerprint(p: &Path) -> Result<String> {
    checksum(BufReader::new(fs::File::open(p)?))
}
fn checksum(mut file: impl BufRead) -> Result<String> {
    let mut hash = 0xcbf29ce484222325u64;
    loop {
        let bytes = file.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        for &b in bytes {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x100000001b3)
        }
        let len = bytes.len();
        file.consume(len);
    }
    Ok(format!("fnv1a64:{hash:016x}"))
}
fn registry_fingerprints(paths: &[PathBuf]) -> Result<Vec<(PathBuf, String)>> {
    let mut fingerprints = Vec::new();
    // Keep registry priority, but make directory enumeration deterministic.
    for path in paths {
        let path = path.canonicalize()?;
        if path.is_file() {
            fingerprints.push((path.clone(), fingerprint(&path)?));
            continue;
        }
        let sub = path.join("InfoJson");
        let mut files = BTreeSet::new();
        for entry in fs::read_dir(if sub.is_dir() { sub } else { path })? {
            let p = entry?.path();
            if p.is_file()
                && p.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("json") || e.eq_ignore_ascii_case("dll")
                })
            {
                files.insert(p);
            }
        }
        for p in files {
            fingerprints.push((p.clone(), fingerprint(&p)?));
        }
    }
    Ok(fingerprints)
}

struct Artifact {
    extension: &'static str,
    status: Status,
    data: Vec<u8>,
    related: BTreeMap<String, Vec<u8>>,
    reason: Option<String>,
}
impl Artifact {
    fn bytes(extension: &'static str, status: Status, data: impl Into<Vec<u8>>) -> Self {
        Self {
            extension,
            status,
            data: data.into(),
            related: BTreeMap::new(),
            reason: None,
        }
    }
}
struct Planned {
    row: Record,
    artifact: Option<Artifact>,
    stale: Vec<PathBuf>,
}

type History = HashMap<PathBuf, HashMap<String, Record>>;
struct Batch<'a> {
    args: &'a Export,
    history: History,
    resolver: Resolver,
    settings: String,
    hashes: std::sync::Mutex<HashMap<PathBuf, String>>,
}
impl Batch<'_> {
    fn hash(&self, path: &Path) -> Result<String> {
        if let Some(hash) = self
            .hashes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(path)
        {
            return Ok(hash.clone());
        }
        let hash = fingerprint(path)?;
        self.hashes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(path.into(), hash.clone());
        Ok(hash)
    }
    fn process(&self, path: &Path, dir: &Path) -> Vec<Planned> {
        let mut rows = vec![];
        let mut source = Record {
            source: path.into(),
            fingerprint: String::new(),
            decode: self.args.decode,
            settings: self.settings.clone(),
            dependencies: BTreeMap::new(),
            streams: BTreeMap::new(),
            related: vec![],
            key: String::new(),
            path_id: None,
            class_id: None,
            output: None,
            status: Status::SourceError,
            reason: None,
        };
        let result = (|| -> Result<()> {
            source.fingerprint = self.hash(path)?;
            let kind = sniff_unity_file_kind_with_len(&scan::prefix(path)?, path.metadata()?.len())
                .context("unrecognized Unity binary input")?;
            ensure!(self.args.kind.accepts(kind), "file does not match --kind");
            let env = registry::environment(path, self.resolver.clone())?;
            for dependency in env.sources().iter().filter(|s| s.is_dependency) {
                let path = dependency.origin.path();
                source.dependencies.insert(path.into(), self.hash(path)?);
            }
            let mut names = PathAllocator::default();
            let opts = ReadOptions {
                resolver: self.resolver.schema.as_deref(),
                use_builtin_tpk: self.resolver.builtin,
                ..Default::default()
            };
            let mut cascade = BTreeSet::new();
            if self.args.cascade
                && (self.args.class_id.is_empty() || self.args.class_id.contains(&1))
            {
                let graph = unity_asset::ObjectGraph::binary(&env)?;
                for root in env.objects()? {
                    if let ObjectId::Binary {
                        source,
                        file_index,
                        path_id,
                    } = root
                        && env
                            .source(source)?
                            .serialized_file(file_index)?
                            .object(path_id)
                            .is_some_and(|handle| handle.info().class_id.0 == 1)
                    {
                        cascade.extend(graph.closure(&root));
                    }
                }
            }
            for src in env
                .sources()
                .iter()
                .filter(|s| !s.is_dependency || !cascade.is_empty())
            {
                for (file_index, f) in src.serialized_files() {
                    for h in f.handles() {
                        let o = h.info();
                        let cid = o.class_id.0;
                        let id = ObjectId::Binary {
                            source: src.id,
                            file_index,
                            path_id: o.path_id,
                        };
                        if !cascade.contains(&id)
                            && (src.is_dependency
                                || !self.args.class_id.is_empty()
                                    && !self.args.class_id.contains(&cid))
                        {
                            continue;
                        }
                        let row = Record {
                            key: env.locator(id)?.to_string(),
                            path_id: Some(o.path_id.0),
                            class_id: Some(cid),
                            ..source.clone()
                        };
                        let name = h
                            .peek_name_with_options(opts)
                            .ok()
                            .flatten()
                            .filter(|x| !x.is_empty())
                            .unwrap_or_else(|| class_name(cid).unwrap_or("Object").into());
                        let stem = names.allocate(
                            &name,
                            &format!("_{}_{}_{}", src.id.0, file_index, o.path_id),
                        );
                        let folder;
                        let (dir, stem) = if self.args.decode && matches!(cid, 23 | 137) {
                            folder = dir.join(&stem);
                            (folder.as_path(), "renderer")
                        } else {
                            (dir, stem.as_str())
                        };
                        self.emit(&mut rows, row, dir, stem, |_row| {
                            #[cfg(feature = "decode")]
                            if self.args.decode {
                                let streams = Default::default();
                                if let Some(artifact) = media::decode(
                                    &env,
                                    id,
                                    cid,
                                    &streams,
                                    self.args.audio_format,
                                    opts,
                                )? {
                                    for path in streams.into_inner() {
                                        _row.streams.insert(path.clone(), self.hash(&path)?);
                                    }
                                    return Ok(artifact);
                                }
                                return Ok(Artifact::bytes(
                                    "bin",
                                    Status::NotApplicable,
                                    h.raw_data(),
                                ));
                            }
                            Ok(Artifact::bytes("bin", Status::Raw, h.raw_data()))
                        });
                    }
                }
                // The environment expands serialized WebFile children. Preserve loose entries too.
                if let Some(web) = src.web_file().filter(|_| self.args.class_id.is_empty()) {
                    for (i, n) in web.files().iter().enumerate() {
                        if env.sources().iter().any(|child| {
                            child.origin.entry() == Some(&n.name)
                                && child.serialized_files().next().is_some()
                        }) {
                            continue;
                        }
                        let stem = names.allocate(&n.name, &format!("_entry_{i}"));
                        let row = Record {
                            key: format!("entry:{i}"),
                            ..source.clone()
                        };
                        let data = web.entry(i)?;
                        self.emit(&mut rows, row, dir, &stem, |_| {
                            Ok(Artifact::bytes("bin", Status::Raw, data.as_bytes()))
                        });
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            source.fail(Status::SourceError, e);
            rows.push(Planned {
                row: source,
                artifact: None,
                stale: vec![],
            });
        }
        rows
    }
    fn emit(
        &self,
        rows: &mut Vec<Planned>,
        mut row: Record,
        dir: &Path,
        stem: &str,
        make: impl FnOnce(&mut Record) -> Result<Artifact>,
    ) {
        let records = self.history.get(&row.source);
        let old = records.and_then(|h| h.get(&row.key));
        if self.args.retry_failed_from.is_some()
            && !old.is_some_and(|r| r.status.failed())
            && !records
                .and_then(|h| h.get(""))
                .is_some_and(|r| r.status.failed())
        {
            return;
        }
        let artifact = match make(&mut row) {
            Err(error) => {
                row.fail(Status::DecodeError, error);
                None
            }
            Ok(mut artifact) => {
                row.output = Some(dir.join(format!("{stem}.{}", artifact.extension)));
                row.related = artifact.related.keys().map(|name| dir.join(name)).collect();
                row.status = artifact.status;
                row.reason = artifact.reason.take();
                Some(artifact)
            }
        };
        rows.push(Planned {
            row,
            artifact,
            stale: vec![],
        });
    }
    fn finish(&self, planned: Planned) -> Record {
        let Planned {
            mut row,
            artifact,
            stale,
        } = planned;
        let (Some(artifact), Some(path)) = (artifact, row.output.as_deref()) else {
            return row;
        };
        if self.args.dry_run {
            return row;
        }
        let previous = self
            .history
            .get(&row.source)
            .and_then(|records| records.get(&row.key))
            .filter(|old| {
                self.args.resume.is_some() && !old.status.failed() && old.output == row.output
            });
        if previous.is_some_and(|old| {
            old.fingerprint == row.fingerprint
                && old.settings == row.settings
                && old.decode == row.decode
                && old.dependencies == row.dependencies
                && old.streams == row.streams
                && old.related == row.related
                && old.status == row.status
                && row
                    .related
                    .iter()
                    .chain(&row.output)
                    .all(|file| file.is_file() && !file.is_symlink())
        }) {
            return row;
        }
        let replace = self.args.overwrite || previous.is_some();
        if let Err(error) = publish::artifact(path, artifact, replace, stale) {
            row.fail(
                Status::WriteError,
                error.context(path.display().to_string()),
            );
        }
        row
    }
}

pub fn run(args: Export, jobs: usize, resolver: Resolver, registries: &[PathBuf]) -> Result<()> {
    #[cfg(not(feature = "decode"))]
    ensure!(
        !args.decode,
        "--decode requires rebuilding unity-asset-cli with --features decode"
    );
    let mut history = History::new();
    if let Some(p) = args.resume.as_ref().or(args.retry_failed_from.as_ref()) {
        for line in BufReader::new(fs::File::open(p)?).lines() {
            let row: Record = serde_json::from_str(&line?).context("invalid export manifest")?;
            history
                .entry(row.source.clone())
                .or_default()
                .insert(row.key.clone(), row);
        }
    }
    let manifest = args
        .manifest
        .clone()
        .unwrap_or_else(|| args.output.join("manifest.jsonl"));
    let mut dirs = PathAllocator::default();
    let manifest_key = destination_key(&manifest)?;
    let mut inputs = vec![];
    let paths = if args.retry_failed_from.is_some() {
        if args.input.path().exists() {
            scan::binary_candidates(args.input.path(), args.kind)?
        } else {
            vec![]
        }
    } else {
        scan::binary(args.input.path(), args.kind)?
    };
    for path in paths {
        let dir = dirs.allocate(
            &path
                .file_name()
                .context("missing file name")?
                .to_string_lossy(),
            "",
        );
        let path = path.canonicalize()?;
        ensure!(
            manifest_key != destination_key(&path)?,
            "manifest would overwrite input"
        );
        if args.retry_failed_from.is_some()
            && !history
                .get(&path)
                .is_some_and(|h| h.values().any(|r| r.status.failed()))
        {
            continue;
        }
        inputs.push((path, args.output.join(dir)));
    }
    let registry = registry_fingerprints(registries)?;
    let assembly_inputs = registry_fingerprints(&resolver.inputs)?;
    let key_hash = resolver
        .limits
        .unitycn_key
        .map(|key| checksum(&key[..]))
        .transpose()?;
    let settings = serde_json::to_vec(&(
        env!("CARGO_PKG_VERSION"),
        args.decode,
        &registry,
        assembly_inputs,
        key_hash,
        resolver.builtin,
        args.audio_format,
        args.cascade,
    ))?;
    let settings = checksum(&settings[..])?;
    let batch = Batch {
        args: &args,
        history,
        resolver,
        settings,
        hashes: Default::default(),
    };
    let pool = scan::pool(jobs)?;
    let mut plans = pool.install(|| {
        inputs
            .par_iter()
            .map(|(path, dir)| batch.process(path, dir))
            .collect::<Vec<_>>()
    });
    for ((path, dir), planned) in inputs.iter().zip(&mut plans) {
        ensure!(
            !destination_key(dir)?.starts_with(&manifest_key),
            "manifest conflicts with export directory"
        );
        for item in planned.iter_mut() {
            if (args.overwrite || args.resume.is_some())
                && let (Some(output), Some(artifact)) = (&item.row.output, &item.artifact)
            {
                item.stale = publish::stale_textures(output, artifact)?;
                for file in &item.stale {
                    ensure!(
                        destination_key(file)? != manifest_key,
                        "stale output collides with manifest"
                    );
                }
            }
        }
        let previous = batch
            .history
            .get(path)
            .into_iter()
            .flat_map(|records| records.values());
        for row in planned.iter().map(|item| &item.row).chain(previous) {
            for output in row.output.iter().chain(&row.related) {
                let key = destination_key(output)?;
                ensure!(
                    !manifest_key.starts_with(&key) && !key.starts_with(&manifest_key),
                    "output collides with manifest: {}",
                    output.display()
                );
            }
        }
    }
    let mut rows = pool.install(|| {
        plans
            .into_par_iter()
            .flat_map_iter(|items| items.into_iter().map(|item| batch.finish(item)))
            .collect::<Vec<_>>()
    });
    let mut missing = BTreeMap::new();
    if args.retry_failed_from.is_some() {
        for row in batch
            .history
            .values()
            .flat_map(|h| h.values())
            .filter(|r| r.status.failed())
        {
            missing.insert((row.source.clone(), row.key.clone()), row);
        }
        for row in &rows {
            missing.remove(&(row.source.clone(), row.key.clone()));
            missing.remove(&(row.source.clone(), String::new()));
        }
        for old in missing.values() {
            let mut row = (*old).clone();
            row.output = None;
            row.fail(
                Status::SourceError,
                anyhow::anyhow!("retry target not found in current input: {}", row.key),
            );
            rows.push(row);
        }
    }
    let mut failed = 0;
    let mut records = Vec::new();
    for row in rows {
        if row.status.failed() {
            failed += 1;
            eprintln!(
                "{} {:?}: {}",
                row.source.display(),
                row.path_id,
                row.reason.as_deref().unwrap_or_default()
            )
        }
        serde_json::to_writer(&mut records, &row)?;
        writeln!(records)?;
    }
    if args.dry_run {
        crate::commands::write_stdout(&records)?;
    } else {
        publish::single(&manifest, &records, true)?;
    }
    ensure!(
        missing.is_empty() && (failed == 0 || args.continue_on_error),
        "{failed} export failures"
    );
    Ok(())
}
