//! A single resolution path for committed and pending data. Derived queries are
//! evaluated on demand so they never retain pointers from a previous revision.
use crate::{
    binary::{BundleContainer, FileIdentifier},
    store::{basename, sibling},
    *,
};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read, Seek, SeekFrom},
};
#[derive(Clone, Copy)]
pub struct SnapshotView<'a>(pub(crate) &'a Environment);
#[derive(Clone, Copy)]
pub struct OverlayView<'a> {
    pub(crate) base: SnapshotView<'a>,
    #[cfg(feature = "write")]
    pub(crate) changes: &'a ChangeSet,
}
#[derive(Debug, PartialEq, Eq)]
pub struct ContainerMatch {
    pub path: String,
    pub asset: Option<ObjectId>,
    pub preload: Vec<ObjectId>,
}
impl ObjectView for SnapshotView<'_> {
    fn scanned_pptrs(&self, id: ObjectId) -> Result<Option<&[PPtr]>> {
        let (source, i) = id.file()?;
        self.0
            .source(source)?
            .scan_pptrs(i, id.path_id(), self.0.options())
            .map(Some)
    }
    fn environment(&self) -> &Environment {
        self.0
    }
}
impl ObjectView for OverlayView<'_> {
    fn scanned_pptrs(&self, id: ObjectId) -> Result<Option<&[PPtr]>> {
        #[cfg(feature = "write")]
        if self.changes.objects.contains_key(&id) {
            return Ok(None);
        }
        self.base.scanned_pptrs(id)
    }
    fn environment(&self) -> &Environment {
        self.base.0
    }
    #[cfg(feature = "write")]
    fn pending(&self) -> Option<&ChangeSet> {
        Some(self.changes)
    }
}
pub trait ObjectView {
    /// Return None to traverse the current class projection instead. Only use
    /// the schema scanner when the original bytes still represent this view.
    fn scanned_pptrs(&self, _id: ObjectId) -> Result<Option<&[PPtr]>> {
        Ok(None)
    }
    fn environment(&self) -> &Environment;
    #[cfg(feature = "write")]
    fn pending(&self) -> Option<&ChangeSet> {
        None
    }
    fn objects(&self) -> Result<Vec<ObjectId>> {
        self.environment().objects()
    }
    fn contains(&self, id: ObjectId) -> Result<bool> {
        let s = self.environment().source(id.source())?;
        Ok(match id {
            ObjectId::Yaml { anchor, .. } => {
                s.kind == FileKind::Yaml && s.document()?.get(anchor).is_some()
            }
            ObjectId::Binary {
                file_index,
                path_id,
                ..
            } => s
                .files
                .get(&file_index)
                .is_some_and(|f| f.object(path_id).is_some()),
        })
    }
    fn get_object(&self, id: ObjectId) -> Result<&UnityClass> {
        #[cfg(feature = "write")]
        if let Some(candidate) = self.pending().and_then(|p| p.objects.get(&id)) {
            return Ok(candidate);
        }
        let env = self.environment();
        let s = env.source(id.source())?;
        match id {
            ObjectId::Yaml { anchor, .. } => s
                .document()?
                .get(anchor)
                .map(|e| &e.class)
                .ok_or_else(|| Error::not_found(format!("anchor {anchor}"))),
            ObjectId::Binary {
                file_index,
                path_id,
                ..
            } => Ok(&s.decoded(file_index, path_id, env.options())?.class),
        }
    }
    fn is_stripped(&self, id: ObjectId) -> Result<bool> {
        let s = self.environment().source(id.source())?;
        match id {
            ObjectId::Yaml { anchor, .. } => s.document()?.get(anchor).map(|e| e.stripped),
            ObjectId::Binary {
                file_index,
                path_id,
                ..
            } => s
                .serialized_file(file_index)?
                .object(path_id)
                .map(|o| o.info().stripped != 0),
        }
        .ok_or_else(|| Error::not_found("object"))
    }
    fn resolve_yaml_ref(&self, context: SourceId, r: YamlRef) -> Result<Option<ObjectId>> {
        if r.file_id.is_null() {
            return Ok(None);
        }
        let env = self.environment();
        let source = match r.guid {
            None => context,
            Some(g) => {
                let Some(source) = guid_source(env, g) else {
                    return Ok(None);
                };
                source
            }
        };
        let s = env.source(source)?;
        if s.kind == FileKind::Yaml {
            let id = ObjectId::Yaml {
                source,
                anchor: r.file_id,
            };
            return Ok(self.contains(id)?.then_some(id));
        }
        let mut found = s
            .serialized_files()
            .filter(|(_, f)| f.object(r.file_id).is_some())
            .map(|(file_index, _)| ObjectId::Binary {
                source,
                file_index,
                path_id: r.file_id,
            });
        let first = found.next();
        Ok(first.filter(|_| found.next().is_none()))
    }
    fn externals(&self, context: ObjectId) -> Result<Vec<&FileIdentifier>> {
        let (s, i) = context.file()?;
        let stored = self
            .environment()
            .source(s)?
            .serialized_file(i)?
            .externals()
            .iter();
        #[cfg(feature = "write")]
        let stored = stored.chain(
            self.pending()
                .and_then(|p| p.externals.get(&(s, i)))
                .into_iter()
                .flatten(),
        );
        Ok(stored.collect())
    }
    fn resolve_pptr(&self, context: ObjectId, p: PPtr) -> Result<Option<ObjectId>> {
        if p.is_null() || p.file_id < 0 {
            return Ok(None);
        }
        let (source, file_index) = context.file()?;
        let path_id = p.path_id;
        if p.file_id == 0 {
            let id = ObjectId::Binary {
                source,
                file_index,
                path_id,
            };
            return Ok(self.contains(id)?.then_some(id));
        }
        let Some(&ext) = self.externals(context)?.get(p.file_id as usize - 1) else {
            return Ok(None);
        };
        let env = self.environment();
        let here = env.source(source)?;
        let guid = (!ext.guid.is_zero())
            .then(|| guid_source(env, ext.guid))
            .flatten();
        if let Some(src) = guid {
            if env.source(src)?.kind == FileKind::Yaml {
                return self.resolve_yaml_ref(src, YamlRef::local(path_id.0));
            }
        }
        let mut ranked = BTreeSet::new();
        for s in env.sources() {
            if guid.is_some_and(|g| g != s.id) {
                continue;
            }
            for (i, f) in s.serialized_files() {
                if !basename(s.file_name(i)).eq_ignore_ascii_case(basename(&ext.path))
                    && !(guid == Some(s.id) && s.files.len() == 1)
                {
                    continue;
                }
                if f.object(path_id).is_none() {
                    continue;
                }
                let rank = if s.id == source {
                    0
                } else if s.origin.path() == here.origin.path() {
                    1
                } else if s.origin.path().parent() == here.origin.path().parent() {
                    2
                } else {
                    3
                };
                ranked.insert((
                    rank,
                    ObjectId::Binary {
                        source: s.id,
                        file_index: i,
                        path_id,
                    },
                ));
            }
        }
        let mut matches = ranked.into_iter();
        let Some((rank, id)) = matches.next() else {
            return Ok(None);
        };
        if matches.next().is_some_and(|(r, _)| r == rank) {
            return Err(Error::conflict("ambiguous external file"));
        }
        Ok(Some(id))
    }
    fn find_by_container(&self, pattern: &str) -> Result<Vec<ContainerMatch>> {
        let mut matches = Vec::new();
        for s in self
            .environment()
            .sources()
            .iter()
            .filter(|s| !s.is_dependency)
        {
            for (file_index, f) in s.serialized_files() {
                for o in f.objects().iter().filter(|o| o.class_id.0 == 142) {
                    let id = ObjectId::Binary {
                        source: s.id,
                        file_index,
                        path_id: o.path_id,
                    };
                    let c = BundleContainer::from_class(self.get_object(id)?)?;
                    for e in c.entries {
                        if !matches_path(pattern, &e.path) {
                            continue;
                        }
                        let asset = self.resolve_pptr(id, e.asset)?;
                        let mut preload = vec![];
                        for &p in
                            &c.preload_table[e.preload_index..e.preload_index + e.preload_size]
                        {
                            if let Some(target) = self.resolve_pptr(id, p)? {
                                preload.push(target)
                            }
                        }
                        matches.push(ContainerMatch {
                            path: e.path,
                            asset,
                            preload,
                        });
                    }
                }
            }
        }
        Ok(matches)
    }
    fn read_stream_data(
        &self,
        context: ObjectId,
        path: &str,
        offset: u64,
        size: u64,
    ) -> Result<Vec<u8>> {
        let s = self.environment().source(context.source())?;
        let name = basename(path);
        let end = offset
            .checked_add(size)
            .ok_or_else(|| Error::invalid_data("stream overflow"))?;
        let slice = |b: &[u8]| {
            if end > b.len() as u64 {
                return Err(Error::out_of_bounds(offset, size, b.len() as u64));
            }
            Ok(b[offset as usize..end as usize].to_vec())
        };
        #[cfg(feature = "write")]
        if let Some(cab) = self
            .pending()
            .and_then(|p| p.cabs.get(&(s.id, name.to_owned())))
        {
            return slice(cab.bytes());
        }
        if let Some(b) = s.bundle() {
            if let Some(i) = b.nodes().iter().position(|n| basename(&n.name) == name) {
                return slice(&b.node_bytes(i)?);
            }
        }
        if let BinarySource::WebEntry { web_path, .. } = &s.origin {
            if let Some(web) = self
                .environment()
                .sources()
                .iter()
                .find(|p| p.origin.path() == web_path && p.web_file().is_some())
                .and_then(Source::web_file)
            {
                if let Some(i) = web.files().iter().position(|n| basename(&n.name) == name) {
                    return slice(&web.entry(i)?);
                }
            }
        }
        if let BinarySource::ArchiveEntry {
            archive_path,
            entry_name,
        } = &s.origin
        {
            let mut z =
                zip::ZipArchive::new(File::open(archive_path)?).map_err(store::zip_error)?;
            let key = entry_name
                .rsplit_once('/')
                .map_or_else(|| name.to_owned(), |(dir, _)| format!("{dir}/{name}"));
            if let Some(i) = z.index_for_name(&key) {
                let mut entry = z.by_index(i).map_err(store::zip_error)?;
                std::io::copy(&mut entry.by_ref().take(offset), &mut std::io::sink())?;
                return read_exact_size(entry, size);
            }
        }
        let mut file = File::open(sibling(s.origin.path(), name)?)?;
        file.seek(SeekFrom::Start(offset))?;
        read_exact_size(file, size)
    }
}
fn guid_source(env: &Environment, g: Guid) -> Option<SourceId> {
    let record = env.project_index()?.by_guid(g)?;
    env.store.find(&BinarySource::Path(record.path.clone()))
}
fn read_exact_size(r: impl Read, size: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    r.take(size).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size {
        return Err(Error::out_of_bounds(0, size, bytes.len() as u64));
    }
    Ok(bytes)
}
fn matches_path(pattern: &str, path: &str) -> bool {
    let p = pattern.to_ascii_lowercase();
    let path = path.to_ascii_lowercase();
    if !p.contains('*') {
        return path.contains(&p);
    }
    let mut rest = path.as_str();
    let mut parts = p.split('*');
    let Some(start) = rest.strip_prefix(parts.next().unwrap()) else {
        return false;
    };
    rest = start;
    let last = parts.next_back().unwrap();
    let Some(mut rest) = rest.strip_suffix(last) else {
        return false;
    };
    for part in parts {
        let Some((_, tail)) = rest.split_once(part) else {
            return false;
        };
        rest = tail
    }
    true
}
