//! Higher-level operations always read through the session overlay.
use crate::{Error, ObjectId, ObjectView, PPtr, Result, UnityValue as V, YamlRef};
pub mod hierarchy;
pub mod prefab;
pub mod ui;
pub mod unity_event;
pub use hierarchy::Hierarchy;
pub use prefab::PrefabInstance;
pub use ui::{Ui, UiKind};
pub use unity_event::{PersistentCall, UnityEvent};
fn resolve(view: &dyn ObjectView, id: ObjectId, value: &V) -> Result<Option<ObjectId>> {
    let bad = || Error::invalid_data("invalid object reference");
    match id {
        ObjectId::Binary { .. } => {
            view.resolve_pptr(id, PPtr::from_unity_value(value).ok_or_else(bad)?)
        }
        ObjectId::Yaml { source, .. } => {
            view.resolve_yaml_ref(source, YamlRef::from_unity_value(value).ok_or_else(bad)?)
        }
    }
}
fn components(view: &dyn ObjectView, go: ObjectId) -> Result<Vec<ObjectId>> {
    let class = view.get_object(go)?;
    let list = class
        .get("m_Component")
        .and_then(V::as_array)
        .ok_or_else(|| Error::not_found("m_Component"))?;
    let mut ids = Vec::new();
    for entry in list {
        if let Some(id) = resolve(
            view,
            go,
            entry
                .get("component")
                .or_else(|| entry.get("second"))
                .unwrap_or(entry),
        )? {
            ids.push(id)
        }
    }
    Ok(ids)
}
