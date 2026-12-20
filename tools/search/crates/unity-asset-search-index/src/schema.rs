use tantivy::schema::{Field, STORED, STRING, Schema, TEXT};
#[derive(Clone)]
pub(crate) struct SearchFields {
    pub(crate) id: Field,
    pub(crate) guid: Field,
    pub(crate) path: Field,
    pub(crate) path_terms: Field,
    pub(crate) name: Field,
    pub(crate) name_terms: Field,
    pub(crate) kind: Field,
    pub(crate) kind_terms: Field,
    pub(crate) content_terms: Field,
    pub(crate) container_source_path: Field,
    pub(crate) symbols: Field,
    pub(crate) hierarchy: Field,
    pub(crate) normalized_path: Field,
}

#[derive(Clone)]
pub(crate) struct ReferenceFields {
    pub(crate) source_id: Field,
    pub(crate) source_path: Field,
    pub(crate) source_kind: Field,
    pub(crate) occurrences: Field,
    pub(crate) source_guid: Field,
    pub(crate) ref_guid: Field,
    pub(crate) ref_guid_fileid: Field,
}

pub(crate) fn build_schema() -> Schema {
    let mut builder = Schema::builder();
    builder.add_text_field("id", STRING | STORED);
    builder.add_text_field("guid", STRING | STORED);
    builder.add_text_field("path", STORED);
    builder.add_text_field("path_terms", TEXT);
    builder.add_text_field("name", STORED);
    builder.add_text_field("name_terms", TEXT);
    builder.add_text_field("kind", STRING | STORED);
    builder.add_text_field("kind_terms", TEXT);
    builder.add_text_field("content_terms", TEXT);
    builder.add_text_field("normalized_path", STRING);
    builder.add_text_field("hierarchy", STORED);
    builder.add_text_field("symbols", TEXT | STORED);
    builder.add_text_field("container_source_path", STRING | STORED);
    builder.build()
}

pub(crate) fn build_fields(schema: &Schema) -> SearchFields {
    SearchFields {
        id: schema.get_field("id").expect("id field"),
        guid: schema.get_field("guid").expect("guid field"),
        path: schema.get_field("path").expect("path field"),
        path_terms: schema.get_field("path_terms").expect("path_terms field"),
        name: schema.get_field("name").expect("name field"),
        name_terms: schema.get_field("name_terms").expect("name_terms field"),
        kind: schema.get_field("kind").expect("kind field"),
        kind_terms: schema.get_field("kind_terms").expect("kind_terms field"),
        content_terms: schema
            .get_field("content_terms")
            .expect("content_terms field"),
        hierarchy: schema.get_field("hierarchy").expect("hierarchy"),
        symbols: schema.get_field("symbols").expect("symbols"),
        normalized_path: schema
            .get_field("normalized_path")
            .expect("normalized_path"),
        container_source_path: schema
            .get_field("container_source_path")
            .expect("container_source_path field"),
    }
}

pub(crate) fn build_refs_schema() -> Schema {
    let mut builder = Schema::builder();
    builder.add_text_field("source_id", STRING | STORED);
    builder.add_text_field("source_path", STORED);
    builder.add_text_field("source_guid", STRING | STORED);
    // The v4 manifest invalidates older occurrence JSON without changing Tantivy fields.
    builder.add_text_field("occurrences", STORED);
    builder.add_text_field("source_kind", STRING | STORED);
    builder.add_text_field("ref_guid", STRING);
    builder.add_text_field("ref_guid_fileid", STRING);
    builder.build()
}

pub(crate) fn build_refs_fields(schema: &Schema) -> ReferenceFields {
    ReferenceFields {
        source_id: schema.get_field("source_id").expect("source_id"),
        source_path: schema.get_field("source_path").expect("source_path"),
        source_guid: schema.get_field("source_guid").expect("source_guid"),
        occurrences: schema.get_field("occurrences").expect("occurrences"),
        source_kind: schema.get_field("source_kind").expect("source_kind"),
        ref_guid: schema.get_field("ref_guid").expect("ref_guid"),
        ref_guid_fileid: schema
            .get_field("ref_guid_fileid")
            .expect("ref_guid_fileid"),
    }
}
