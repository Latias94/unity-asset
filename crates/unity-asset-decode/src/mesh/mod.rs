//! Unity vertex streams and submesh index ranges. Coordinates stay in Unity
//! space until OBJ export, which mirrors X and reverses winding.
mod vertex;
use crate::{ResourceResolver, Result, StreamingInfo, UnityAssetError as Error, bytes, uint};
use std::fmt::Write;
use unity_asset_binary::UnityVersion;
use unity_asset_core::{UnityClass, UnityValue as Value};
pub use vertex::{Channel, VertexFormat};

#[derive(Debug, Clone)]
pub struct Aabb {
    pub center: [f32; 3],
    pub extent: [f32; 3],
}
impl Aabb {
    fn parse(v: &Value) -> Result<Self> {
        let vec3 = |k: &str| {
            let coord = |axis| {
                v.get(k)
                    .and_then(|v| v.get(axis))
                    .and_then(Value::as_f64)
                    .map(|n| n as f32)
                    .ok_or_else(|| Error::invalid_data("invalid localAABB"))
            };
            Ok::<_, Error>([coord("x")?, coord("y")?, coord("z")?])
        };
        Ok(Self {
            center: vec3("m_Center")?,
            extent: vec3("m_Extent")?,
        })
    }
}
#[derive(Debug, Clone)]
pub struct SubMesh {
    pub first_byte: u32,
    pub index_count: u32,
    pub topology: u32,
    pub base_vertex: u32,
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub local_aabb: Option<Aabb>,
    pub triangles: Vec<[u32; 3]>,
}
impl SubMesh {
    fn parse(v: &Value, buffer: &[u8], width: usize, vertices: usize) -> Result<Self> {
        let field = |k| v.get(k).map_or(Ok(0), |x| uint(Some(x), k));
        let mut sub = Self {
            first_byte: field("firstByte")?,
            index_count: uint(v.get("indexCount"), "indexCount")?,
            topology: field("topology")?,
            base_vertex: field("baseVertex")?,
            first_vertex: field("firstVertex")?,
            vertex_count: field("vertexCount")?,
            local_aabb: v.get("localAABB").map(Aabb::parse).transpose()?,
            triangles: Vec::new(),
        };
        if sub.index_count == 0 {
            return Ok(sub);
        }
        if sub.topology != 0 {
            return Err(Error::unsupported(format!(
                "mesh topology {}",
                sub.topology
            )));
        }
        if !sub.index_count.is_multiple_of(3) || !(sub.first_byte as usize).is_multiple_of(width) {
            return Err(Error::invalid_data("misaligned triangle list"));
        }
        let data = buffer
            .get(sub.first_byte as usize..)
            .filter(|b| b.len() / width >= sub.index_count as usize)
            .ok_or_else(|| Error::invalid_data("truncated index buffer"))?;
        let index = |b: &[u8]| {
            let raw = if width == 2 {
                u16::from_le_bytes(b[..2].try_into().unwrap()) as u32
            } else {
                u32::from_le_bytes(b[..4].try_into().unwrap())
            };
            raw.checked_add(sub.base_vertex)
                .filter(|&i| (i as usize) < vertices)
                .ok_or_else(|| Error::invalid_data("mesh index outside vertex range"))
        };
        for tri in data
            .chunks_exact(width * 3)
            .take(sub.index_count as usize / 3)
        {
            sub.triangles.push([
                index(tri)?,
                index(&tri[width..])?,
                index(&tri[width * 2..])?,
            ]);
        }
        Ok(sub)
    }
}
#[derive(Debug, Clone, Default)]
pub struct Mesh {
    pub name: String,
    pub vertices: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
    pub colors: Vec<[f32; 4]>,
    /// Preserve up to four components in each Unity UV set.
    pub uv: [Vec<[f32; 4]>; 8],
    pub sub_meshes: Vec<SubMesh>,
    pub channels: Vec<Channel>,
    pub index_format: u32,
    pub stream_data: StreamingInfo,
}
impl Mesh {
    pub fn from_class(
        c: &UnityClass,
        unity_version: &str,
        resolver: Option<&dyn ResourceResolver>,
    ) -> Result<Self> {
        let year = UnityVersion::parse(unity_version)?.major;
        let stream_data = StreamingInfo::parse(c.get("m_StreamData"))?;
        let raw = bytes(c.get_path("m_VertexData.m_DataSize"))?;
        let data = stream_data.data(&raw, resolver)?;
        let compressed = |key| c.get_path(key).and_then(Value::as_u64).unwrap_or_default() > 0;
        if (data.is_empty() && compressed("m_CompressedMesh.m_Vertices.m_NumItems"))
            || compressed("m_CompressedMesh.m_Triangles.m_NumItems")
                && c.get("m_IndexBuffer")
                    .and_then(Value::as_raw_bytes)
                    .is_none_or(<[u8]>::is_empty)
        {
            return Err(Error::unsupported(
                "CompressedMesh unpacking not implemented",
            ));
        }
        let count = uint(c.get_path("m_VertexData.m_VertexCount"), "m_VertexCount")? as usize;
        let channels = c
            .get_path("m_VertexData.m_Channels")
            .and_then(Value::as_array)
            .unwrap_or_default();
        let index_format = c
            .get("m_IndexFormat")
            .map_or(Ok(0), |v| uint(Some(v), "m_IndexFormat"))?;
        let width = match index_format {
            0 => 2,
            1 => 4,
            _ => return Err(Error::unsupported("mesh index format")),
        };
        let mut mesh = Self {
            name: c.name().unwrap_or_default().into(),
            index_format,
            stream_data: stream_data.clone(),
            ..Default::default()
        };
        let legacy_streams = match year {
            ..4 => return Err(Error::unsupported("pre-Unity 4 vertex streams")),
            4 => Some(
                c.get_path("m_VertexData.m_Streams")
                    .and_then(Value::as_array)
                    .ok_or_else(|| Error::unsupported("missing Unity 4 vertex streams"))?,
            ),
            _ => None,
        };
        mesh.unpack(channels, &data, year, count, legacy_streams)?;
        let indices = bytes(c.get("m_IndexBuffer"))?;
        let subs = c
            .get("m_SubMeshes")
            .and_then(Value::as_array)
            .unwrap_or_default();
        if !indices.is_empty() && subs.is_empty() {
            return Err(Error::invalid_data("missing mesh index ranges"));
        }
        for v in subs {
            mesh.sub_meshes
                .push(SubMesh::parse(v, &indices, width, count)?)
        }
        Ok(mesh)
    }
    pub fn triangles(&self) -> impl Iterator<Item = &[u32; 3]> {
        self.sub_meshes.iter().flat_map(|s| &s.triangles)
    }
    pub fn to_obj(&self) -> Result<String> {
        let uv = !self.uv[0].is_empty();
        let normals = !self.normals.is_empty();
        if (uv && self.uv[0].len() != self.vertices.len())
            || (normals && self.normals.len() != self.vertices.len())
        {
            return Err(Error::invalid_data("inconsistent OBJ attribute counts"));
        }
        let name = self.name.replace(char::is_whitespace, "_");
        let mut out = format!("g {name}\n");
        for [x, y, z] in &self.vertices {
            writeln!(out, "v {} {y} {z}", -x).unwrap()
        }
        for [u, v, ..] in &self.uv[0] {
            writeln!(out, "vt {u} {v}").unwrap()
        }
        for [x, y, z] in &self.normals {
            writeln!(out, "vn {} {y} {z}", -x).unwrap()
        }
        for (i, sub) in self.sub_meshes.iter().enumerate() {
            writeln!(out, "g {name}_{i}").unwrap();
            for tri in &sub.triangles {
                out.push('f');
                for &idx in tri.iter().rev() {
                    if idx as usize >= self.vertices.len() {
                        return Err(Error::invalid_data("OBJ vertex index out of range"));
                    }
                    let n = u64::from(idx) + 1;
                    match (uv, normals) {
                        (true, true) => write!(out, " {n}/{n}/{n}"),
                        (true, false) => write!(out, " {n}/{n}"),
                        (false, true) => write!(out, " {n}//{n}"),
                        _ => write!(out, " {n}"),
                    }
                    .unwrap();
                }
                out.push('\n');
            }
        }
        Ok(out)
    }
}
