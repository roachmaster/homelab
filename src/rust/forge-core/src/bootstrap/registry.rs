//! Pending and frozen typed factory-group registries.

use super::error::{RegistrationError, ValidationError};
use super::group::{GroupInfo, PreparedGroup};
use super::rejection::{FreezeRejected, Rejected};
use std::{collections::BTreeMap, fmt};

/// An owned pending registry. Each registration changes its tuple type; ordinary
/// Rust composition selects which registrars are invoked. No `Any` or global
/// business enum is needed for unrelated factory-group types.
///
/// ```
/// use forge_core::bootstrap::{PreparedGroup, Registry};
/// let registry = Registry::new()
///     .register(PreparedGroup::new("numbers", &["number"], &[], || 7).unwrap()).unwrap()
///     .register(PreparedGroup::new("text", &["text"], &["number"], || "ready").unwrap()).unwrap();
/// let (((), number_factory), text_factory) = registry.freeze().unwrap().into_factories();
/// assert_eq!(number_factory(), 7);
/// assert_eq!(text_factory(), "ready");
/// ```
///
/// Factories cannot be extracted from a pending registry:
/// ```compile_fail
/// use forge_core::bootstrap::Registry;
/// let pending = Registry::new();
/// pending.into_factories();
/// ```
pub struct Registry<G = ()> {
    groups: Vec<GroupInfo>,
    bindings: BTreeMap<String, usize>,
    factories: G,
}

impl Registry<()> {
    pub fn new() -> Self {
        Self {
            groups: Vec::new(),
            bindings: BTreeMap::new(),
            factories: (),
        }
    }
}

impl Default for Registry<()> {
    fn default() -> Self {
        Self::new()
    }
}

impl<G> Registry<G> {
    pub fn groups(&self) -> &[GroupInfo] {
        &self.groups
    }
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }
    pub fn binding_count(&self) -> usize {
        self.bindings.len()
    }
    pub fn contains_binding(&self, id: &str) -> bool {
        self.bindings.contains_key(id)
    }

    /// Check *all* claims before committing metadata or the typed group.
    /// Rejection owns the unchanged original registry and the rejected group.
    pub fn register<F>(
        mut self,
        group: PreparedGroup<F>,
    ) -> Result<Registry<(G, F)>, Rejected<G, F>> {
        let error = if self.groups.iter().any(|old| old.id() == group.info().id()) {
            Some(RegistrationError::DuplicateGroup(
                group.info().id().to_string(),
            ))
        } else {
            group.info().provides().iter().find_map(|binding| {
                self.bindings
                    .get(binding)
                    .map(|index| RegistrationError::BindingConflict {
                        binding: binding.clone(),
                        owner: self.groups[*index].id().to_string(),
                    })
            })
        };
        if let Some(reason) = error {
            return Err(Rejected::new(self, group, reason));
        }
        let (info, factories) = group.into_parts();
        let index = self.groups.len();
        for binding in info.provides() {
            self.bindings.insert(binding.clone(), index);
        }
        self.groups.push(info);
        Ok(Registry {
            groups: self.groups,
            bindings: self.bindings,
            factories: (self.factories, factories),
        })
    }

    /// Consume the pending plan only after its selected requirements and explicit
    /// order validate. No resources are created. An empty assembly is permitted.
    pub fn freeze(self) -> Result<Frozen<G>, FreezeRejected<G>> {
        if let Some(reason) = self.validation_error() {
            return Err(FreezeRejected::new(self, reason));
        }
        Ok(Frozen {
            groups: self.groups,
            factories: self.factories,
        })
    }

    fn validation_error(&self) -> Option<ValidationError> {
        for (index, group) in self.groups.iter().enumerate() {
            for binding in group.requires() {
                match self.bindings.get(binding) {
                    None => {
                        return Some(ValidationError::MissingRequirement {
                            group: group.id().to_string(),
                            binding: binding.clone(),
                        })
                    }
                    Some(owner) if *owner == index => {
                        return Some(ValidationError::SelfDependency {
                            group: group.id().to_string(),
                            binding: binding.clone(),
                        })
                    }
                    Some(owner) if *owner > index => {
                        return Some(ValidationError::DependencyOrder {
                            group: group.id().to_string(),
                            binding: binding.clone(),
                            provider: self.groups[*owner].id().to_string(),
                        })
                    }
                    Some(_) => {}
                }
            }
        }
        None
    }
}

impl<G> fmt::Debug for Registry<G> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registry")
            .field("groups", &self.groups)
            .finish_non_exhaustive()
    }
}

/// Successful metadata/order validation, not a running application. Assembly is
/// explicit typed code after extracting the groups; it must preserve the declared
/// order and publish nothing on failure. Constructor types enforce actual types;
/// metadata cannot prove arbitrary recipe code follows its declarations.
///
/// A frozen plan has no registration method:
/// ```compile_fail
/// use forge_core::bootstrap::{PreparedGroup, Registry};
/// let frozen = Registry::new().freeze().unwrap();
/// frozen.register(PreparedGroup::new("new", &["new"], &[], ()).unwrap());
/// ```
///
/// Freeze consumes the pending builder:
/// ```compile_fail
/// use forge_core::bootstrap::Registry;
/// let registry = Registry::new();
/// let frozen = registry.freeze().unwrap();
/// let _ = registry.group_count();
/// ```
pub struct Frozen<G> {
    groups: Vec<GroupInfo>,
    factories: G,
}

impl<G> Frozen<G> {
    pub fn groups(&self) -> &[GroupInfo] {
        &self.groups
    }
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }
    pub fn binding_count(&self) -> usize {
        self.groups.iter().map(|g| g.provides().len()).sum()
    }
    pub fn into_factories(self) -> G {
        self.factories
    }
}

impl<G> fmt::Debug for Frozen<G> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frozen")
            .field("groups", &self.groups)
            .finish_non_exhaustive()
    }
}
