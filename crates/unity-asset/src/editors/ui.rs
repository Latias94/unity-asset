//! UGUI/TMP lookup uses native class IDs and distinctive
//! serialized fields. Shared Selectable fields never identify a component.
use super::*;
use crate::{EditSession, UnityClass};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiKind {
    Canvas,
    CanvasScaler,
    CanvasGroup,
    Image,
    RawImage,
    Text,
    TmpText,
    Button,
    Toggle,
    ToggleGroup,
    Slider,
    Dropdown,
    InputField,
    TmpInputField,
    ScrollRect,
    Scrollbar,
    LayoutGroup,
    ContentSizeFitter,
    LayoutElement,
}
impl UiKind {
    pub fn matches(self, c: &UnityClass) -> bool {
        use UiKind::*;
        let any = |keys: &[&str]| keys.iter().any(|k| c.has_property(k));
        let all = |keys: &[&str]| keys.iter().all(|k| c.has_property(k));
        let slider = any(&["m_MinValue", "m_MaxValue", "m_FillRect"])
            || all(&["m_HandleRect", "m_WholeNumbers"]);
        let dropdown = any(&["m_Options", "m_Template", "m_CaptionText"]);
        let tmp = any(&["m_TextViewport", "m_LineTypeTMP", "m_GlobalPointSize"]);
        match self {
            Canvas => c.class_id.0 == 223 || c.class_name == "Canvas",
            CanvasGroup => c.class_id.0 == 225 || c.class_name == "CanvasGroup",
            CanvasScaler => any(&["m_UiScaleMode", "m_ReferenceResolution"]),
            Image => {
                any(&["m_Sprite", "m_FillMethod"]) && !any(&["m_Texture"]) && c.class_id.0 == 114
            }
            RawImage => any(&["m_UVRect", "m_Texture"]) && c.class_id.0 == 114,
            Text => {
                any(&["m_Text", "m_FontData"])
                    && !any(&[
                        "m_TextComponent",
                        "m_Placeholder",
                        "m_ContentType",
                        "m_text",
                    ])
            }
            TmpText => {
                any(&["m_text", "m_fontAsset"]) && !any(&["m_TextComponent", "m_TextViewport"])
            }
            Button => c.has_property("m_OnClick"),
            Toggle => any(&["m_IsOn", "m_ToggleTransition", "toggleTransition"]),
            ToggleGroup => c.has_property("m_AllowSwitchOff"),
            Slider => slider && !dropdown,
            Dropdown => dropdown && !slider,
            InputField => any(&["m_TextComponent", "m_ContentType"]) && !tmp,
            TmpInputField => tmp && any(&["m_TextComponent", "m_ContentType"]),
            ScrollRect => {
                c.has_property("m_Content")
                    && any(&["m_Viewport", "m_MovementType", "m_Horizontal", "m_Vertical"])
            }
            Scrollbar => {
                c.has_property("m_HandleRect")
                    && any(&["m_Size", "m_NumberOfSteps"])
                    && !slider
                    && !dropdown
            }
            LayoutGroup => {
                c.has_property("m_Padding") && any(&["m_ChildAlignment", "m_Spacing", "m_CellSize"])
            }
            ContentSizeFitter => any(&["m_HorizontalFit", "m_VerticalFit"]),
            LayoutElement => any(&[
                "m_PreferredWidth",
                "m_PreferredHeight",
                "m_IgnoreLayout",
                "m_FlexibleWidth",
            ]),
        }
    }
}
pub struct Ui;
impl Ui {
    pub fn component(view: &dyn ObjectView, go: ObjectId, kind: UiKind) -> Result<ObjectId> {
        let mut found = None;
        for id in components(view, go)? {
            if kind.matches(view.get_object(id)?) && found.replace(id).is_some() {
                return Err(Error::conflict(format!("multiple {kind:?} components")));
            }
        }
        found.ok_or_else(|| Error::not_found(format!("{kind:?}")))
    }
    pub fn set(
        session: &mut EditSession<'_>,
        go: ObjectId,
        kind: UiKind,
        path: &str,
        value: impl Into<V>,
    ) -> Result<()> {
        Self::set_first(session, go, kind, &[path], value)
    }
    /// Choose the first existing spelling across Unity versions.
    pub fn set_first(
        session: &mut EditSession<'_>,
        go: ObjectId,
        kind: UiKind,
        paths: &[&str],
        value: impl Into<V>,
    ) -> Result<()> {
        let view = session.view();
        let id = Self::component(&view, go, kind)?;
        let c = view.get_object(id)?;
        let path = paths
            .iter()
            .find(|p| c.get_path(p).is_some())
            .ok_or_else(|| Error::not_found(paths.join(" or ")))?;
        // Unity serializes many YAML booleans as 0/1. Keep the existing representation.
        let value = match (c.get_path(path), value.into()) {
            (Some(V::Int(_) | V::UInt(_)), V::Bool(flag)) => V::Int(i64::from(flag)),
            (_, value) => value,
        };
        session.set_path(id, path, value)
    }
    pub fn insert(
        session: &mut EditSession<'_>,
        go: ObjectId,
        kind: UiKind,
        key: &str,
        value: impl Into<V>,
    ) -> Result<()> {
        let id = Self::component(&session.view(), go, kind)?;
        session.edit_object(id, |c| {
            if c.has_property(key) {
                return Err(Error::conflict(key));
            }
            c.set(key, value);
            Ok(())
        })
    }
    pub fn set_text(
        session: &mut EditSession<'_>,
        go: ObjectId,
        kind: UiKind,
        text: &str,
    ) -> Result<()> {
        Self::set_first(session, go, kind, &["m_text", "m_Text"], text)
    }
    pub fn set_slider_value(session: &mut EditSession<'_>, go: ObjectId, value: f32) -> Result<()> {
        Self::set(session, go, UiKind::Slider, "m_Value", value)
    }
    pub fn set_dropdown_value(
        session: &mut EditSession<'_>,
        go: ObjectId,
        value: i32,
    ) -> Result<()> {
        Self::set(session, go, UiKind::Dropdown, "m_Value", value)
    }
}

// Centralize the semantic field names here. A matching component alone never
// authorizes inserting a missing property or an alternate spelling.
macro_rules! setters {
    ($($method:ident, $kind:ident, $ty:ty, [$($key:literal),+];)+) => {
        impl Ui {
            $(pub fn $method(session: &mut EditSession<'_>, go: ObjectId, value: $ty) -> Result<()> {
                Self::set_first(session, go, UiKind::$kind, &[$($key),+], value)
            })+
        }
    };
}
setters! {
    set_sorting_order, Canvas, i32, ["m_SortingOrder"];
    set_scale_factor, CanvasScaler, f32, ["m_ScaleFactor"];
    set_alpha, CanvasGroup, f32, ["m_Alpha"];
    set_sprite, Image, V, ["m_Sprite"];
    set_texture, RawImage, V, ["m_Texture"];
    set_font_size, Text, i32, ["m_FontData.m_FontSize", "m_FontSize"];
    set_tmp_font_size, TmpText, f32, ["m_fontSize", "m_FontSize"];
    set_button_interactable, Button, bool, ["m_Interactable"];
    set_toggle, Toggle, bool, ["m_IsOn"];
    set_allow_switch_off, ToggleGroup, bool, ["m_AllowSwitchOff"];
    set_character_limit, InputField, i32, ["m_CharacterLimit"];
    set_tmp_character_limit, TmpInputField, i32, ["m_CharacterLimit", "m_characterLimit"];
    set_scroll_sensitivity, ScrollRect, f32, ["m_ScrollSensitivity"];
    set_scrollbar_value, Scrollbar, f32, ["m_Value"];
    set_child_alignment, LayoutGroup, i32, ["m_ChildAlignment"];
    set_horizontal_fit, ContentSizeFitter, i32, ["m_HorizontalFit"];
    set_preferred_width, LayoutElement, f32, ["m_PreferredWidth"];
}
