use super::{V, number, quote, tags, text};
use std::fmt::Write;
const CMP: &[&str] = &[
    "Off", "Never", "Less", "Equal", "LEqual", "Greater", "NotEqual", "GEqual", "Always",
];
const FACTOR: &[&str] = &[
    "Zero",
    "One",
    "DstColor",
    "SrcColor",
    "OneMinusDstColor",
    "SrcAlpha",
    "OneMinusSrcColor",
    "DstAlpha",
    "OneMinusDstAlpha",
    "SrcAlphaSaturate",
    "OneMinusSrcAlpha",
];
const OPS: &[&str] = &[
    "Add",
    "Sub",
    "RevSub",
    "Min",
    "Max",
    "LogicalClear",
    "LogicalSet",
    "LogicalCopy",
    "LogicalCopyInverted",
    "LogicalNoop",
    "LogicalInvert",
    "LogicalAnd",
    "LogicalNand",
    "LogicalOr",
    "LogicalNor",
    "LogicalXor",
    "LogicalEquiv",
    "LogicalAndReverse",
    "LogicalAndInverted",
    "LogicalOrReverse",
    "LogicalOrInverted",
    "Multiply",
    "Screen",
    "Overlay",
    "Darken",
    "Lighten",
    "ColorDodge",
    "ColorBurn",
    "HardLight",
    "SoftLight",
    "Difference",
    "Exclusion",
    "HSLHue",
    "HSLSaturation",
    "HSLColor",
    "HSLLuminosity",
];
const STENCIL: &[&str] = &[
    "Keep", "Zero", "Replace", "IncrSat", "DecrSat", "Invert", "IncrWrap", "DecrWrap",
];
fn value(v: &V, key: &str, labels: &[&str]) -> Option<String> {
    let field = v.get(key)?;
    if let Some(name) = field
        .get("name")
        .and_then(|name| name.as_str().or_else(|| name.get("name")?.as_str()))
        .filter(|name| !name.is_empty())
    {
        return Some(format!("[{name}]"));
    }
    let raw = field.get("val").unwrap_or(field);
    let n = raw
        .as_f64()
        .or_else(|| raw.as_bool().map(|b| u8::from(b) as f64))?;
    Some(if n >= 0. && n.fract() == 0. && n < labels.len() as f64 {
        labels[n as usize].into()
    } else {
        (n as f32).to_string()
    })
}
fn blend(out: &mut String, rt: &V, index: Option<usize>) {
    let target = index.map(|i| format!(" {i}")).unwrap_or_default();
    let pair = |suffix: &str| -> Option<String> {
        let src = value(rt, &format!("srcBlend{suffix}"), FACTOR)?;
        let dst = value(rt, &format!("destBlend{suffix}"), FACTOR)?;
        Some(format!("{src} {dst}"))
    };
    for (label, rgb, alpha) in [
        ("Blend", pair(""), pair("Alpha")),
        (
            "BlendOp",
            value(rt, "blendOp", OPS),
            value(rt, "blendOpAlpha", OPS),
        ),
    ] {
        if let Some(rgb) = rgb {
            write!(out, "      {label}{target} {rgb}").unwrap();
            if let Some(a) = alpha.filter(|a| a != &rgb) {
                write!(out, ", {a}").unwrap()
            }
            out.push('\n')
        }
    }
    if let Some(mask) = value(rt, "colMask", &[]).or_else(|| value(rt, "colorMask", &[])) {
        let mask = match mask.parse::<u32>() {
            Ok(n @ 1..=15) => "RGBA"
                .chars()
                .enumerate()
                .filter_map(|(i, ch)| (n & (8 >> i) != 0).then_some(ch))
                .collect(),
            _ => mask,
        };
        writeln!(out, "      ColorMask {mask}{target}").unwrap();
    }
}
pub(super) fn emit(out: &mut String, pass: &V) {
    let state = pass.get("m_State").unwrap_or(pass);
    let mut name = text(state, "m_Name");
    if name.is_empty() {
        name = text(pass, "m_Name")
    }
    if !name.is_empty() {
        writeln!(out, "      Name {}", quote(name)).unwrap()
    }
    tags(
        out,
        if state.get("m_Tags").is_some() {
            state
        } else {
            pass
        },
        "      ",
    );
    let lod = number(state, "m_LOD");
    if lod != 0 {
        writeln!(out, "      LOD {lod}").unwrap()
    }
    let separate = value(state, "rtSeparateBlend", &[]).as_deref() == Some("1");
    for i in 0..if separate { 8 } else { 1 } {
        let rt = state
            .get(&format!("rtBlend{i}"))
            .or_else(|| state.get(&format!("rtBlend[{i}]")))
            .or_else(|| state.get("rtBlend")?.as_array()?.get(i))
            .or_else(|| {
                if i == 0 {
                    state.get("rtBlend").or(Some(state))
                } else {
                    None
                }
            });
        if let Some(rt) = rt {
            blend(out, rt, separate.then_some(i));
        }
    }
    let toggle = &["Off", "On"][..];
    for (key, label, labels) in [
        ("culling", "Cull", &["Off", "Front", "Back"][..]),
        ("zTest", "ZTest", CMP),
        ("zWrite", "ZWrite", toggle),
        ("zClip", "ZClip", toggle),
        ("alphaToMask", "AlphaToMask", toggle),
        ("lighting", "Lighting", toggle),
        ("conservative", "Conservative", toggle),
    ] {
        if let Some(v) = value(state, key, labels) {
            writeln!(out, "      {label} {v}").unwrap()
        }
    }
    if state.get("offsetFactor").is_some() || state.get("offsetUnits").is_some() {
        let offset = |k| value(state, k, &[]).unwrap_or_else(|| "0".into());
        writeln!(
            out,
            "      Offset {}, {}",
            offset("offsetFactor"),
            offset("offsetUnits")
        )
        .unwrap()
    }
    let mut stencil = String::new();
    for (key, label) in [
        ("stencilRef", "Ref"),
        ("stencilReadMask", "ReadMask"),
        ("stencilWriteMask", "WriteMask"),
    ] {
        if let Some(v) = value(state, key, &[]) {
            writeln!(stencil, "        {label} {v}").unwrap()
        }
    }
    for face in ["", "Front", "Back"] {
        if let Some(op) = state.get(&format!("stencilOp{face}")) {
            for (key, label, table) in [
                ("comp", "Comp", CMP),
                ("pass", "Pass", STENCIL),
                ("fail", "Fail", STENCIL),
                ("zFail", "ZFail", STENCIL),
            ] {
                if let Some(v) = value(op, key, table) {
                    writeln!(stencil, "        {label}{face} {v}").unwrap()
                }
            }
        }
    }
    if !stencil.is_empty() {
        writeln!(out, "      Stencil {{\n{stencil}      }}").unwrap()
    }
    if let Some(id) = state.get("gpuProgramID").and_then(V::as_i64) {
        writeln!(out, "      // GpuProgramID {id}").unwrap()
    }
}
