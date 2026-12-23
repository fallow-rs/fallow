//! Export declarations and their optional metadata.

use super::{ExportName, MemberInfo, Span, VisibilityTag, serialize_span};

/// An export declaration.
#[derive(Debug, Clone)]
pub struct ExportInfo {
    /// The exported name.
    pub name: ExportName,
    /// Source span of the declaration.
    pub span: Span,
    /// Visibility tag from a JSDoc or TSDoc comment.
    pub visibility: VisibilityTag,
    flags: u8,
    extras: Option<Box<ExportInfoExtras>>,
}

#[derive(Debug, Clone, Default)]
struct ExportInfoExtras {
    local_name: Option<Box<str>>,
    expected_unused_reason: Option<Box<str>>,
    deprecated_reason: Option<Box<str>>,
    members: Box<[MemberInfo]>,
    super_class: Option<Box<str>>,
}

impl ExportInfo {
    const TYPE_ONLY: u8 = 1;
    const SIDE_EFFECT: u8 = 2;
    const DEPRECATED: u8 = 4;
    // A named declaration has a local binding, but a synthetic export can
    // have the same public name and no local binding.
    const SAME_LOCAL: u8 = 8;
    const COMPONENT_INSTANCE: u8 = 16;

    /// A declaration without a local binding, annotations or members.
    #[must_use]
    pub const fn new(name: ExportName, is_type_only: bool, span: Span) -> Self {
        Self {
            name,
            span,
            visibility: VisibilityTag::None,
            flags: if is_type_only { Self::TYPE_ONLY } else { 0 },
            extras: None,
        }
    }

    /// The declaration binds its own exported name locally.
    #[must_use]
    pub fn named(name: String, is_type_only: bool, span: Span) -> Self {
        let mut export = Self::new(ExportName::Named(name), is_type_only, span);
        export.flags |= Self::SAME_LOCAL;
        export
    }

    /// Record the local binding when the declaration has one.
    #[must_use]
    pub fn with_local_name(mut self, local: Option<String>) -> Self {
        self.flags &= !Self::SAME_LOCAL;
        if matches!((&self.name, &local), (ExportName::Named(name), Some(local)) if name == local) {
            self.flags |= Self::SAME_LOCAL;
            if let Some(extras) = &mut self.extras {
                extras.local_name = None;
            }
        } else if local.is_some() || self.extras.is_some() {
            self.extras.get_or_insert_default().local_name = local.map(String::into_boxed_str);
        }
        self
    }

    /// The local binding, including a named declaration that binds itself.
    #[must_use]
    pub fn local_name(&self) -> Option<&str> {
        if self.flags & Self::SAME_LOCAL != 0
            && let ExportName::Named(name) = &self.name
        {
            return Some(name);
        }
        self.extras.as_ref()?.local_name.as_deref()
    }

    /// Whether this declaration exports only a type.
    #[must_use]
    pub const fn is_type_only(&self) -> bool {
        self.flags & Self::TYPE_ONLY != 0
    }

    /// Set the namespace of an overload or merged declaration.
    pub const fn set_type_only(&mut self, value: bool) {
        self.flags = (self.flags & !Self::TYPE_ONLY) | value as u8;
    }

    /// Whether a side effect at module load registers the export.
    #[must_use]
    pub const fn is_side_effect_used(&self) -> bool {
        self.flags & Self::SIDE_EFFECT != 0
    }

    /// Record registration at module load.
    pub const fn mark_side_effect_used(&mut self) {
        self.flags |= Self::SIDE_EFFECT;
    }

    /// Whether the export is a prop or an accessor of a component instance.
    /// Svelte gives this meaning to a value that the instance script exports,
    /// so no module can import it.
    #[must_use]
    pub const fn is_component_instance(&self) -> bool {
        self.flags & Self::COMPONENT_INSTANCE != 0
    }

    /// Record an export that belongs to the component instance.
    pub const fn mark_component_instance(&mut self) {
        self.flags |= Self::COMPONENT_INSTANCE;
    }

    /// Whether the leading JSDoc carries a deprecated tag, with or without a message.
    #[must_use]
    pub const fn deprecated(&self) -> bool {
        self.flags & Self::DEPRECATED != 0
    }

    /// Record a deprecated tag and its optional message.
    pub fn mark_deprecated(&mut self, reason: Option<Box<str>>) {
        self.flags |= Self::DEPRECATED;
        if reason.is_some() || self.extras.is_some() {
            self.extras.get_or_insert_default().deprecated_reason = reason;
        }
    }

    /// The message on a deprecated tag.
    #[must_use]
    pub fn deprecated_reason(&self) -> Option<&str> {
        self.extras.as_ref()?.deprecated_reason.as_deref()
    }

    /// The explanation on an expected-unused tag.
    #[must_use]
    pub fn expected_unused_reason(&self) -> Option<&str> {
        self.extras.as_ref()?.expected_unused_reason.as_deref()
    }

    /// Record the explanation on an expected-unused tag.
    pub fn set_expected_unused_reason(&mut self, reason: String) {
        self.extras.get_or_insert_default().expected_unused_reason = Some(reason.into_boxed_str());
    }

    /// Class, enum or namespace members.
    #[must_use]
    pub fn members(&self) -> &[MemberInfo] {
        self.extras.as_ref().map_or(&[], |e| &e.members)
    }

    /// Mutable members for span remapping.
    pub fn members_mut(&mut self) -> &mut [MemberInfo] {
        self.extras.as_mut().map_or(&mut [], |e| &mut e.members)
    }

    /// Attach class, enum or namespace members.
    pub fn set_members(&mut self, members: Vec<MemberInfo>) {
        if !members.is_empty() || self.extras.is_some() {
            self.extras.get_or_insert_default().members = members.into_boxed_slice();
        }
    }

    /// The local name of the parent class.
    #[must_use]
    pub fn super_class(&self) -> Option<&str> {
        self.extras.as_ref()?.super_class.as_deref()
    }

    /// Attach the name from an extends clause.
    pub fn set_super_class(&mut self, name: String) {
        self.extras.get_or_insert_default().super_class = Some(name.into_boxed_str());
    }
}

impl serde::Serialize for ExportInfo {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Keep the field order and omission rules independent of the memory layout.
        #[derive(serde::Serialize)]
        #[serde(rename = "ExportInfo")]
        struct Fields<'a> {
            name: &'a ExportName,
            local_name: Option<&'a str>,
            is_type_only: bool,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            is_side_effect_used: bool,
            #[serde(skip_serializing_if = "VisibilityTag::is_none")]
            visibility: VisibilityTag,
            #[serde(skip_serializing_if = "Option::is_none")]
            expected_unused_reason: Option<&'a str>,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            deprecated: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            deprecated_reason: Option<&'a str>,
            #[serde(serialize_with = "serialize_span")]
            span: Span,
            #[serde(skip_serializing_if = "<[MemberInfo]>::is_empty")]
            members: &'a [MemberInfo],
            #[serde(skip_serializing_if = "Option::is_none")]
            super_class: Option<&'a str>,
        }
        Fields {
            name: &self.name,
            local_name: self.local_name(),
            is_type_only: self.is_type_only(),
            is_side_effect_used: self.is_side_effect_used(),
            visibility: self.visibility,
            expected_unused_reason: self.expected_unused_reason(),
            deprecated: self.deprecated(),
            deprecated_reason: self.deprecated_reason(),
            span: self.span,
            members: self.members(),
            super_class: self.super_class(),
        }
        .serialize(serializer)
    }
}
