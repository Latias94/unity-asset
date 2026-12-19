use crate::{
    cli::Export,
    commands::registry::{self, Resolver},
    scan,
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};
use unity_asset::{ObjectId, class_name};
use unity_asset_binary::{ReadOptions, sniff_unity_file_kind_prefix};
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
    let mut file = BufReader::new(fs::File::open(p)?);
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
}
impl Batch<'_> {
    fn process(&self, path: &Path, dir: &Path) -> Vec<Record> {
        let mut rows = vec![];
        let mut source = Record {
            source: path.into(),
            fingerprint: String::new(),
            decode: self.args.decode,
            key: String::new(),
            path_id: None,
            class_id: None,
            output: None,
            status: Status::SourceError,
            reason: None,
        };
        let result = (|| -> Result<()> {
            source.fingerprint = fingerprint(path)?;
            let kind = sniff_unity_file_kind_prefix(&scan::prefix(path)?)
                .context("unrecognized Unity binary input")?;
            ensure!(self.args.kind.accepts(kind), "file does not match --kind");
            let env = registry::environment(path, self.resolver.clone())?;
            let mut names = PathAllocator::default();
            let opts = ReadOptions {
                resolver: self.resolver.as_deref(),
                ..Default::default()
            };
            for src in env.sources().iter().filter(|s| !s.is_dependency) {
                for (file_index, f) in src.serialized_files() {
                    for h in f.handles() {
                        let o = h.info();
                        let cid = o.class_id.0;
                        if !self.args.class_id.is_empty() && !self.args.class_id.contains(&cid) {
                            continue;
                        }
                        let id = ObjectId::Binary {
                            source: src.id,
                            file_index,
                            path_id: o.path_id,
                        };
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
                        self.emit(&mut rows, row, dir, &stem, || {
                            #[cfg(feature = "decode")]
                            if self.args.decode {
                                if let Some(artifact) = media::decode(&env, id, cid)? {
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
                        self.emit(&mut rows, row, dir, &stem, || {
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
        make: impl FnOnce() -> Result<Artifact<'a>>,
    ) {
        let records = self.history.get(&row.source);
        let old = records.and_then(|h| h.get(&row.key));
        if self.args.retry_failed_from.is_some()
            && !old.is_some_and(|r| r.status.failed())
            && !records.is_some_and(|h| h.contains_key(""))
        {
            return;
        }
        if let Some(r) = old.filter(|r| {
            self.args.resume.is_some()
                && !r.status.failed()
                && r.fingerprint == row.fingerprint
                && r.decode == row.decode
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
        match make() {
            Err(e) => row.fail(Status::DecodeError, e),
            Ok(artifact) => {
                let path = dir.join(format!("{stem}.{}", artifact.extension));
                row.status = artifact.status;
                row.reason = artifact.reason;
                if !self.args.dry_run {
                    let replace = self.args.overwrite
                        || old.is_some_and(|r| {
                            r.output.as_ref() == Some(&path)
                                && self.args.resume.is_some()
                                && !r.status.failed()
                        });
                    let result = (|| -> Result<()> {
                        ensure!(path != self.manifest, "output collides with manifest");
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

pub fn run(args: Export, jobs: usize, resolver: Resolver) -> Result<()> {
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
    if manifest.parent() == Some(args.output.as_path()) {
        dirs.0.insert(
            manifest
                .file_name()
                .context("missing manifest filename")?
                .to_string_lossy()
                .to_lowercase(),
        );
    }
    let mut inputs = vec![];
    for path in scan::binary(args.input.path(), args.kind)? {
        let dir = dirs.allocate(
            &path
                .file_name()
                .context("missing file name")?
                .to_string_lossy(),
            "",
        );
        let path = path.canonicalize()?;
        ensure!(
            manifest.canonicalize().ok().as_ref() != Some(&path),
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
    let batch = Batch {
        args: &args,
        history,
        resolver,
        manifest,
    };
    let reports = scan::pool(jobs)?.install(|| {
        inputs
            .par_iter()
            .map(|(path, dir)| batch.process(path, dir))
            .collect::<Vec<_>>()
    });
    let mut failed = 0;
    let mut records = Vec::new();
    for row in reports.into_iter().flatten() {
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
        failed == 0 || args.continue_on_error,
        "{failed} export failures"
    );
    Ok(())
}
