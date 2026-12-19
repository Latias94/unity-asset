use super::*;
use crate::UnityClass;
#[derive(Clone, Debug)]
pub struct PersistentCall {
    pub target: YamlRef,
    pub assembly_type: String,
    pub method: String,
    pub mode: i32,
    pub call_state: i32,
    pub arguments: V,
}
impl PersistentCall {
    pub fn new(target: YamlRef, method: impl Into<String>) -> Self {
        Self {
            target,
            assembly_type: String::new(),
            method: method.into(),
            mode: 1,
            call_state: 2,
            arguments: V::object(indexmap::indexmap! {
                "m_ObjectArgument".into() => YamlRef::NULL.to_unity_value(),
                "m_ObjectArgumentAssemblyTypeName".into() => "UnityEngine.Object, UnityEngine".into(),
                "m_IntArgument".into() => 0.into(),
                "m_FloatArgument".into() => 0.0.into(),
                "m_StringArgument".into() => "".into(),
                "m_BoolArgument".into() => 0.into(),
            }),
        }
    }
    pub fn into_value(self) -> V {
        V::object(indexmap::indexmap! {
            "m_Target".into() => self.target.to_unity_value(),
            "m_TargetAssemblyTypeName".into() => self.assembly_type.into(),
            "m_MethodName".into() => self.method.into(),
            "m_Mode".into() => self.mode.into(),
            "m_Arguments".into() => self.arguments,
            "m_CallState".into() => self.call_state.into(),
        })
    }
}
pub struct UnityEvent<'a>(&'a mut Vec<V>);
impl<'a> UnityEvent<'a> {
    pub fn new(class: &'a mut UnityClass, path: &str) -> Result<Self> {
        let key = format!("{path}.m_PersistentCalls.m_Calls");
        class
            .get_path_mut(&key)
            .and_then(V::as_array_mut)
            .map(Self)
            .ok_or_else(|| Error::not_found(key))
    }
    pub fn calls(&self) -> &[V] {
        self.0
    }
    pub fn push(&mut self, call: PersistentCall) {
        self.0.push(call.into_value())
    }
    pub fn remove(&mut self, index: usize) -> Result<V> {
        if index >= self.0.len() {
            return Err(Error::not_found("persistent call"));
        }
        Ok(self.0.remove(index))
    }
    pub fn set_method(&mut self, index: usize, name: &str) -> Result<()> {
        *self
            .0
            .get_mut(index)
            .and_then(|v| v.get_mut("m_MethodName"))
            .ok_or_else(|| Error::not_found("m_MethodName"))? = name.into();
        Ok(())
    }
}
