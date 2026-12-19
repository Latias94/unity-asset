use super::*;
use crate::{EditSession, UnityClass};
use std::collections::BTreeSet;
pub struct Hierarchy;
fn required<'a>(c: &'a UnityClass, key: &str) -> Result<&'a V> {
    c.get(key).ok_or_else(|| Error::not_found(key))
}
fn transform(view: &dyn ObjectView, id: ObjectId) -> Result<ObjectId> {
    let class = view.get_object(id)?;
    if matches!(class.class_id.0, 4 | 224) {
        return Ok(id);
    }
    for component in components(view, id)? {
        if matches!(view.get_object(component)?.class_id.0, 4 | 224) {
            return Ok(component);
        }
    }
    Err(Error::not_found("Transform"))
}
fn father(view: &dyn ObjectView, id: ObjectId) -> Result<Option<ObjectId>> {
    let v = required(view.get_object(id)?, "m_Father")?;
    let target = resolve(view, id, v)?;
    if target.is_none()
        && !YamlRef::from_unity_value(v).is_some_and(YamlRef::is_null)
        && !PPtr::from_unity_value(v).is_some_and(PPtr::is_null)
    {
        return Err(Error::not_found("unresolved parent"));
    }
    Ok(target)
}
fn link(id: ObjectId, target: Option<ObjectId>) -> V {
    let path = target.map_or(0, |t| t.path_id().0);
    match id {
        ObjectId::Yaml { .. } => YamlRef::local(path).to_unity_value(),
        _ => PPtr::new(0, path).to_unity_value(),
    }
}
impl Hierarchy {
    /// Resolve slash-separated child names to a GameObject.
    pub fn find_child(view: &dyn ObjectView, mut go: ObjectId, path: &str) -> Result<ObjectId> {
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let t = transform(view, go)?;
            let children = required(view.get_object(t)?, "m_Children")?
                .as_array()
                .ok_or_else(|| Error::invalid_data("m_Children"))?;
            let mut found = None;
            for child in children {
                let Some(c) = resolve(view, t, child)? else {
                    continue;
                };
                let Some(g) = resolve(view, c, required(view.get_object(c)?, "m_GameObject")?)?
                else {
                    continue;
                };
                if view.get_object(g)?.name() == Some(part) {
                    found = Some(g);
                    break;
                }
            }
            go = found.ok_or_else(|| Error::not_found(part))?;
        }
        Ok(go)
    }
    /// Accept GameObjects or Transforms. None detaches to the scene root.
    pub fn reparent(
        session: &mut EditSession<'_>,
        child: ObjectId,
        parent: Option<ObjectId>,
    ) -> Result<()> {
        let view = session.view();
        let child = transform(&view, child)?;
        let parent = parent.map(|id| transform(&view, id)).transpose()?;
        let old = father(&view, child)?;
        if old == parent {
            return Ok(());
        }
        let mut ids = vec![child];
        for id in old.into_iter().chain(parent) {
            if child.source() != id.source() || child.file().ok() != id.file().ok() {
                return Err(Error::unsupported("cross-file reparent"));
            }
            ids.push(id)
        }
        let mut seen = BTreeSet::from([child]);
        let mut cursor = parent;
        while let Some(id) = cursor {
            if !seen.insert(id) {
                return Err(Error::conflict("hierarchy cycle"));
            }
            cursor = father(&view, id)?;
        }
        session.edit_many(&ids, |id, c| {
            if id == child {
                *c.get_mut("m_Father")
                    .ok_or_else(|| Error::not_found("m_Father"))? = link(id, parent);
            } else {
                let list = c
                    .get_mut("m_Children")
                    .and_then(V::as_array_mut)
                    .ok_or_else(|| Error::not_found("m_Children"))?;
                let matches = |v: &V| match id {
                    ObjectId::Yaml { .. } => YamlRef::from_unity_value(v)
                        .is_some_and(|r| r.guid.is_none() && r.file_id == child.path_id()),
                    _ => PPtr::from_unity_value(v) == Some(PPtr::new(0, child.path_id().0)),
                };
                let before = list.len();
                list.retain(|v| !matches(v));
                if Some(id) == old && list.len() == before {
                    return Err(Error::conflict("old parent does not contain child"));
                }
                if Some(id) == parent {
                    list.push(link(id, Some(child)))
                }
            }
            Ok(())
        })
    }
}
