//! Transaction-local object projections. No source buffers are changed during editing.
use crate::{
    binary::{FileIdentifier, WritableCab, typetree::SchemaCoverage},
    *,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
pub(crate) type FileKey = (SourceId, usize);
pub struct ChangeSet {
    pub(crate) objects: BTreeMap<ObjectId, UnityClass>,
    pub(crate) externals: BTreeMap<FileKey, Vec<FileIdentifier>>,
    pub(crate) cabs: BTreeMap<(SourceId, String), WritableCab>,
    identity: Arc<()>,
    revision: (u64, u64),
}
impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.externals.is_empty() && self.cabs.is_empty()
    }
    pub fn changed_objects(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.objects.keys().copied()
    }
    /// For existing nodes the bundle supplies the exact directory spelling.
    /// New CABs only exist in the overlay until the next save.
    pub(crate) fn resource_name(
        &self,
        source: SourceId,
        path: &str,
        creating: bool,
    ) -> Result<String> {
        let path = store::resource_path(path);
        let mut fallback = None;
        let mut ambiguous = false;
        for (id, name) in self.cabs.keys() {
            if *id != source {
                continue;
            }
            if name.eq_ignore_ascii_case(&path) {
                return Ok(name.clone());
            }
            if store::basename(name).eq_ignore_ascii_case(store::basename(&path)) {
                ambiguous |= fallback.replace(name).is_some();
            }
        }
        // Explicit directory names can create distinct new nodes in one edit.
        if creating && path.contains('/') {
            return Ok(path);
        }
        if ambiguous {
            return Err(Error::conflict(format!("ambiguous bundle resource {path}")));
        }
        Ok(fallback.cloned().unwrap_or(path))
    }
    pub(crate) fn validate(&self, env: &Environment) -> Result<()> {
        if !Arc::ptr_eq(&self.identity, &env.identity)
            || self.revision != (env.source_revision(), env.schema_revision())
        {
            return Err(Error::conflict(
                "changes belong to another environment or revision",
            ));
        }
        Ok(())
    }
}
#[must_use = "dropping an edit session discards its changes"]
pub struct EditSession<'a> {
    env: &'a Environment,
    changes: ChangeSet,
}
impl<'a> EditSession<'a> {
    pub(crate) fn new(env: &'a Environment) -> Self {
        Self {
            env,
            changes: ChangeSet {
                identity: env.identity.clone(),
                revision: (env.source_revision(), env.schema_revision()),
                objects: BTreeMap::new(),
                externals: BTreeMap::new(),
                cabs: BTreeMap::new(),
            },
        }
    }
    pub fn view(&self) -> OverlayView<'_> {
        OverlayView {
            base: self.env.snapshot(),
            changes: &self.changes,
        }
    }
    pub fn changes(&self) -> &ChangeSet {
        &self.changes
    }
    pub fn finish(self) -> ChangeSet {
        self.changes
    }
    pub fn edit_typed<T: typed::MutableView>(
        &mut self,
        id: ObjectId,
        edit: impl FnOnce(&mut T::Borrowed<'_>) -> Result<()>,
    ) -> Result<()> {
        self.edit_object(id, |class| edit(&mut T::borrow_mut(class)?))
    }
    pub fn edit_object(
        &mut self,
        id: ObjectId,
        edit: impl FnOnce(&mut UnityClass) -> Result<()>,
    ) -> Result<()> {
        let candidate = self.candidate(id, edit)?;
        self.publish(id, candidate);
        Ok(())
    }
    /// Stage a related set as one unit, even when a later closure fails.
    pub fn edit_many(
        &mut self,
        ids: &[ObjectId],
        mut edit: impl FnMut(ObjectId, &mut UnityClass) -> Result<()>,
    ) -> Result<()> {
        let mut staged = Vec::with_capacity(ids.len());
        for id in ids.iter().copied().collect::<BTreeSet<_>>() {
            staged.push((id, self.candidate(id, |class| edit(id, class))?));
        }
        for (id, candidate) in staged {
            self.publish(id, candidate);
        }
        Ok(())
    }
    fn publish(&mut self, id: ObjectId, candidate: Option<UnityClass>) {
        match candidate {
            Some(c) => {
                self.changes.objects.insert(id, c);
            }
            None => {
                self.changes.objects.remove(&id);
            }
        }
    }
    fn candidate(
        &self,
        id: ObjectId,
        edit: impl FnOnce(&mut UnityClass) -> Result<()>,
    ) -> Result<Option<UnityClass>> {
        if let ObjectId::Binary {
            source,
            file_index,
            path_id,
        } = id
        {
            let decoded =
                self.env
                    .source(source)?
                    .decoded(file_index, path_id, self.env.options())?;
            if decoded.coverage != SchemaCoverage::Complete {
                return Err(Error::unsupported(
                    "cannot overwrite partial or opaque schema",
                ));
            }
        }
        let view = self.view();
        let original = view.get_object(id)?;
        let mut candidate = original.clone();
        edit(&mut candidate)?;
        if candidate.class_id != original.class_id || candidate.class_name != original.class_name {
            return Err(Error::invalid_data("cannot change class identity"));
        }
        if matches!(id, ObjectId::Binary { .. })
            && !candidate
                .properties()
                .keys()
                .eq(original.properties().keys())
        {
            return Err(Error::invalid_data("binary field layout changed"));
        }
        Ok((self.env.snapshot().get_object(id)? != &candidate).then_some(candidate))
    }
    /// Shares UnityClass path parsing with YamlDocument, including empty keys.
    pub fn set_path(
        &mut self,
        id: ObjectId,
        path: &str,
        value: impl Into<UnityValue>,
    ) -> Result<()> {
        self.edit_object(id, |c| {
            *c.get_path_mut(path).ok_or_else(|| Error::not_found(path))? = value.into();
            Ok(())
        })
    }
    pub fn add_external(&mut self, context: ObjectId, external: FileIdentifier) -> Result<i32> {
        let key @ (source, file_index) = context.file()?;
        let version = self
            .env
            .source(source)?
            .serialized_file(file_index)?
            .header()
            .version;
        let mut all: Vec<FileIdentifier> = self
            .view()
            .externals(context)?
            .into_iter()
            .cloned()
            .collect();
        let before = all.len();
        let id = unity_asset_binary::allocate_external_file_id(version, &mut all, &external)?;
        if all.len() > before {
            self.changes
                .externals
                .entry(key)
                .or_default()
                .push(external)
        }
        Ok(id)
    }
    /// Append to an existing or new resource node. Publish bytes only after the
    /// candidate's complete stream descriptor has been updated successfully.
    pub fn write_stream_data(&mut self, id: ObjectId, path: &str, data: &[u8]) -> Result<u64> {
        let (source, _) = id.file()?;
        let name = store::basename(path);
        if name.is_empty() {
            return Err(Error::invalid_data("empty resource name"));
        }
        let bundle = self
            .env
            .source(source)?
            .bundle()
            .ok_or_else(|| Error::unsupported("stream writes require a bundle"))?;
        let node = bundle.find_resource_node(path)?;
        let name = match node {
            Some(i) => bundle.nodes()[i].name.clone(),
            None => self.changes.resource_name(source, path, true)?,
        };
        let key = (source, name.clone());
        let mut fresh = None;
        let offset = if let Some(cab) = self.changes.cabs.get(&key) {
            cab.len()
        } else {
            let mut cab = WritableCab::new(name, 0);
            if let Some(i) = node {
                let n = &bundle.nodes()[i];
                if bundle.node_is_serialized_file(i) {
                    return Err(Error::conflict("cannot append to serialized file"));
                }
                cab.flags = n.flags;
                cab.append(&bundle.node_bytes(i)?)?;
            }
            let offset = cab.len();
            fresh = Some(cab);
            offset
        };
        offset
            .checked_add(data.len() as u64)
            .ok_or_else(|| Error::invalid_data("stream overflow"))?;
        let candidate = self.candidate(id, |c| {
            for (field, value) in [
                ("path", UnityValue::from(path)),
                ("offset", offset.into()),
                ("size", (data.len() as u64).into()),
            ] {
                let field = format!("m_StreamData.{field}");
                *c.get_path_mut(&field)
                    .ok_or_else(|| Error::not_found(field))? = value;
            }
            Ok(())
        })?;
        if let Some(mut cab) = fresh {
            cab.append(data)?;
            self.changes.cabs.insert(key, cab);
        } else {
            self.changes.cabs.get_mut(&key).unwrap().append(data)?;
        }
        self.publish(id, candidate);
        Ok(offset)
    }
}
