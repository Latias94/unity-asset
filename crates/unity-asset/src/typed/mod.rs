//! Borrowed projections. A setter only touches a field already present in the class.
use crate::{Error, Result, UnityClass, UnityValue as V};
pub trait UnityView {
    fn class(&self) -> &UnityClass;
    fn name(&self) -> Option<&str> {
        self.class().name()
    }
    fn get(&self, path: &str) -> Option<&V> {
        self.class().get_path(path)
    }
}
pub trait UnityViewMut: UnityView {
    fn class_mut(&mut self) -> &mut UnityClass;
    fn set(&mut self, path: &str, value: impl Into<V>) -> Result<()> {
        *self
            .class_mut()
            .get_path_mut(path)
            .ok_or_else(|| Error::not_found(path))? = value.into();
        Ok(())
    }
    fn set_name(&mut self, name: &str) -> Result<()> {
        self.set("m_Name", name)
    }
}
macro_rules! vector {
    ($name:ident, $($key:ident),+) => {
        #[derive(Default, Clone, Copy, Debug, PartialEq)]
        pub struct $name { $(pub $key: f32),+ }
        impl $name {
            pub fn from_value(value: &V) -> Option<Self> {
                Some(Self { $($key: value.get(stringify!($key))?.as_f64()? as f32),+ })
            }
            pub fn update(self, value: &mut V) -> Result<()> {
                $(if value.get(stringify!($key)).is_none() {
                    return Err(Error::not_found(stringify!($key)));
                })+
                $(*value.get_mut(stringify!($key)).unwrap() = self.$key.into();)+
                Ok(())
            }
        }
        impl From<$name> for V {
            fn from(v: $name) -> V {
                V::object(indexmap::indexmap! { $(stringify!($key).into() => v.$key.into()),+ })
            }
        }
    };
}
vector!(Vec2, x, y);
vector!(Vec3, x, y, z);
vector!(Vec4, x, y, z, w);
vector!(Color, r, g, b, a);
pub type Quaternion = Vec4;
pub trait FromClass<'a>: UnityView + Sized {
    fn from_class(class: &'a UnityClass) -> Result<Self>;
}
pub trait MutableView: UnityViewMut {
    type Borrowed<'a>: UnityViewMut;
    fn borrow_mut(class: &mut UnityClass) -> Result<Self::Borrowed<'_>>;
}
pub struct TypedPPtr<T>(crate::PPtr, std::marker::PhantomData<fn() -> T>);
impl<T> TypedPPtr<T> {
    pub fn from_pptr(pointer: crate::PPtr) -> Self {
        Self(pointer, std::marker::PhantomData)
    }
    pub fn pptr(&self) -> crate::PPtr {
        self.0
    }
    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }
    pub fn resolve<'a>(
        &self,
        view: &'a impl crate::ObjectView,
        context: crate::ObjectId,
    ) -> Result<Option<crate::ObjectId>>
    where
        T: FromClass<'a>,
    {
        let target = self.resolve_untyped(view, context)?;
        if let Some(id) = target {
            view.get_typed::<T>(id)?;
        }
        Ok(target)
    }
    pub fn resolve_untyped(
        &self,
        view: &impl crate::ObjectView,
        context: crate::ObjectId,
    ) -> Result<Option<crate::ObjectId>> {
        view.resolve_pptr(context, self.0)
    }
}
#[cfg(feature = "generated-classes")]
pub(crate) fn set_field(class: &mut UnityClass, key: &str, value: V) -> Result<()> {
    *class.get_mut(key).ok_or_else(|| Error::not_found(key))? = value;
    Ok(())
}
macro_rules! views {
    ($r:ident,$m:ident,$name:literal) => {
        #[derive(Clone, Copy)]
        pub struct $r<'a>(&'a UnityClass);
        pub struct $m<'a>(&'a mut UnityClass);
        impl<'a> $r<'a> {
            pub fn new(c: &'a UnityClass) -> Result<Self> {
                if c.class_name != $name && c.class_id.name() != Some($name) {
                    return Err(crate::Error::invalid_data(concat!("expected ", $name)));
                }
                Ok(Self(c))
            }
        }
        impl<'a> $m<'a> {
            pub fn new(c: &'a mut UnityClass) -> Result<Self> {
                $r::new(c)?;
                Ok(Self(c))
            }
            pub fn as_ref(&self) -> $r<'_> {
                $r(self.0)
            }
        }
        impl<'a> FromClass<'a> for $r<'a> {
            fn from_class(class: &'a UnityClass) -> Result<Self> {
                Self::new(class)
            }
        }
        impl MutableView for $m<'_> {
            type Borrowed<'a> = $m<'a>;
            fn borrow_mut(class: &mut UnityClass) -> Result<Self::Borrowed<'_>> {
                $m::new(class)
            }
        }
        impl UnityView for $r<'_> {
            fn class(&self) -> &UnityClass {
                self.0
            }
        }
        impl UnityView for $m<'_> {
            fn class(&self) -> &UnityClass {
                self.0
            }
        }
        impl UnityViewMut for $m<'_> {
            fn class_mut(&mut self) -> &mut UnityClass {
                self.0
            }
        }
    };
}
macro_rules! field {
    ($r:ident,$m:ident,$get:ident,$set:ident,$field:literal) => {
        impl $r<'_> {
            pub fn $get(&self) -> Option<&V> {
                self.get($field)
            }
        }
        impl $m<'_> {
            pub fn $set(&mut self, v: impl Into<V>) -> Result<()> {
                self.set($field, v)
            }
        }
    };
}
macro_rules! vector_field {
    ($r:ident,$m:ident,$get:ident,$set:ident,$field:literal,$ty:ty) => {
        impl $r<'_> {
            pub fn $get(&self) -> Option<$ty> {
                <$ty>::from_value(self.get($field)?)
            }
        }
        impl $m<'_> {
            pub fn $set(&mut self, v: $ty) -> Result<()> {
                v.update(
                    self.0
                        .get_path_mut($field)
                        .ok_or_else(|| Error::not_found($field))?,
                )
            }
        }
    };
}
pub mod assets;
pub mod components;
pub use assets::*;
pub use components::*;
