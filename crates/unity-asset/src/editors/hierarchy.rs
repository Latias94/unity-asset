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
fn scene_roots(view: &dyn ObjectView, child: ObjectId) -> Result<Option<ObjectId>> {
    let mut roots = None;
    let source = view.environment().source(child.source())?;
    const SCENE_ROOTS: i32 = 1660057539;
    match child {
        ObjectId::Yaml { source: s, .. } => {
            for entry in source.document()?.entries() {
                let id = ObjectId::Yaml {
                    source: s,
                    anchor: entry.anchor,
                };
                let class = view.get_object(id)?;
                if (class.class_id.0 == SCENE_ROOTS || class.has_property("m_Roots"))
                    && roots.replace(id).is_some()
                {
                    return Err(Error::conflict("multiple SceneRoots"));
                }
            }
        }
        ObjectId::Binary {
            source: s,
            file_index,
            ..
        } => {
            for h in source.serialized_file(file_index)?.handles() {
                if h.info().class_id.0 == SCENE_ROOTS
                    || h.schema(view.environment().options()).is_ok_and(|schema| {
                        schema
                            .tree
                            .nodes()
                            .iter()
                            .any(|n| n.level == 1 && n.name == "m_Roots")
                    })
                {
                    let id = ObjectId::Binary {
                        source: s,
                        file_index,
                        path_id: h.info().path_id,
                    };
                    if roots.replace(id).is_some() {
                        return Err(Error::conflict("multiple SceneRoots"));
                    }
                }
            }
        }
    }
    Ok(roots)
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
        let roots = if old.is_none() || parent.is_none() {
            scene_roots(&view, child)?
        } else {
            None
        };
        ids.extend(roots);
        session.edit_many(&ids, |id, c| {
            if id == child {
                *c.get_mut("m_Father")
                    .ok_or_else(|| Error::not_found("m_Father"))? = link(id, parent);
            } else {
                let is_roots = Some(id) == roots;
                let field = if is_roots { "m_Roots" } else { "m_Children" };
                let list = c
                    .get_mut(field)
                    .and_then(V::as_array_mut)
                    .ok_or_else(|| Error::not_found(field))?;
                let matches = |v: &V| match id {
                    ObjectId::Yaml { .. } => YamlRef::from_unity_value(v)
                        .is_some_and(|r| r.guid.is_none() && r.file_id == child.path_id()),
                    _ => PPtr::from_unity_value(v) == Some(PPtr::new(0, child.path_id().0)),
                };
                let before = list.len();
                list.retain(|v| !matches(v));
                if Some(id) == old.or(roots) && list.len() == before {
                    return Err(Error::conflict(
                        "old parent or SceneRoots does not contain child",
                    ));
                }
                if Some(id) == parent.or(roots) {
                    list.push(link(id, Some(child)))
                }
            }
            Ok(())
        })
    }
}
