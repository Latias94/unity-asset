//! ShaderLab reconstruction. Compiled GPU code is identified in comments.
mod program;
mod state;
use crate::{Result, UnityAssetError as Error, bytes, uint};
use program::ShaderProgram;
use std::collections::BTreeSet;
use std::fmt::Write;
use unity_asset_core::{UnityClass, UnityValue as V};

const PROGRAM_FIELDS: [(&str, &str); 6] = [
    ("progVertex", "vp"),
    ("progFragment", "fp"),
    ("progGeometry", "gp"),
    ("progHull", "hp"),
    ("progDomain", "dp"),
    ("progRayTracing", "rt"),
];

fn collect_parameter_blob_indices(form: &V) -> BTreeSet<usize> {
    let mut indices = BTreeSet::new();
    let push_u64 = |value: &V, out: &mut BTreeSet<usize>| {
        if let Some(index) = value.as_u64().and_then(|v| usize::try_from(v).ok()) {
            out.insert(index);
        }
    };
    for sub in list(form, "m_SubShaders") {
        for pass in list(sub, "m_Passes") {
            for (field, _) in PROGRAM_FIELDS {
                let Some(prog) = pass.get(field) else {
                    continue;
                };
                let Some(raw) = prog.get("m_ParameterBlobIndices") else {
                    continue;
                };
                if let Some(typed) = raw.as_typed_array() {
                    for value in typed.to_unity_values() {
                        push_u64(&value, &mut indices);
                    }
                } else if let Some(rows) = raw.as_array() {
                    for row in rows {
                        if let Some(typed) = row.as_typed_array() {
                            for value in typed.to_unity_values() {
                                push_u64(&value, &mut indices);
                            }
                        } else if let Some(items) = row.as_array() {
                            for item in items {
                                push_u64(item, &mut indices);
                            }
                        } else {
                            push_u64(row, &mut indices);
                        }
                    }
                }
            }
        }
    }
    indices
}

#[derive(Debug, Clone)]
pub struct Shader {
    pub name: String,
    form: Option<V>,
    legacy: String,
    programs: Vec<ShaderProgram>,
}
fn text<'a>(v: &'a V, key: &str) -> &'a str {
    v.get(key).and_then(V::as_str).unwrap_or_default()
}
fn list<'a>(v: &'a V, key: &str) -> &'a [V] {
    v.get(key).and_then(V::as_array).unwrap_or_default()
}
fn number(v: &V, key: &str) -> i64 {
    v.get(key).and_then(V::as_i64).unwrap_or_default()
}
fn quote(s: &str) -> String {
    format!("{s:?}")
}
fn tags(out: &mut String, v: &V, indent: &str) {
    let Some(tags) = v.get("m_Tags") else { return };
    let tags = tags.get("tags").unwrap_or(tags);
    let mut pairs = vec![];
    if let Some(items) = tags.as_array() {
        for item in items {
            if let Some([k, v]) = item.as_array() {
                pairs.push((
                    k.as_str().unwrap_or_default(),
                    v.as_str().unwrap_or_default(),
                ));
            } else {
                pairs.push((text(item, "first"), text(item, "second")));
            }
        }
    } else if let Some(map) = tags.as_object() {
        for (k, v) in map {
            if let Some(v) = v.as_str() {
                pairs.push((k.as_str(), v));
            }
        }
    }
    if !pairs.is_empty() {
        write!(out, "{indent}Tags {{").unwrap();
        for (k, v) in pairs {
            write!(out, " {} = {}", quote(k), quote(v)).unwrap();
        }
        out.push_str(" }\n");
    }
}
fn property(out: &mut String, p: &V) -> Result<()> {
    let defaults = p.get("m_DefValue");
    let values = defaults
        .and_then(V::as_typed_array)
        .map(|a| a.to_unity_values());
    let [x, y, z, w] = std::array::from_fn(|i| {
        p.get(&format!("m_DefValue[{i}]"))
            .or_else(|| p.get(&format!("m_DefValue_{i}_")))
            .or_else(|| values.as_deref().or_else(|| defaults?.as_array())?.get(i))
            .and_then(V::as_f64)
            .unwrap_or(0.) as f32
    });
    let kind = number(p, "m_Type");
    let (ty, value) = match kind {
        0 | 1 => (
            (if kind == 0 { "Color" } else { "Vector" }).into(),
            format!("({x}, {y}, {z}, {w})"),
        ),
        2 => ("Float".into(), x.to_string()),
        3 => (format!("Range({y}, {z})"), x.to_string()),
        4 => {
            let tex = p.get("m_DefTexture").unwrap_or(&V::Null);
            let ty = match number(tex, "m_TexDim") {
                0 | 2 => "2D",
                1 => "any",
                3 => "3D",
                4 => "Cube",
                5 => "2DArray",
                6 => "CubeArray",
                n => return Err(Error::unsupported(format!("texture dimension {n}"))),
            };
            (
                ty.into(),
                format!("{} {{}}", quote(text(tex, "m_DefaultName"))),
            )
        }
        5 => ("Integer".into(), (x as i32).to_string()),
        n => return Err(Error::unsupported(format!("shader property type {n}"))),
    };
    out.push_str("    ");
    for a in list(p, "m_Attributes").iter().filter_map(V::as_str) {
        write!(out, "[{a}] ").unwrap();
    }
    writeln!(
        out,
        "{} ({}, {ty}) = {value}",
        text(p, "m_Name"),
        quote(text(p, "m_Description"))
    )
    .unwrap();
    Ok(())
}
impl Shader {
    pub fn from_class(c: &UnityClass) -> Result<Self> {
        let form = c
            .get("m_ParsedForm")
            .filter(|v| v.as_object().is_some())
            .cloned();
        let name = form
            .as_ref()
            .map(|v| text(v, "m_Name"))
            .filter(|s| !s.is_empty())
            .or_else(|| c.name())
            .unwrap_or_default()
            .to_owned();
        let mut legacy = String::new();
        let programs = if let Some(parsed) = form.as_ref() {
            let parameter_blobs = collect_parameter_blob_indices(parsed);
            program::read(c, &parameter_blobs)?
        } else {
            let script = c.get("m_Script");
            legacy = match script.and_then(V::as_str) {
                Some(s) => s.into(),
                None => String::from_utf8(bytes(script)?)
                    .map_err(|e| Error::with_source("invalid ShaderLab UTF-8", e))?,
            };
            legacy.truncate(legacy.trim_end_matches('\0').len());
            program::read_legacy(c)?
        };
        Ok(Self {
            name,
            form,
            legacy,
            programs,
        })
    }
    pub fn export_shaderlab(&self) -> Result<String> {
        let Some(form) = &self.form else {
            if self.legacy.trim().is_empty() {
                return Err(Error::unsupported("missing shader source"));
            }
            let mut out = self.legacy.clone();
            for program in &self.programs {
                out.push('\n');
                program.annotate_legacy(&mut out);
            }
            return Ok(out);
        };
        if self.name.is_empty() {
            return Err(Error::invalid_data("missing shader name"));
        }
        let mut out = format!("Shader {} {{\n  Properties {{\n", quote(&self.name));
        for prop in list(form.get("m_PropInfo").unwrap_or(form), "m_Props") {
            property(&mut out, prop)?;
        }
        out.push_str("  }\n");
        for program in &self.programs {
            program.summary(&mut out);
        }
        for sub in list(form, "m_SubShaders") {
            out.push_str("  SubShader {\n");
            let lod = number(sub, "m_LOD");
            if lod != 0 {
                writeln!(out, "    LOD {lod}").unwrap()
            }
            tags(&mut out, sub, "    ");
            for pass in list(sub, "m_Passes") {
                match number(pass, "m_Type") {
                    1 => writeln!(out, "    UsePass {}", quote(text(pass, "m_UseName"))).unwrap(),
                    2 => writeln!(
                        out,
                        "    GrabPass {{ {} }}",
                        quote(text(pass, "m_TextureName"))
                    )
                    .unwrap(),
                    0 => {
                        out.push_str("    Pass {\n");
                        state::emit(&mut out, pass);
                        for (field, stage) in PROGRAM_FIELDS {
                            let Some(prog) = pass.get(field) else {
                                continue;
                            };
                            for record in list(prog, "m_SubPrograms").iter().chain(
                                list(prog, "m_PlayerSubPrograms")
                                    .iter()
                                    .flat_map(|v| v.as_array().unwrap_or_default()),
                            ) {
                                let index = uint(record.get("m_BlobIndex"), "m_BlobIndex")?;
                                let kind = number(record, "m_GpuProgramType");
                                writeln!(
                                    out,
                                    "      // Program {stage} SubProgram {index} GPU type {kind}"
                                )
                                .unwrap();
                                for program in &self.programs {
                                    program.describe(&mut out, index as usize, kind);
                                }
                            }
                        }
                        out.push_str("    }\n");
                    }
                    n => return Err(Error::unsupported(format!("shader pass type {n}"))),
                }
            }
            out.push_str("  }\n");
        }
        for (key, label) in [
            ("m_FallbackName", "Fallback"),
            ("m_CustomEditorName", "CustomEditor"),
        ] {
            let value = text(form, key);
            if !value.is_empty() {
                writeln!(out, "  {label} {}", quote(value)).unwrap()
            }
        }
        out.push_str("}\n");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn obj<const N: usize>(fields: [(&str, V); N]) -> V {
        V::object(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
    #[test]
    fn legacy_source() {
        let mut c = UnityClass::new(48, "Shader");
        c.set("m_Script", b"Shader \"Simple\" {}\0".to_vec());
        assert_eq!(
            Shader::from_class(&c).unwrap().export_shaderlab().unwrap(),
            "Shader \"Simple\" {}"
        );
    }
    #[test]
    fn legacy_subprogram_blob() {
        let mut class = UnityClass::new(48, "Shader");
        class.set("m_Script", "Shader \"Legacy\" {}");
        let mut data: Vec<_> = [1u32, 12, 32, 201509030, 1, 0, 0, 0, 0, 4]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.extend(b"GLSL");
        class.set("decompressedSize", data.len() as u32);
        class.set("m_SubProgramBlob", lz4_flex::block::compress(&data));
        let output = Shader::from_class(&class)
            .unwrap()
            .export_shaderlab()
            .unwrap();
        assert!(output.starts_with("Shader \"Legacy\" {}"));
        assert!(output.contains("ShaderSubProgram 0: version 201509030"));
        assert!(output.contains("// GLSL"));
        class.set("decompressedSize", 1);
        assert!(Shader::from_class(&class).is_err());
    }

    #[test]
    fn dynamic_culling_property() {
        for name in [V::from("_Cull"), obj([("name", "_Cull".into())])] {
            let mut class = UnityClass::new(48, "Shader");
            let culling = obj([("name", name), ("val", 2.into())]);
            let pass = obj([("m_State", obj([("culling", culling)]))]);
            let sub = obj([("m_Passes", V::Array(vec![pass]))]);
            class.set(
                "m_ParsedForm",
                obj([
                    ("m_Name", "Dynamic".into()),
                    ("m_SubShaders", V::Array(vec![sub])),
                ]),
            );
            let output = Shader::from_class(&class)
                .unwrap()
                .export_shaderlab()
                .unwrap();
            assert!(output.contains("Cull [_Cull]"));
        }
    }

    #[test]
    fn serialized_pass_and_program() {
        let mut c = UnityClass::new(48, "Shader");
        let prop = obj([
            ("m_Name", "_Amount".into()),
            ("m_Type", 3.into()),
            ("m_Description", "Amount".into()),
            ("m_DefValue[0]", 0.5.into()),
            ("m_DefValue[2]", 1.into()),
        ]);
        let tag = obj([("first", "Queue".into()), ("second", "Transparent".into())]);
        let state = obj([
            ("m_Name", "Overlay".into()),
            (
                "rtBlend0",
                obj([
                    ("srcBlend", obj([("val", 5.into())])),
                    ("destBlend", 10.into()),
                    ("colMask", 14.into()),
                ]),
            ),
            ("culling", 0.into()),
            ("zTest", 4.into()),
            ("zWrite", 0.into()),
            ("offsetUnits", 2.into()),
            ("stencilRef", 4.into()),
            ("stencilOp", obj([("pass", 2.into())])),
        ]);
        let record = obj([("m_BlobIndex", 0.into()), ("m_GpuProgramType", 1.into())]);
        let pass = obj([
            ("m_State", state),
            (
                "progVertex",
                obj([("m_SubPrograms", V::Array(vec![record]))]),
            ),
        ]);
        let sub = obj([
            ("m_Tags", obj([("tags", V::Array(vec![tag]))])),
            ("m_Passes", V::Array(vec![pass])),
        ]);
        c.set(
            "m_ParsedForm",
            obj([
                ("m_Name", "UI/Sample".into()),
                ("m_PropInfo", obj([("m_Props", V::Array(vec![prop]))])),
                ("m_SubShaders", V::Array(vec![sub])),
                ("m_FallbackName", "Diffuse".into()),
                ("m_CustomEditorName", "Inspector".into()),
            ]),
        );
        let mut data: Vec<_> = [1u32, 16, 44, 0, 202012090, 1, 0, 0, 0, 0, 1, 3]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.extend(b"FOG\0");
        data.extend(4u32.to_le_bytes());
        data.extend(b"GLSL");
        let compressed = lz4_flex::block::compress(&data);
        for (key, n) in [
            ("offsets", 0),
            ("compressedLengths", compressed.len()),
            ("decompressedLengths", data.len()),
        ] {
            c.set(key, V::Array(vec![V::Array(vec![V::UInt(n as u64)])]));
        }
        c.set("platforms", V::Array(vec![0.into()]));
        c.set("compressedBlob", compressed);
        let s = Shader::from_class(&c).unwrap().export_shaderlab().unwrap();
        for needle in [
            "Shader \"UI/Sample\"",
            "_Amount (\"Amount\", Range(0, 1)) = 0.5",
            "Tags { \"Queue\" = \"Transparent\" }",
            "Name \"Overlay\"",
            "Blend SrcAlpha OneMinusSrcAlpha",
            "ColorMask RGB",
            "Cull Off",
            "ZTest LEqual",
            "ZWrite Off",
            "Offset 0, 2",
            "Stencil {",
            "Pass Replace",
            "ShaderProgram openGL",
            "ShaderSubProgram 0: version 202012090",
            "FOG",
            "// GLSL",
            "Fallback \"Diffuse\"",
            "CustomEditor \"Inspector\"",
        ] {
            assert!(s.contains(needle), "missing {needle} in {s}");
        }
        // In segmented player builds the directory can address a different
        // LZ4 block. Numeric tables arrive as typed arrays from TypeTree.
        let directory: Vec<_> = [1u32, 0, 44, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut blob = lz4_flex::block::compress(&directory);
        let segment = lz4_flex::block::compress(&data[16..]);
        for (key, row) in [
            ("offsets", [0, blob.len()]),
            ("compressedLengths", [blob.len(), segment.len()]),
            ("decompressedLengths", [16, 44]),
        ] {
            c.set(
                key,
                V::Array(vec![V::typed_array(unity_asset_core::TypedArray::U32(
                    row.map(|x| x as u32).to_vec(),
                ))]),
            );
        }
        blob.extend(segment);
        c.set("compressedBlob", blob);
        assert_eq!(
            Shader::from_class(&c).unwrap().export_shaderlab().unwrap(),
            s
        );
        c.set("compressedBlob", vec![0xffu8]);
        assert!(Shader::from_class(&c).is_err());
    }
    #[test]
    fn player_parameter_blobs_are_skipped_by_index() {
        let mut c = UnityClass::new(48, "Shader");
        let record = obj([("m_BlobIndex", 1.into()), ("m_GpuProgramType", 5.into())]);
        let pass = obj([
            ("m_Type", 0.into()),
            (
                "progVertex",
                obj([
                    ("m_SubPrograms", V::Array(vec![])),
                    (
                        "m_PlayerSubPrograms",
                        V::Array(vec![V::Array(vec![record])]),
                    ),
                    (
                        "m_ParameterBlobIndices",
                        V::Array(vec![V::Array(vec![0u64.into()])]),
                    ),
                ]),
            ),
        ]);
        let sub = obj([("m_Passes", V::Array(vec![pass]))]);
        c.set(
            "m_ParsedForm",
            obj([
                ("m_Name", "UI/PlayerShader".into()),
                ("m_SubShaders", V::Array(vec![sub])),
            ]),
        );
        // Directory has 2 entries (stride 12):
        // [0] offset=28, size=28 -> 2021.2+ parameter reflection blob (not a ShaderSubProgram)
        // [1] offset=56, size=44 -> real ShaderSubProgram with GLSL payload
        let mut data: Vec<_> = [
            2u32, 28, 28, 0, 56, 44, 0, // parameter blob (7 u32s = 28 bytes)
            202012090, 1, 0, 0, 0, 0,
            0, // subprogram (version 202012090, kind 5, 1 kw "FOG", "GLSL")
            202012090, 5, 0, 0, 0, 0, 1, 3,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
        data.extend(b"FOG\0");
        data.extend(4u32.to_le_bytes());
        data.extend(b"GLSL");
        let compressed = lz4_flex::block::compress(&data);
        for (key, n) in [
            ("offsets", 0),
            ("compressedLengths", compressed.len()),
            ("decompressedLengths", data.len()),
        ] {
            c.set(key, V::Array(vec![V::Array(vec![V::UInt(n as u64)])]));
        }
        c.set("platforms", V::Array(vec![5.into()]));
        c.set("compressedBlob", compressed);
        let output = Shader::from_class(&c).unwrap().export_shaderlab().unwrap();
        assert!(output.contains("ShaderProgram gles (1 subprograms)"));
        assert!(output.contains("ShaderSubProgram 1: version 202012090, GPU type 5"));
        assert!(output.contains("// GLSL"));
    }
}
