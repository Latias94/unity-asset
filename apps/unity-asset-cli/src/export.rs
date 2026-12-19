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

type Save<'a> = Box<dyn FnOnce(&Path) -> Result<()> + 'a>;
struct Artifact<'a> {
    extension: &'static str,
    status: Status,
    save: Save<'a>,
    reason: Option<String>,
}
impl<'a> Artifact<'a> {
    fn bytes(extension: &'static str, status: Status, data: impl AsRef<[u8]> + 'a) -> Self {
        Self {
            extension,
            status,
            save: Box::new(move |p| Ok(fs::write(p, data)?)),
            reason: None,
        }
    }
}

fn publish(path: &Path, replace: bool, save: Save<'_>) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().context("missing output directory")?;
    fs::create_dir_all(parent)?;
    ensure!(
        !parent.is_symlink() && !path.is_symlink(),
        "refusing symlink output"
    );
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let temp = loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".unity-{}-{next}.{extension}", std::process::id()));
        match fs::File::create_new(&candidate) {
            Ok(_) => break candidate,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let result = save(&temp).and_then(|()| {
        if replace {
            fs::rename(&temp, path)?;
        } else {
            fs::hard_link(&temp, path)?;
        }
        Ok(())
    });
    if !replace || result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

type History = HashMap<PathBuf, HashMap<String, Record>>;
struct Batch<'a> {
    args: &'a Export,
    history: History,
    resolver: Resolver,
    manifest: PathBuf,
    planning: bool,
    settings: String,
    hashes: std::sync::Mutex<HashMap<PathBuf, String>>,
}
impl Batch<'_> {
    fn hash(&self, path: &Path) -> Result<String> {
        if let Some(hash) = self.hashes.lock().unwrap().get(path) {
            return Ok(hash.clone());
        }
        let hash = fingerprint(path)?;
        self.hashes
            .lock()
            .unwrap()
            .insert(path.into(), hash.clone());
        Ok(hash)
    }
    fn process(&self, path: &Path, dir: &Path) -> Vec<Record> {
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
                        #[cfg(feature = "decode")]
                        if self.args.decode && matches!(cid, 23 | 137) {
                            let folder = dir.join(&stem);
                            self.emit(&mut rows, row, &folder, "renderer", |_| {
                                Ok(Artifact {
                                    extension: "obj",
                                    status: Status::Decoded,
                                    reason: None,
                                    save: Box::new(|path| {
                                        let root = path.parent().context("renderer folder")?;
                                        unity_asset::export_mesh_renderer(&env, id, root)?;
                                        Ok(())
                                    }),
                                })
                            });
                            continue;
                        }
                        self.emit(&mut rows, row, dir, &stem, |_row| {
                            #[cfg(feature = "decode")]
                            if self.args.decode {
                                let streams = Default::default();
                                if let Some(artifact) =
                                    media::decode(&env, id, cid, &streams, self.args.audio_format)?
                                {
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
            rows.push(source)
        }
        rows
    }
    fn emit<'a>(
        &self,
        rows: &mut Vec<Record>,
        mut row: Record,
        dir: &Path,
        stem: &str,
        make: impl FnOnce(&mut Record) -> Result<Artifact<'a>>,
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
        if let Some(r) = old.filter(|r| {
            !self.planning
                && self.args.resume.is_some()
                && !r.status.failed()
                && r.fingerprint == row.fingerprint
                && r.decode == row.decode
                && r.settings == row.settings
                && r.dependencies == row.dependencies
                && r.streams.iter().all(|(path, hash)| {
                    row.source
                        .parent()
                        .is_some_and(|root| path.canonicalize().is_ok_and(|p| p.starts_with(root)))
                        && self.hash(path).is_ok_and(|current| current == *hash)
                })
                && r.related
                    .iter()
                    .all(|path| path.parent() == Some(dir) && path.is_file())
                && r.output
                    .as_ref()
                    .and_then(|path| path.file_stem())
                    .is_some_and(|name| name == stem)
                && r.output
                    .as_ref()
                    .is_some_and(|p| p.parent() == Some(dir) && p.is_file())
        }) {
            rows.push(r.clone());
            return;
        }
        match make(&mut row) {
            Err(e) => row.fail(Status::DecodeError, e),
            Ok(artifact) => {
                let path = dir.join(format!("{stem}.{}", artifact.extension));
                row.status = artifact.status;
                row.reason = artifact.reason;
                if !self.args.dry_run && !self.planning {
                    let replace = self.args.overwrite
                        || old.is_some_and(|r| {
                            r.output.as_ref() == Some(&path)
                                && self.args.resume.is_some()
                                && !r.status.failed()
                        });
                    let result = (|| -> Result<()> {
                        ensure!(path != self.manifest, "output collides with manifest");
                        if matches!(row.class_id, Some(23 | 137)) && artifact.extension == "obj" {
                            let parent = dir.parent().context("renderer output parent")?;
                            fs::create_dir_all(parent)?;
                            ensure!(
                                !parent.is_symlink() && !dir.is_symlink(),
                                "refusing symlink output"
                            );
                            let stage = parent.join(format!(
                                ".renderer-{}-{}",
                                std::process::id(),
                                dir.file_name().unwrap().to_string_lossy()
                            ));
                            fs::create_dir(&stage)?;
                            let result = (|| -> Result<()> {
                                (artifact.save)(&stage.join("renderer.obj"))?;
                                let files =
                                    fs::read_dir(&stage)?.collect::<std::io::Result<Vec<_>>>()?;
                                for file in &files {
                                    let dest = dir.join(file.file_name());
                                    ensure!(
                                        dest != self.manifest
                                            && !dest.is_symlink()
                                            && (replace || !dest.exists()),
                                        "renderer output collision"
                                    );
                                    if dest != path {
                                        row.related.push(dest);
                                    }
                                }
                                if !dir.exists() {
                                    fs::rename(&stage, dir)?;
                                } else {
                                    for file in files {
                                        fs::rename(file.path(), dir.join(file.file_name()))?;
                                    }
                                }
                                Ok(())
                            })();
                            if stage.exists() {
                                let _ = fs::remove_dir_all(stage);
                            }
                            return result;
                        }
                        publish(&path, replace, artifact.save)
                    })();
                    if let Err(e) = result {
                        row.fail(Status::WriteError, e.context(path.display().to_string()))
                    }
                }
                row.output = Some(path);
            }
        }
        rows.push(row)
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
    let mut batch = Batch {
        args: &args,
        history,
        resolver,
        manifest,
        settings,
        hashes: Default::default(),
        planning: true,
    };
    // Only directories that could contain the manifest need an extra pass
    // to determine decoded file extensions. Never publish during this pass.
    for (path, dir) in &inputs {
        let key = destination_key(dir)?;
        ensure!(
            !key.starts_with(&manifest_key),
            "manifest conflicts with export directory"
        );
        // A pre-existing file symlink can point outside its source directory.
        let mut alias = false;
        if dir.is_dir() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                if entry.file_type()?.is_symlink()
                    && destination_key(&entry.path())? == manifest_key
                {
                    alias = true;
                    break;
                }
            }
        }
        if !alias && !manifest_key.starts_with(&key) {
            continue;
        }
        for row in batch.process(path, dir) {
            if let Some(output) = row.output {
                ensure!(
                    !manifest_key.starts_with(destination_key(&output)?),
                    "output collides with manifest: {}",
                    output.display()
                );
            }
        }
        if args.resume.is_some()
            && let Some(records) = batch.history.get(path)
        {
            for output in records
                .values()
                .filter_map(|r| r.output.as_ref())
                .filter(|p| p.parent() == Some(dir))
            {
                ensure!(
                    destination_key(output)? != manifest_key,
                    "resume output collides with manifest"
                );
            }
        }
    }
    batch.planning = false;
    let reports = scan::pool(jobs)?.install(|| {
        inputs
            .par_iter()
            .map(|(path, dir)| batch.process(path, dir))
            .collect::<Vec<_>>()
    });
    let mut rows: Vec<_> = reports.into_iter().flatten().collect();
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
        std::io::stdout().write_all(&records)?;
    } else {
        publish(
            &batch.manifest,
            true,
            Box::new(|temp| Ok(fs::write(temp, &records)?)),
        )?;
    }
    ensure!(
        missing.is_empty() && (failed == 0 || args.continue_on_error),
        "{failed} export failures"
    );
    Ok(())
}
