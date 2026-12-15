//! Lexical names distinguish equal functions even when only one is selected.

use oxc_ast::ast::{
    ExportDefaultDeclarationKind, Expression, MethodDefinitionKind, ObjectProperty, PropertyKey,
    PropertyKind,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct OwnerPathId(usize);

#[derive(Clone, Default)]
pub struct OwnerPath(pub Vec<OwnerSegment>);

#[derive(Clone)]
pub enum OwnerSegment {
    Binding(Box<str>),
    Member {
        name: Box<str>,
        kind: MemberKind,
        is_static: bool,
    },
    Default,
}

#[derive(Clone, Copy)]
pub enum MemberKind {
    Method,
    Getter,
    Setter,
    Field,
}

impl From<MethodDefinitionKind> for MemberKind {
    fn from(kind: MethodDefinitionKind) -> Self {
        match kind {
            MethodDefinitionKind::Get => Self::Getter,
            MethodDefinitionKind::Set => Self::Setter,
            MethodDefinitionKind::Constructor | MethodDefinitionKind::Method => Self::Method,
        }
    }
}

impl MemberKind {
    pub fn property(property: &ObjectProperty<'_>) -> Self {
        match property.kind {
            PropertyKind::Get => Self::Getter,
            PropertyKind::Set => Self::Setter,
            PropertyKind::Init if property.method => Self::Method,
            PropertyKind::Init => Self::Field,
        }
    }
}

impl OwnerSegment {
    pub fn binding(name: Option<&str>, value: &Expression<'_>) -> Option<Self> {
        match value.get_inner_expression() {
            Expression::FunctionExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::ClassExpression(_)
            | Expression::ObjectExpression(_) => name.map(|name| Self::Binding(name.into())),
            _ => None,
        }
    }

    pub fn member(
        key: &PropertyKey<'_>,
        computed: bool,
        kind: MemberKind,
        is_static: bool,
    ) -> Option<Self> {
        if computed {
            return None;
        }
        let name = match key {
            PropertyKey::PrivateIdentifier(id) => format!("#{}", id.name).into_boxed_str(),
            _ => key.static_name()?.as_js_str().as_str()?.into(),
        };
        Some(Self::Member {
            name,
            kind,
            is_static,
        })
    }

    pub fn default_export(declaration: &ExportDefaultDeclarationKind<'_>) -> Option<Self> {
        let anonymous = match declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.id.is_none(),
            ExportDefaultDeclarationKind::ClassDeclaration(c) => c.id.is_none(),
            _ => match declaration.as_expression()?.get_inner_expression() {
                Expression::ArrowFunctionExpression(_) => true,
                Expression::FunctionExpression(f) => f.id.is_none(),
                Expression::ClassExpression(c) => c.id.is_none(),
                _ => false,
            },
        };
        anonymous.then_some(Self::Default)
    }
}

/// A site keeps only an index. Popping a scope leaves its path available
/// for ID assignment after collection, including externally added reverts.
pub struct Owners {
    paths: Vec<OwnerPath>,
    stack: Vec<OwnerPathId>,
}

impl Default for Owners {
    fn default() -> Self {
        Self {
            paths: vec![OwnerPath::default()],
            stack: Vec::new(),
        }
    }
}

impl Owners {
    pub fn path(&self, id: OwnerPathId) -> &OwnerPath {
        &self.paths[id.0]
    }

    pub fn current(&self) -> OwnerPathId {
        self.stack.last().copied().unwrap_or_default()
    }

    pub fn push(&mut self, segment: Option<OwnerSegment>) {
        let mut id = self.current();
        if let Some(segment) = segment {
            let mut path = self.path(id).clone();
            path.0.push(segment);
            id = OwnerPathId(self.paths.len());
            self.paths.push(path);
        }
        self.stack.push(id);
    }

    pub fn pop(&mut self) {
        self.stack.pop();
    }
}
