use super::*;
use crate::{BinaryReader, Error, Result, typetree::*};
use unity_asset_core::{PPtr, PathId, UnityClass, UnityValue};
#[derive(Clone, Copy)]
pub struct ObjectHandle<'a> {
    pub(super) file: &'a SerializedFile,
    index: usize,
}
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "builtin-tpk"), derive(Default))]
pub struct ReadOptions<'a> {
    pub use_builtin_tpk: bool,
    pub resolver: Option<&'a dyn SchemaResolver>,
    pub mode: Option<SchemaMode>,
    pub decode: DecodeOptions<'a>,
}
#[cfg(feature = "builtin-tpk")]
impl Default for ReadOptions<'_> {
    fn default() -> Self {
        Self {
            resolver: None,
            mode: None,
            decode: Default::default(),
            use_builtin_tpk: true,
        }
    }
}
impl ReadOptions<'_> {
    pub fn with_builtin_tpk(mut self, enabled: bool) -> Self {
        self.use_builtin_tpk = enabled;
        self
    }
}
#[derive(Debug)]
pub struct DecodedObject {
    pub class: UnityClass,
    pub coverage: SchemaCoverage,
    pub bytes_read: usize,
}
impl SerializedFile {
    pub fn object(&self, id: impl Into<PathId>) -> Option<ObjectHandle<'_>> {
        Some(ObjectHandle {
            file: self,
            index: *self.index.get(&id.into())?,
        })
    }
    pub fn handles(&self) -> impl Iterator<Item = ObjectHandle<'_>> {
        (0..self.objects.len()).map(|index| ObjectHandle { file: self, index })
    }
}
impl<'a> ObjectHandle<'a> {
    pub fn info(self) -> &'a ObjectInfo {
        &self.file.objects[self.index]
    }
    pub fn raw_data(self) -> &'a [u8] {
        &self.file.data[self.info().bytes.clone()]
    }
    /// Report opaque coverage when neither the file nor the supplied resolver knows the layout.
    pub fn coverage(self, options: ReadOptions) -> Result<SchemaCoverage> {
        match self.schema(options) {
            Ok(s) => Ok(s.coverage),
            Err(Error::NotFound(_)) => Ok(SchemaCoverage::Opaque),
            Err(e) => Err(e),
        }
    }
    pub fn schema(self, options: ReadOptions) -> Result<ResolvedSchema> {
        let f = self.file;
        let info = self.info();
        let ty = info.type_index.map(|i| &f.types[i]);
        if let Some(tree) = ty.and_then(|x| x.type_tree.clone()) {
            return Ok(ResolvedSchema {
                tree,
                coverage: SchemaCoverage::Complete,
            });
        }
        let key = SchemaKey {
            unity_version: f.unity_version.clone(),
            class_id: info.class_id,
            script_id: ty.and_then(|x| x.script_id),
            mode: options.mode.unwrap_or(if f.target_platform == -2 {
                SchemaMode::Editor
            } else {
                SchemaMode::Release
            }),
        };
        if let Some(resolver) = options.resolver {
            let resolved = resolver.resolve_with_options(&key, None, options.use_builtin_tpk)?;
            if key.class_id.0 == 114
                && resolved
                    .as_ref()
                    .is_none_or(|s| s.coverage != SchemaCoverage::Complete)
                && let Ok(index) = usize::try_from(info.script_type_index)
                && let Some(&(0, path)) = f.script_types.get(index)
                && let Some(script) = f.object(path).filter(|h| h.info().class_id.0 == 115)
                && let Ok(decoded) = script.read_with_options(options)
                && let Some(s) = resolver.resolve_with_options(
                    &key,
                    Some((
                        decoded
                            .class
                            .get("m_AssemblyName")
                            .and_then(UnityValue::as_str)
                            .unwrap_or_default(),
                        decoded
                            .class
                            .get("m_Namespace")
                            .and_then(UnityValue::as_str)
                            .unwrap_or_default(),
                        decoded
                            .class
                            .get("m_ClassName")
                            .and_then(UnityValue::as_str)
                            .unwrap_or_default(),
                    )),
                    options.use_builtin_tpk,
                )?
            {
                return Ok(s);
            }
            if let Some(s) = resolved {
                return Ok(s);
            }
        }
        #[cfg(feature = "builtin-tpk")]
        if options.use_builtin_tpk
            && let Some(s) = TpkTypeTreeRegistry::builtin()?.resolve(&key)?
        {
            return Ok(s);
        }
        Err(Error::not_found(format!("schema for {key:?}")))
    }
    fn reader(self) -> BinaryReader<'a> {
        BinaryReader::new(self.raw_data(), self.file.header.endian)
    }
    pub fn peek_name(self) -> Result<Option<String>> {
        self.peek_name_with_options(ReadOptions::default())
    }
    pub fn peek_name_with_options(self, o: ReadOptions) -> Result<Option<String>> {
        self.schema(o)?
            .tree
            .peek_name(&mut self.reader(), self.options(o))
    }
    pub fn scan_pptrs(self) -> Result<Vec<PPtr>> {
        self.scan_pptrs_with_options(ReadOptions::default())
    }
    pub fn scan_pptrs_with_options(self, o: ReadOptions) -> Result<Vec<PPtr>> {
        self.schema(o)?
            .tree
            .scan_pptrs(&mut self.reader(), self.options(o))
    }
    pub(super) fn options<'b>(self, o: ReadOptions<'b>) -> DecodeOptions<'b>
    where
        'a: 'b,
    {
        DecodeOptions {
            ref_types: o.decode.ref_types.or(Some(&self.file.refs)),
            ..o.decode
        }
    }
    pub fn read(self) -> Result<DecodedObject> {
        self.read_with_options(ReadOptions::default())
    }
    pub fn read_with_options(self, o: ReadOptions) -> Result<DecodedObject> {
        let s = self.schema(o)?;
        self.decode(self.raw_data(), &s, o)
    }
    pub(super) fn decode(
        self,
        data: &[u8],
        s: &ResolvedSchema,
        o: ReadOptions,
    ) -> Result<DecodedObject> {
        let mut r = BinaryReader::new(data, self.file.header.endian);
        let value = s.tree.decode(&mut r, self.options(o))?;
        let UnityValue::Object(fields) = value else {
            return Err(Error::format("object root must be a struct"));
        };
        let class = UnityClass::with_properties(
            self.info().class_id,
            s.tree.nodes()[0].type_name.clone(),
            *fields,
        );
        Ok(DecodedObject {
            class,
            coverage: if s.coverage == SchemaCoverage::Opaque {
                SchemaCoverage::Opaque
            } else if r.remaining() > 0 || o.decode.mode == DecodeMode::Lenient {
                SchemaCoverage::Partial
            } else {
                s.coverage
            },
            bytes_read: r.position(),
        })
    }
}
