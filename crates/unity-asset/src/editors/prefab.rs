use super::*;
use crate::{EditSession, UnityClass};
const PATH: &str = "m_Modification.m_Modifications";
pub struct PrefabInstance;
fn find(list: &[V], target: YamlRef, path: &str) -> Option<usize> {
    list.iter().position(|v| {
        v.get("target").and_then(YamlRef::from_unity_value) == Some(target)
            && v.get("propertyPath").and_then(V::as_str) == Some(path)
    })
}
impl PrefabInstance {
    pub fn modifications(class: &UnityClass) -> Result<&[V]> {
        if class.class_id.0 != 1001 {
            return Err(Error::invalid_data("expected PrefabInstance"));
        }
        class
            .get_path(PATH)
            .and_then(V::as_array)
            .ok_or_else(|| Error::not_found(PATH))
    }
    pub fn get<'a>(class: &'a UnityClass, target: YamlRef, path: &str) -> Result<Option<&'a V>> {
        let list = Self::modifications(class)?;
        Ok(find(list, target, path).map(|i| &list[i]))
    }
    pub fn upsert(
        session: &mut EditSession<'_>,
        id: ObjectId,
        target: YamlRef,
        path: &str,
        value: &str,
        reference: YamlRef,
    ) -> Result<()> {
        Self::change(session, id, target, path, Some((value, reference)))
    }
    pub fn remove(
        session: &mut EditSession<'_>,
        id: ObjectId,
        target: YamlRef,
        path: &str,
    ) -> Result<()> {
        Self::change(session, id, target, path, None)
    }
    fn change(
        session: &mut EditSession<'_>,
        id: ObjectId,
        target: YamlRef,
        path: &str,
        update: Option<(&str, YamlRef)>,
    ) -> Result<()> {
        if session.view().is_stripped(id)? {
            return Err(Error::unsupported(
                "edit the owning prefab instance, not a stripped entry",
            ));
        }
        session.edit_object(id, |c| {
            let index = find(Self::modifications(c)?, target, path);
            let list = c
                .get_path_mut(PATH)
                .and_then(V::as_array_mut)
                .ok_or_else(|| Error::not_found(PATH))?;
            match (update, index) {
                (Some((value, reference)), Some(i)) => {
                    for (key, v) in [
                        ("value", V::from(value)),
                        ("objectReference", reference.to_unity_value()),
                    ] {
                        *list[i].get_mut(key).ok_or_else(|| Error::not_found(key))? = v;
                    }
                }
                (Some((value, reference)), None) => list.push(V::object(indexmap::indexmap! {
                    "target".into() => target.to_unity_value(),
                    "propertyPath".into() => path.into(),
                    "value".into() => value.into(),
                    "objectReference".into() => reference.to_unity_value(),
                })),
                (None, Some(i)) => {
                    list.remove(i);
                }
                (None, None) => return Err(Error::not_found(path)),
            }
            Ok(())
        })
    }
}
