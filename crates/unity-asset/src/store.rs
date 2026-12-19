//! Owned inputs and stable directory indices. Only successful decodes are cached.
use crate::{
    binary::{AssetBundle, DataView, DecodedObject, ReadOptions, SerializedFile, WebFile},
    *,
};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Default)]
pub struct DocumentStore {
    document: OnceLock<Box<CachedDocument>>,
    input: Option<DataView>,
}
struct CachedDocument {
    document: YamlDocument,
    #[cfg(feature = "write")]
    fingerprint: Fingerprint,
}
impl CachedDocument {
    fn parse(data: &[u8]) -> Result<Self> {
        Ok(Self {
            document: YamlDocument::from_bytes(data)?,
            #[cfg(feature = "write")]
            fingerprint: Fingerprint::content(data),
        })
    }
}
impl DocumentStore {
    fn get(&self, path: &Path) -> Result<&YamlDocument> {
        if let Some(doc) = self.document.get() {
            return Ok(&doc.document);
        }
        let doc = match &self.input {
            Some(data) => CachedDocument::parse(data)?,
            None => CachedDocument::parse(&std::fs::read(path)?)?,
        };
        Ok(&self.document.get_or_init(|| Box::new(doc)).document)
    }
}
#[derive(Default)]
struct CachedObject {
    decoded: OnceLock<Box<DecodedObject>>,
    pointers: OnceLock<Vec<PPtr>>,
}

#[cfg(feature = "write")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fingerprint {
    Content(u64),
    // Project YAML is indexed without opening the full document.
    Metadata(u64, std::time::SystemTime),
}
#[cfg(feature = "write")]
impl Fingerprint {
    fn content(data: &[u8]) -> Self {
        use std::hash::{DefaultHasher, Hasher};
        let mut hash = DefaultHasher::new();
        hash.write(data);
        Self::Content(hash.finish())
    }
}

#[cfg(feature = "write")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DiskFile {
    pub(crate) identity: (u64, u64),
    pub(crate) links: u64,
    pub(crate) permissions: std::fs::Permissions,
    metadata: Fingerprint,
    content: Fingerprint,
}
#[cfg(feature = "write")]
impl DiskFile {
    pub(crate) fn inspect(path: &Path) -> Result<Option<Self>> {
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        #[cfg(windows)]
        let reparse_point =
            std::os::windows::fs::MetadataExt::file_attributes(&metadata) & 0x400 != 0;
        #[cfg(not(windows))]
        let reparse_point = false;
        if !metadata.is_file() || reparse_point {
            return Err(Error::conflict(format!(
                "expected a regular file, not a link or directory: {}",
                path.display()
            )));
        }
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        #[cfg(unix)]
        let (identity, links) = file_identity(&metadata);
        #[cfg(windows)]
        let (identity, links) = file_identity(&file)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Some(Self {
            identity,
            links,
            permissions: metadata.permissions(),
            metadata: Fingerprint::Metadata(metadata.len(), metadata.modified()?),
            content: Fingerprint::content(&bytes),
        }))
    }

    fn matches(&self, expected: Fingerprint) -> bool {
        expected == self.metadata || expected == self.content
    }
}

#[cfg(all(feature = "write", unix))]
fn file_identity(metadata: &std::fs::Metadata) -> ((u64, u64), u64) {
    use std::os::unix::fs::MetadataExt;
    ((metadata.dev(), metadata.ino()), metadata.nlink())
}

#[cfg(all(feature = "write", windows))]
fn file_identity(file: &File) -> std::io::Result<((u64, u64), u64)> {
    use std::os::windows::io::{AsRawHandle, RawHandle};

    #[repr(C)]
    #[derive(Default)]
    struct FileInformation {
        attributes: u32,
        timestamps: [u32; 6],
        volume_serial: u32,
        file_size: [u32; 2],
        links: u32,
        index_high: u32,
        index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: RawHandle, info: *mut FileInformation) -> i32;
    }

    let mut info = FileInformation::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let index = (u64::from(info.index_high) << 32) | u64::from(info.index_low);
    Ok((
        (u64::from(info.volume_serial), index),
        u64::from(info.links),
    ))
}

pub struct Source {
    pub id: SourceId,
    pub origin: BinarySource,
    pub is_dependency: bool,
    pub kind: FileKind,
    #[cfg(feature = "write")]
    pub(crate) fingerprint: Option<Fingerprint>,
    pub(crate) memory_only: bool,
    pub(crate) files: BTreeMap<usize, SerializedFile>,
    bundle: Option<Box<AssetBundle>>,
    web: Option<Box<WebFile>>,
    yaml: DocumentStore,
    objects: HashMap<(usize, PathId), CachedObject>,
}
impl Source {
    pub(crate) fn new(origin: BinarySource, kind: FileKind) -> Self {
        Self {
            id: SourceId(0),
            origin,
            kind,
            is_dependency: false,
            #[cfg(feature = "write")]
            fingerprint: None,
            memory_only: false,
            files: BTreeMap::new(),
            bundle: None,
            web: None,
            yaml: DocumentStore::default(),
            objects: HashMap::new(),
        }
    }
    pub fn bundle(&self) -> Option<&AssetBundle> {
        self.bundle.as_deref()
    }
    pub fn web_file(&self) -> Option<&WebFile> {
        self.web.as_deref()
    }
    pub fn serialized_file(&self, index: usize) -> Result<&SerializedFile> {
        self.files
            .get(&index)
            .ok_or_else(|| Error::not_found("serialized file"))
    }
    pub fn serialized_files(&self) -> impl Iterator<Item = (usize, &SerializedFile)> {
        self.files.iter().map(|(&i, f)| (i, f))
    }
    pub fn document(&self) -> Result<&YamlDocument> {
        if self.kind != FileKind::Yaml {
            return Err(Error::invalid_data("expected YAML"));
        }
        self.yaml.get(self.origin.path())
    }
    #[cfg(feature = "write")]
    pub(crate) fn verify_disk_file(&self, current: &DiskFile) -> Result<()> {
        let cached = self.yaml.document.get().map(|doc| doc.fingerprint);
        if self
            .fingerprint
            .into_iter()
            .chain(cached)
            .any(|expected| !current.matches(expected))
        {
            return Err(Error::conflict(format!(
                "source changed since load: {}",
                self.origin.path().display()
            )));
        }
        Ok(())
    }
    pub(crate) fn file_name(&self, i: usize) -> &str {
        self.bundle()
            .map_or_else(|| self.origin.name(), |b| &b.nodes()[i].name)
    }
    pub(crate) fn decoded(
        &self,
        i: usize,
        id: PathId,
        opts: ReadOptions,
    ) -> Result<&DecodedObject> {
        let cell = self
            .objects
            .get(&(i, id))
            .ok_or_else(|| Error::not_found(format!("object {id}")))?;
        let cell = &cell.decoded;
        if let Some(obj) = cell.get() {
            return Ok(obj);
        }
        let obj = self.files[&i].object(id).unwrap().read_with_options(opts)?;
        Ok(cell.get_or_init(|| Box::new(obj)))
    }
    pub(crate) fn scan_pptrs(&self, i: usize, id: PathId, opts: ReadOptions) -> Result<&[PPtr]> {
        let cell = &self
            .objects
            .get(&(i, id))
            .ok_or_else(|| Error::not_found("object"))?
            .pointers;
        if let Some(pointers) = cell.get() {
            return Ok(pointers);
        }
        let pointers = self.files[&i]
            .object(id)
            .unwrap()
            .scan_pptrs_with_options(opts)?;
        Ok(cell.get_or_init(|| pointers))
    }
    pub(crate) fn parse(
        origin: BinarySource,
        data: DataView,
        limits: binary::BundleLimits,
    ) -> Result<Self> {
        let kind = FileKind::sniff(Path::new(origin.name()), &data, data.len() as u64);
        let mut s = Self::new(origin, kind);
        #[cfg(feature = "write")]
        if s.origin.entry().is_none() && kind != FileKind::Yaml {
            s.fingerprint = Some(Fingerprint::content(&data));
        }
        match kind {
            FileKind::Yaml if s.origin.entry().is_some() => s.yaml.input = Some(data),
            FileKind::Yaml => {
                s.yaml.document = OnceLock::from(Box::new(CachedDocument::parse(&data)?))
            }
            FileKind::Bundle => {
                let b = AssetBundle::parse(data, limits)?;
                for i in 0..b.nodes().len() {
                    if b.node_is_serialized_file(i) {
                        s.files.insert(i, b.serialized_file(i)?);
                    }
                }
                s.bundle = Some(Box::new(b));
            }
            FileKind::SerializedFile => {
                s.files.insert(0, SerializedFile::from_view(data)?);
            }
            FileKind::WebFile => s.web = Some(Box::new(WebFile::from_view(data)?)),
            _ => return Err(Error::unsupported(format!("input {:?}", s.origin))),
        }
        for (&i, f) in &s.files {
            for o in f.objects() {
                s.objects.insert((i, o.path_id), CachedObject::default());
            }
        }
        Ok(s)
    }
}
#[derive(Default)]
pub struct SourceStore {
    pub(crate) limits: binary::BundleLimits,
    pub(crate) entries: Vec<Source>,
    lookup: HashMap<BinarySource, SourceId>,
    pub(crate) revision: u64,
}
impl SourceStore {
    pub fn get(&self, id: SourceId) -> Result<&Source> {
        self.entries
            .get(id.0 as usize)
            .ok_or_else(|| Error::not_found(format!("source {}", id.0)))
    }
    pub fn find(&self, origin: &BinarySource) -> Option<SourceId> {
        self.lookup.get(origin).copied()
    }
    pub fn parsed_documents(&self) -> usize {
        self.entries
            .iter()
            .filter(|s| s.yaml.document.get().is_some())
            .count()
    }
    pub(crate) fn clear_schema_cache(&mut self) {
        for s in &mut self.entries {
            for cell in s.objects.values_mut() {
                *cell = CachedObject::default();
            }
        }
    }
    fn promote(&mut self, id: SourceId) {
        let source = &mut self.entries[id.0 as usize];
        if source.is_dependency {
            source.is_dependency = false;
            self.revision += 1;
        }
    }
    pub(crate) fn insert(&mut self, mut src: Source) -> Result<SourceId> {
        if let Some(id) = self.find(&src.origin) {
            if !src.is_dependency {
                self.promote(id);
            }
            return Ok(id);
        }
        let id = SourceId(
            u32::try_from(self.entries.len())
                .map_err(|_| Error::invalid_data("too many sources"))?,
        );
        src.id = id;
        self.lookup.insert(src.origin.clone(), id);
        self.entries.push(src);
        self.revision += 1;
        Ok(id)
    }
    pub(crate) fn expand(
        &mut self,
        origin: BinarySource,
        data: DataView,
        dep: bool,
    ) -> Result<SourceId> {
        let mut src = Source::parse(origin, data, self.limits)?;
        src.is_dependency = dep;
        let mut children = vec![];
        if let Some(web) = src.web_file() {
            for (i, n) in web.files().iter().enumerate() {
                let view = web.entry(i)?;
                if matches!(
                    FileKind::sniff(Path::new(&n.name), &view, view.len() as u64),
                    FileKind::SerializedFile | FileKind::Bundle | FileKind::Yaml
                ) {
                    let mut child = Source::parse(
                        BinarySource::WebEntry {
                            web_path: src.origin.path().to_owned(),
                            archive_entry: src.origin.entry().map(str::to_owned),
                            entry_name: n.name.clone(),
                        },
                        view,
                        self.limits,
                    )?;
                    child.is_dependency = dep;
                    children.push(child)
                }
            }
        }
        let id = self.insert(src)?;
        for child in children {
            self.insert(child)?;
        }
        Ok(id)
    }
    pub(crate) fn load(&mut self, path: &Path, dep: bool) -> Result<SourceId> {
        let path = path.canonicalize()?;
        let origin = BinarySource::Path(path.clone());
        if let Some(id) = self.find(&origin) {
            if !dep {
                self.promote(id);
            }
            return Ok(id);
        }
        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("zip") || s.eq_ignore_ascii_case("apk"))
        {
            return self.archive(&path, dep);
        }
        let mut data = std::fs::read(&path)?;
        if path.extension().is_some_and(|s| s == "split0") {
            for i in 1.. {
                match File::open(path.with_extension(format!("split{i}"))) {
                    Ok(mut f) => {
                        f.read_to_end(&mut data)?;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        self.expand(origin, data.into(), dep)
    }
    fn archive(&mut self, path: &Path, dep: bool) -> Result<SourceId> {
        let mut archive = zip::ZipArchive::new(File::open(path)?).map_err(zip_error)?;
        let names = archive
            .file_names()
            .map(|s| s.map(|s| s.into_owned()).map_err(zip_error))
            .collect::<Result<Vec<_>>>()?;
        let mut first = None;
        for entry_name in names {
            if entry_name.ends_with('/')
                || entry_name
                    .rsplit_once(".split")
                    .is_some_and(|(_, i)| i.parse::<u32>().is_ok_and(|n| n > 0))
            {
                continue;
            }
            let split = entry_name.strip_suffix(".split0");
            let mut data = Vec::new();
            for i in 0.. {
                let part = match (split, i) {
                    (_, 0) => entry_name.clone(),
                    (Some(base), _) => format!("{base}.split{i}"),
                    _ => break,
                };
                let Some(index) = archive.index_for_name(&part) else {
                    break;
                };
                let mut entry = archive.by_index(index).map_err(zip_error)?;
                if data.len() < 128 && split.is_none() {
                    entry
                        .by_ref()
                        .take(128 - data.len() as u64)
                        .read_to_end(&mut data)?;
                    if !FileKind::sniff(Path::new(&entry_name), &data, entry.size()).loadable() {
                        break;
                    }
                }
                entry.read_to_end(&mut data)?;
            }
            if !matches!(
                FileKind::sniff(Path::new(&entry_name), &data, data.len() as u64),
                FileKind::Yaml | FileKind::Bundle | FileKind::SerializedFile | FileKind::WebFile
            ) {
                continue;
            }
            let id = self.expand(
                BinarySource::ArchiveEntry {
                    archive_path: path.to_owned(),
                    entry_name,
                },
                data.into(),
                dep,
            )?;
            first.get_or_insert(id);
        }
        first.ok_or_else(|| Error::not_found("Unity entries in archive"))
    }
}
pub(crate) fn zip_error(e: zip::result::ZipError) -> Error {
    Error::format(e.to_string())
}
pub(crate) fn basename(s: &str) -> &str {
    s.rsplit(['/', '\\']).next().unwrap_or_default()
}
pub(crate) fn sibling(path: &Path, name: &str) -> Result<PathBuf> {
    let name = basename(name);
    if name.is_empty() || name == "." || name == ".." || name.contains(':') {
        return Err(Error::invalid_data("invalid resource name"));
    }
    Ok(path.with_file_name(name))
}

#[cfg(feature = "write")]
pub(crate) fn resource_path(path: &str) -> String {
    let path = path.trim_start_matches(['/', '\\']);
    let path = if path
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("archive:"))
    {
        &path[8..]
    } else {
        path
    };
    path.trim_start_matches(['/', '\\']).replace('\\', "/")
}
