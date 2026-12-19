use crate::{cli::Stats, scan};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde::Serialize;
use std::{collections::BTreeMap, fs, path::Path};
use unity_asset_binary::{
    AssetBundle, SerializedFile, SerializedFileHeader, UnityFileKind, WebFile,
    sniff_unity_file_kind_prefix,
};

#[derive(Default, Serialize)]
struct Counts {
    files: usize,
    bundles: usize,
    web_files: usize,
    serialized_files: usize,
    resources: usize,
    bundle_versions: BTreeMap<u32, usize>,
    serialized_versions: BTreeMap<u32, usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path_ids: Option<Ids>,
}
#[derive(Default, Serialize)]
struct Ids {
    total: usize,
    negative: usize,
    zero: usize,
    positive: usize,
    min: Option<i64>,
    max: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files_checked_for_duplicates: Option<usize>,
}
impl Counts {
    fn serialized(&mut self, bytes: &[u8]) -> Result<()> {
        let header = SerializedFileHeader::parse(bytes)?;
        self.serialized_files += 1;
        *self.serialized_versions.entry(header.version).or_default() += 1;
        if let Some(ids) = &mut self.path_ids {
            // The SDK rejects duplicate IDs within a file while indexing. IDs may repeat across files.
            let f = SerializedFile::from_bytes(bytes.to_vec())?;
            if let Some(files) = &mut ids.files_checked_for_duplicates {
                *files += 1;
            }
            for o in f.objects() {
                let n = o.path_id.0;
                ids.total += 1;
                ids.negative += usize::from(n < 0);
                ids.positive += usize::from(n > 0);
                ids.zero += usize::from(n == 0);
                ids.min = Some(ids.min.map_or(n, |x| x.min(n)));
                ids.max = Some(ids.max.map_or(n, |x| x.max(n)));
            }
        }
        Ok(())
    }
    fn bundle(&mut self, b: AssetBundle) -> Result<()> {
        self.bundles += 1;
        *self.bundle_versions.entry(b.header.version).or_default() += 1;
        for (i, n) in b.nodes().iter().enumerate() {
            if n.is_serialized_file() {
                self.serialized(&b.node_bytes(i)?)?
            } else {
                self.resources += 1
            }
        }
        Ok(())
    }
    fn read(p: &Path, args: &Stats, ids: bool) -> Result<Self> {
        let mut c = Self {
            files: 1,
            path_ids: (ids || args.check_duplicates).then(|| Ids {
                files_checked_for_duplicates: args.check_duplicates.then_some(0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let prefix = scan::prefix(p)?;
        let k = sniff_unity_file_kind_prefix(&prefix).context("unrecognized Unity file")?;
        ensure!(args.kind.accepts(k), "file does not match --kind");
        match k {
            UnityFileKind::AssetBundle => c.bundle(AssetBundle::from_bytes(fs::read(p)?)?)?,
            UnityFileKind::SerializedFile => {
                // Modern standalone headers carry the complete size in the first 48 bytes.
                let version = u32::from_be_bytes(prefix[8..12].try_into()?);
                if c.path_ids.is_none() && version >= 9 {
                    let word = |i| -> Result<u32> {
                        Ok(u32::from_be_bytes(
                            prefix.get(i..i + 4).context("short header")?.try_into()?,
                        ))
                    };
                    let wide = |i| -> Result<u64> {
                        Ok(u64::from_be_bytes(
                            prefix.get(i..i + 8).context("short header")?.try_into()?,
                        ))
                    };
                    let (meta, size, offset) = if version >= 22 {
                        (48 + u64::from(word(20)?), wide(24)?, wide(32)?)
                    } else {
                        (20 + u64::from(word(0)?), word(4)?.into(), word(12)?.into())
                    };
                    ensure!(
                        prefix.len() >= 20
                            && prefix[16] <= 1
                            && size == fs::metadata(p)?.len()
                            && meta <= offset
                            && offset <= size,
                        "invalid serialized header"
                    );
                    c.serialized_files = 1;
                    c.serialized_versions.insert(version, 1);
                } else {
                    c.serialized(&fs::read(p)?)?
                }
            }
            UnityFileKind::WebFile => {
                c.web_files += 1;
                let web = WebFile::from_bytes(fs::read(p)?)?;
                for (i, n) in web.files().iter().enumerate() {
                    let view = web.entry(i)?;
                    if n.name.ends_with(".resS") || n.name.ends_with(".resource") {
                        c.resources += 1;
                        continue;
                    }
                    match sniff_unity_file_kind_prefix(&view) {
                        Some(UnityFileKind::SerializedFile) => c.serialized(&view)?,
                        Some(UnityFileKind::AssetBundle) => {
                            c.bundle(AssetBundle::from_view(view)?)?
                        }
                        _ => c.resources += 1,
                    }
                }
            }
        }
        Ok(c)
    }
    fn merge(&mut self, c: Self) {
        self.files += c.files;
        self.bundles += c.bundles;
        self.web_files += c.web_files;
        self.serialized_files += c.serialized_files;
        self.resources += c.resources;
        for (v, n) in c.bundle_versions {
            *self.bundle_versions.entry(v).or_default() += n
        }
        for (v, n) in c.serialized_versions {
            *self.serialized_versions.entry(v).or_default() += n
        }
        if let Some(i) = c.path_ids {
            let a = self.path_ids.get_or_insert_default();
            a.total += i.total;
            a.negative += i.negative;
            a.positive += i.positive;
            a.zero += i.zero;
            a.min = a.min.into_iter().chain(i.min).min();
            a.max = a.max.max(i.max);
            if let Some(files) = i.files_checked_for_duplicates {
                *a.files_checked_for_duplicates.get_or_insert(0) += files;
            }
        }
    }
}
pub fn run(args: Stats, ids: bool, jobs: usize) -> Result<()> {
    let paths = scan::binary(args.input.path(), args.kind)?;
    let counts = scan::pool(jobs)?.install(|| {
        paths
            .par_iter()
            .map(|p| Counts::read(p, &args, ids).with_context(|| p.display().to_string()))
            .collect::<Result<Vec<_>>>()
    })?;
    let mut total = Counts::default();
    for c in counts {
        total.merge(c)
    }
    if args.json {
        println!("{}", serde_json::to_string(&total)?)
    } else {
        println!(
            "files={} bundles={} serialized_files={} web_files={} resources={} bundle_versions={:?} serialized_versions={:?}",
            total.files,
            total.bundles,
            total.serialized_files,
            total.web_files,
            total.resources,
            total.bundle_versions,
            total.serialized_versions
        );
        if let Some(i) = total.path_ids {
            println!("path_ids={}", serde_json::to_string(&i)?)
        }
    }
    Ok(())
}
