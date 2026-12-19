use super::*;
views!(GameObjectRef, GameObjectMut, "GameObject");
views!(TransformRef, TransformMut, "Transform");
views!(RectTransformRef, RectTransformMut, "RectTransform");
views!(MeshFilterRef, MeshFilterMut, "MeshFilter");
views!(MeshRendererRef, MeshRendererMut, "MeshRenderer");
views!(SpriteRendererRef, SpriteRendererMut, "SpriteRenderer");
views!(VideoPlayerRef, VideoPlayerMut, "VideoPlayer");
impl GameObjectRef<'_> {
    pub fn components(&self) -> Option<&[V]> {
        self.get("m_Component")?.as_array()
    }
    pub fn active(&self) -> Option<bool> {
        let v = self.get("m_IsActive")?;
        v.as_bool().or_else(|| Some(v.as_i64()? != 0))
    }
}
impl GameObjectMut<'_> {
    pub fn set_active(&mut self, value: bool) -> Result<()> {
        if matches!(self.get("m_IsActive"), Some(V::Bool(_))) {
            self.set("m_IsActive", value)
        } else {
            self.set("m_IsActive", i32::from(value))
        }
    }
}
macro_rules! transform {
    ($r:ident,$m:ident) => {
        vector_field!(
            $r,
            $m,
            local_position,
            set_local_position,
            "m_LocalPosition",
            Vec3
        );
        vector_field!($r, $m, local_scale, set_local_scale, "m_LocalScale", Vec3);
        vector_field!(
            $r,
            $m,
            local_rotation,
            set_local_rotation,
            "m_LocalRotation",
            Quaternion
        );
        field!($r, $m, father, set_father, "m_Father");
        field!($r, $m, children, set_children, "m_Children");
    };
}
transform!(TransformRef, TransformMut);
transform!(RectTransformRef, RectTransformMut);
vector_field!(
    RectTransformRef,
    RectTransformMut,
    anchored_position,
    set_anchored_position,
    "m_AnchoredPosition",
    Vec2
);
vector_field!(
    RectTransformRef,
    RectTransformMut,
    size_delta,
    set_size_delta,
    "m_SizeDelta",
    Vec2
);
vector_field!(
    RectTransformRef,
    RectTransformMut,
    anchor_min,
    set_anchor_min,
    "m_AnchorMin",
    Vec2
);
vector_field!(
    RectTransformRef,
    RectTransformMut,
    anchor_max,
    set_anchor_max,
    "m_AnchorMax",
    Vec2
);
vector_field!(
    RectTransformRef,
    RectTransformMut,
    offset_min,
    set_offset_min,
    "m_OffsetMin",
    Vec2
);
vector_field!(
    RectTransformRef,
    RectTransformMut,
    offset_max,
    set_offset_max,
    "m_OffsetMax",
    Vec2
);
vector_field!(
    RectTransformRef,
    RectTransformMut,
    pivot,
    set_pivot,
    "m_Pivot",
    Vec2
);
field!(MeshFilterRef, MeshFilterMut, mesh, set_mesh, "m_Mesh");
field!(
    MeshRendererRef,
    MeshRendererMut,
    materials,
    set_materials,
    "m_Materials"
);
field!(
    SpriteRendererRef,
    SpriteRendererMut,
    sprite,
    set_sprite,
    "m_Sprite"
);
vector_field!(
    SpriteRendererRef,
    SpriteRendererMut,
    color,
    set_color,
    "m_Color",
    Color
);
field!(
    VideoPlayerRef,
    VideoPlayerMut,
    clip,
    set_clip,
    "m_VideoClip"
);
field!(VideoPlayerRef, VideoPlayerMut, url, set_url, "m_Url");
