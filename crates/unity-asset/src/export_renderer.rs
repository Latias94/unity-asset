use crate::{
    UnityValue as Value,
    typed::{Color, MaterialRef},
    *,
};
use decode::{ResourceResolver, StreamingInfo, mesh::Mesh, texture::Texture2D};
use std::{
    collections::BTreeMap,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

fn key(id: ObjectId) -> String {
    let file = match id {
        ObjectId::Binary { file_index, .. } => file_index,
        ObjectId::Yaml { .. } => 0,
    };
    format!("{}_{}_{}", id.source().0, file, id.path_id())
}
fn reference(view: &impl ObjectView, owner: ObjectId, value: &Value) -> Result<Option<ObjectId>> {
    match owner {
        ObjectId::Yaml { source, .. } => view.resolve_yaml_ref(
            source,
            YamlRef::from_unity_value(value)
                .ok_or_else(|| Error::invalid_data("invalid YAML reference"))?,
        ),
        _ => view.resolve_pptr(
            owner,
            PPtr::from_unity_value(value).ok_or_else(|| Error::invalid_data("invalid PPtr"))?,
        ),
    }
}
fn material_name(view: &impl ObjectView, id: ObjectId) -> Result<String> {
    let name = view
        .get_object(id)?
        .name()
        .unwrap_or("Material")
        .replace(|ch: char| !ch.is_ascii_alphanumeric(), "_");
    Ok(format!("{}_{}", name, key(id)))
}
pub fn export_material_mtl(
    view: &impl ObjectView,
    mat_id: ObjectId,
) -> Result<(String, Vec<(String, ObjectId)>)> {
    let material = view.get_typed::<MaterialRef>(mat_id)?;
    let mut text = format!("newmtl {}\n", material_name(view, mat_id)?);
    let mut alpha = 1.;
    for (slot, field, default) in [
        ("Ka", "_AmbientColor", 0.2),
        ("Kd", "_Color", 1.),
        ("Ks", "_SpecColor", 0.),
    ] {
        let color = material
            .color(field)
            .or_else(|| {
                if slot == "Kd" {
                    material.color("_BaseColor")
                } else {
                    None
                }
            })
            .and_then(Color::from_value)
            .unwrap_or(Color {
                r: default,
                g: default,
                b: default,
                a: 1.,
            });
        if slot == "Kd" {
            alpha = color.a;
        }
        writeln!(text, "{slot} {} {} {}", color.r, color.g, color.b).unwrap();
    }
    let shine = material
        .float("_Shininess")
        .and_then(Value::as_f64)
        .unwrap_or(0.);
    writeln!(text, "Tr {}\nNs {}", 1. - alpha, shine * 1000.).unwrap();
    let mut textures = Vec::new();
    for (slot, fields) in [
        ("map_Kd", ["_MainTex", "_BaseMap"]),
        ("map_bump", ["_BumpMap", "_NormalMap"]),
        ("map_Ks", ["_SpecGlossMap", "_SpecMap"]),
    ] {
        for field in fields {
            if let Some(pointer) = material
                .tex_env(field)
                .and_then(|entry| entry.get("m_Texture"))
                && let Some(texture) = reference(view, mat_id, pointer)?
                && view.get_object(texture)?.class_id.0 == 28
            {
                let filename = format!("texture_{}.png", key(texture));
                writeln!(text, "{slot} {filename}").unwrap();
                textures.push((filename, texture));
                break;
            }
        }
    }
    Ok((text, textures))
}
struct Resources<'a>(&'a Environment, ObjectId);
impl ResourceResolver for Resources<'_> {
    fn resolve(&self, info: &StreamingInfo) -> Result<Vec<u8>> {
        self.0
            .read_stream_data(self.1, &info.path, info.offset, info.size.into())
    }
}
fn version(env: &Environment, id: ObjectId) -> Result<(&str, i32)> {
    if let ObjectId::Binary {
        source, file_index, ..
    } = id
    {
        let file = env.source(source)?.serialized_file(file_index)?;
        Ok((file.unity_version(), file.target_platform()))
    } else {
        Ok(("2021.3.0f1", 0))
    }
}
fn mesh_id(env: &Environment, id: ObjectId) -> Result<ObjectId> {
    let renderer = env.get_object(id)?;
    let owner = match renderer.class_id.0 {
        137 => id,
        23 => {
            let go = reference(
                env,
                id,
                renderer
                    .get("m_GameObject")
                    .ok_or_else(|| Error::not_found("m_GameObject"))?,
            )?
            .ok_or_else(|| Error::not_found("GameObject"))?;
            let mut filter = None;
            for entry in env
                .get_object(go)?
                .get("m_Component")
                .and_then(Value::as_array)
                .unwrap_or_default()
            {
                if let Some(component) = reference(
                    env,
                    go,
                    entry
                        .get("component")
                        .or_else(|| entry.get("second"))
                        .unwrap_or(entry),
                )? && env.get_object(component)?.class_id.0 == 33
                {
                    filter = Some(component);
                    break;
                }
            }
            filter.ok_or_else(|| Error::not_found("MeshFilter"))?
        }
        _ => {
            return Err(Error::invalid_data(
                "expected MeshRenderer or SkinnedMeshRenderer",
            ));
        }
    };
    reference(
        env,
        owner,
        env.get_object(owner)?
            .get("m_Mesh")
            .ok_or_else(|| Error::not_found("m_Mesh"))?,
    )?
    .ok_or_else(|| Error::not_found("Mesh"))
}
fn subsets(renderer: &UnityClass, total: usize) -> Result<Vec<usize>> {
    let mut indices = Vec::new();
    if let Some(value) = renderer.get("m_SubsetIndices") {
        match value.as_typed_array() {
            Some(TypedArray::U32(values)) => {
                indices.extend(values.iter().map(|&index| index as usize))
            }
            Some(TypedArray::I32(values)) => {
                indices.extend(values.iter().map(|&index| index as usize))
            }
            _ => {
                for index in value.as_array().unwrap_or_default() {
                    indices.push(
                        index
                            .as_u64()
                            .ok_or_else(|| Error::invalid_data("subset index"))?
                            as usize,
                    );
                }
            }
        }
    }
    if indices.is_empty() {
        let first = renderer
            .get_path("m_StaticBatchInfo.firstSubMesh")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let count = renderer
            .get_path("m_StaticBatchInfo.subMeshCount")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let end = if count == 0 {
            total
        } else {
            first.saturating_add(count)
        };
        if end > total || first > end {
            return Err(Error::invalid_data("static batch exceeds submeshes"));
        }
        indices.extend(first..end);
    }
    Ok(indices)
}
#[derive(Debug)]
pub struct MeshRendererExport {
    pub obj: PathBuf,
    pub mtl: PathBuf,
    pub textures: Vec<PathBuf>,
}
pub fn export_mesh_renderer(
    env: &Environment,
    renderer_id: ObjectId,
    output_dir: &Path,
) -> Result<MeshRendererExport> {
    let renderer = env.get_object(renderer_id)?;
    let id = mesh_id(env, renderer_id)?;
    let mut mesh = Mesh::from_class(
        env.get_object(id)?,
        version(env, id)?.0,
        Some(&Resources(env, id)),
    )?;
    let selected = subsets(renderer, mesh.sub_meshes.len())?;
    mesh.sub_meshes = selected
        .iter()
        .map(|&index| {
            mesh.sub_meshes
                .get(index)
                .cloned()
                .ok_or_else(|| Error::invalid_data("missing submesh"))
        })
        .collect::<Result<_>>()?;
    let mut materials = Vec::new();
    let mut library = BTreeMap::new();
    let mut textures = BTreeMap::new();
    for pointer in renderer
        .get("m_Materials")
        .and_then(Value::as_array)
        .unwrap_or_default()
    {
        if let Some(material) = reference(env, renderer_id, pointer)? {
            let (definition, links) = export_material_mtl(env, material)?;
            library.insert(material, definition);
            textures.extend(links);
            materials.push(Some(material_name(env, material)?));
        } else {
            materials.push(None);
        }
    }
    let mut obj = String::from("mtllib renderer.mtl\n");
    let mut groups = 0;
    for line in mesh.to_obj()?.lines() {
        writeln!(obj, "{line}").unwrap();
        if line.starts_with("g ") {
            if groups > 0
                && let Some(Some(name)) = materials.get(groups - 1)
            {
                writeln!(obj, "usemtl {name}").unwrap();
            }
            groups += 1;
        }
    }
    let mut result = MeshRendererExport {
        obj: output_dir.join("renderer.obj"),
        mtl: output_dir.join("renderer.mtl"),
        textures: vec![],
    };
    fs::create_dir_all(output_dir)?;
    for (filename, target) in textures {
        let (version, platform) = version(env, target)?;
        let texture = Texture2D::from_class(env.get_object(target)?)?
            .with_platform(platform)
            .with_version(version)?;
        let path = output_dir.join(filename);
        texture
            .decode_to_image(Some(&Resources(env, target)))?
            .save(&path)
            .map_err(|error| Error::invalid_data(error.to_string()))?;
        result.textures.push(path);
    }
    fs::write(&result.mtl, library.into_values().collect::<String>())?;
    fs::write(&result.obj, obj)?;
    Ok(result)
}
