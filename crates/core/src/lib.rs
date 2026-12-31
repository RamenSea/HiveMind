//! Shared domain types and invariants for HiveMind.
#![forbid(unsafe_code)]

/// A resource name used for advisory coordination within a namespace.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResourceKey {
    namespace: String,
    name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidResourceKey {
    EmptyNamespace,
    EmptyName,
}

impl ResourceKey {
    pub fn new(
        namespace: impl Into<String>,
        name: impl Into<String>,
    ) -> Result<Self, InvalidResourceKey> {
        let namespace = namespace.into();
        let name = name.into();

        if namespace.trim().is_empty() {
            return Err(InvalidResourceKey::EmptyNamespace);
        }
        if name.trim().is_empty() {
            return Err(InvalidResourceKey::EmptyName);
        }

        Ok(Self { namespace, name })
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resources_are_scoped_by_namespace() {
        let first = ResourceKey::new("project-a", "emulator").unwrap();
        let second = ResourceKey::new("project-b", "emulator").unwrap();
        assert_ne!(first, second);
        assert_eq!(first.namespace(), "project-a");
        assert_eq!(first.name(), "emulator");
    }

    #[test]
    fn rejects_blank_components() {
        assert_eq!(
            ResourceKey::new(" ", "emulator"),
            Err(InvalidResourceKey::EmptyNamespace)
        );
        assert_eq!(
            ResourceKey::new("project", ""),
            Err(InvalidResourceKey::EmptyName)
        );
    }
}
