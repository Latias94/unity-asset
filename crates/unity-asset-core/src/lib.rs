//! Core data structures, strongly-typed Unity identities, static ClassIDs, and diagnostics.
//!
//! This crate is synchronous, runtime-agnostic, and format-neutral.

pub mod class;
pub mod class_ids;
pub mod error;
pub mod identity;
pub mod line_ending;
pub mod value;

pub use class::UnityClass;
pub use class_ids::{class_id_by_name, class_name};
pub use error::{ErrorContext, Result, UnityAssetError};
pub use identity::{ClassId, Guid, PPtr, PathId, ScriptId, YamlRef};
pub use line_ending::LineEnding;
pub use value::{TypedArray, UnityValue};

/// Unity YAML tag URI (`%TAG !u! tag:unity3d.com,2011:`).
pub const UNITY_TAG_URI: &str = "tag:unity3d.com,2011:";

/// Unity YAML specification version (`%YAML 1.1`).
pub const UNITY_YAML_VERSION: (u32, u32) = (1, 1);

#[cfg(test)]
mod tests {
    use super::*;
    use indexmap::IndexMap;

    #[test]
    fn unity_value_stays_compact() {
        assert!(std::mem::size_of::<UnityValue>() <= 32);
    }

    #[test]
    fn class_id_mappings_are_authoritative() {
        assert_eq!(class_name(class_ids::ids::GAME_OBJECT), Some("GameObject"));
        assert_eq!(
            class_name(class_ids::ids::RENDER_TEXTURE),
            Some("RenderTexture")
        );
        assert_eq!(class_name(class_ids::ids::CUBEMAP), Some("Cubemap"));
        assert_eq!(class_name(184), Some("SubstanceArchive"));
        assert_eq!(
            class_name(class_ids::ids::SPRITE_ATLAS),
            Some("SpriteAtlas")
        );
        assert_eq!(class_id_by_name("RectTransform"), Some(224));
    }

    #[test]
    fn path_id_preserves_negative_values() {
        let neg = PathId::new(-9_223_188_887_584_996_380);
        assert!(!neg.is_null());
        assert_eq!(neg.as_i64(), -9_223_188_887_584_996_380);
        assert!(PathId::NULL.is_null());
    }

    #[test]
    fn pptr_accepts_both_key_conventions() {
        let mut a = IndexMap::new();
        a.insert("m_FileID".to_owned(), UnityValue::Int(2));
        a.insert("m_PathID".to_owned(), UnityValue::Int(-42));
        assert_eq!(
            PPtr::from_unity_value(&UnityValue::object(a)),
            Some(PPtr::new(2, -42))
        );

        let mut b = IndexMap::new();
        b.insert("fileID".to_owned(), UnityValue::Int(0));
        b.insert("pathID".to_owned(), UnityValue::Int(99));
        assert_eq!(
            PPtr::from_unity_value(&UnityValue::object(b)),
            Some(PPtr::new(0, 99))
        );
    }

    #[test]
    fn uint64_max_roundtrips_json_and_accessors() {
        let max = UnityValue::UInt(u64::MAX);
        assert_eq!(max.as_u64(), Some(u64::MAX));
        assert_eq!(max.as_i64(), None);
        let json = serde_json::to_string(&max).unwrap();
        let back: UnityValue = serde_json::from_str(&json).unwrap();
        assert_eq!(back, max);
    }

    #[test]
    fn line_ending_detects_correctly_and_defaults_lf() {
        assert_eq!(LineEnding::default(), LineEnding::Lf);
        assert_eq!(LineEnding::detect(b"a\nb\n"), LineEnding::Lf);
        assert_eq!(LineEnding::detect(b"a\r\nb\r\n"), LineEnding::CrLf);
        assert_eq!(LineEnding::detect(b"no-newline"), LineEnding::Lf);
    }

    #[test]
    fn guid_hex_roundtrip() {
        let g = Guid::from_hex("41a50c7ec2e24c40a626328cd227b5b5").unwrap();
        let null = YamlRef::external(0, g, 3);
        assert!(null.is_null());
        assert!(!null.is_external());
        assert_eq!(g.to_hex(), "41a50c7ec2e24c40a626328cd227b5b5");
        assert!(!g.is_zero());
    }

    #[test]
    fn unity_class_dot_path_lookup() {
        let mut inner = IndexMap::new();
        inner.insert("m_PathID".to_owned(), UnityValue::Int(-7));
        let mut rd = IndexMap::new();
        rd.insert("texture".to_owned(), UnityValue::object(inner));
        let mut cls = UnityClass::new(class_ids::ids::SPRITE, "Sprite");
        cls.set("m_RD", UnityValue::object(rd));
        assert_eq!(
            cls.get_path("m_RD.texture.m_PathID")
                .and_then(UnityValue::as_i64),
            Some(-7)
        );
    }
}
