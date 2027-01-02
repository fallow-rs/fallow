//! Slot outlets of a Vue template, and the slots that each component tag
//! fills.

use super::component_contracts::{is_native_html_or_svg_tag, is_vue_builtin_component};
use super::shared::{ParsedAttr, ParsedTag};
use fallow_types::extract::{
    ComponentContractFacts, ComponentInvocation, ComponentReference, ComponentSlotFacts,
    ComponentSlotOutlet,
};
use oxc_syntax::xml_entities::XML_ENTITIES;
use std::borrow::Cow;

/// HTML elements without a closing tag.
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// One open tag.
struct OpenTag {
    name: String,
    /// End byte of the opening tag.
    content_start: usize,
    /// Index of the component invocation of this tag.
    invocation: Option<usize>,
    /// Index of the outlet of this tag.
    outlet: Option<usize>,
    /// The tag has `v-pre`, so Vue does not compile its content.
    pre: bool,
    role: TagRole,
    /// The tag can give the fallthrough attributes of the component to its
    /// only child.
    forwards_root: bool,
    /// Direct child elements, without the `v-else` branches.
    children: usize,
    /// The length of `SlotScan::root_invocations` at the opening tag.
    roots_before: usize,
}

/// What a tag does with the tags in its content.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TagRole {
    /// A native element renders its content as it is.
    Element,
    /// Vue gives the content to the enclosing tag: `<template>`, `<slot>` and
    /// the built-in components.
    Transparent,
    /// A component receives the content as a slot.
    Component,
}

impl TagRole {
    fn of(tag: &ParsedTag) -> Self {
        let name = tag.name.as_str();
        if matches!(name, "template" | "slot" | "ClientOnly" | "client-only")
            || is_vue_builtin_component(name)
        {
            Self::Transparent
        } else if is_native_html_or_svg_tag(name)
            && !tag
                .attrs
                .iter()
                .any(|attr| binds(&attr.name, "is") || attr.name == "is")
        {
            Self::Element
        } else {
            Self::Component
        }
    }
}

/// The slot that an attribute fills.
enum SlotTarget<'a> {
    Named(Cow<'a, str>),
    /// A name that only the runtime knows.
    Dynamic,
}

/// The open tags at the scan position, and the outlets before it.
#[derive(Default)]
pub(super) struct SlotScan {
    open: Vec<OpenTag>,
    outlets: Vec<ComponentSlotOutlet>,
    /// A tag has `v-pre` (its content is text) or `functional` (the slots of
    /// the parent pass through the render context).
    opaque: bool,
    /// Unconditional direct child elements of the root `<template>` block.
    root_elements: usize,
    /// Component invocations directly under the root `<template>` block, or
    /// the only child of a tag there that passes the attributes on.
    root_invocations: Vec<usize>,
    /// A component receives a `<slot>` tag as slot content.
    forwards_outlet: bool,
}

impl SlotScan {
    pub(super) fn is_outside_root_tags(&self) -> bool {
        self.open.is_empty()
    }

    /// Whether the scan position is in the content of a `v-pre` tag.
    pub(super) fn is_in_pre(&self) -> bool {
        self.open.iter().any(|open| open.pre)
    }

    /// Whether Vue renders the tag as it is, without a component.
    pub(super) fn is_text_tag(&self, tag: &ParsedTag) -> bool {
        has_pre(tag) || self.is_in_pre()
    }

    /// Record the opening tag from `start` to `end`.
    pub(super) fn open_tag(
        &mut self,
        tag: &ParsedTag,
        start: usize,
        end: usize,
        invocation: Option<usize>,
        facts: &mut ComponentContractFacts,
    ) {
        let parent = self.open.iter().rev().find_map(|open| open.invocation);
        let is_else_branch = tag
            .attrs
            .iter()
            .any(|attr| matches!(attr.name.as_str(), "v-else" | "v-else-if"));
        if !is_else_branch {
            if self.open.len() == 1 && self.open[0].name == "template" {
                self.root_elements += 1;
            }
            if let Some(open) = self.open.last_mut() {
                open.children += 1;
            }
        }
        self.record_position(tag, invocation, facts);
        for attr in &tag.attrs {
            // `v-slot` on a component tag fills a slot of that component. The
            // Vue 2 `slot` attribute always fills a slot of the parent.
            let (target, owner) = if let Some(target) = directive_target(attr) {
                (target, invocation.or(parent))
            } else if let Some(target) = legacy_attribute_target(attr) {
                (target, parent)
            } else {
                self.opaque |= matches!(attr.name.as_str(), "v-pre" | "functional");
                continue;
            };
            let Some(owner) = owner else { continue };
            match target {
                SlotTarget::Named(name) => fill(&mut facts.invocations[owner], &name),
                SlotTarget::Dynamic => facts.invocations[owner].filled_slots = None,
            }
        }
        let outlet = self.record_outlet(tag, start);
        if tag.self_closing || VOID_TAGS.contains(&tag.name.as_str()) {
            return;
        }
        self.open.push(OpenTag {
            name: tag.name.clone(),
            content_start: end,
            invocation,
            outlet,
            pre: has_pre(tag),
            role: TagRole::of(tag),
            forwards_root: forwards_root(&tag.name),
            children: 0,
            roots_before: self.root_invocations.len(),
        });
    }

    /// Record the tag when it is at the root of the template, or a direct slot
    /// child of a component.
    fn record_position(
        &mut self,
        tag: &ParsedTag,
        invocation: Option<usize>,
        facts: &mut ComponentContractFacts,
    ) {
        let parent = self
            .open
            .iter()
            .rev()
            .find(|open| open.role != TagRole::Transparent);
        match parent {
            None => {
                if let Some(index) = invocation
                    && let Some((root, wrappers)) = self.open.split_first()
                    && root.name == "template"
                    && wrappers.iter().all(|open| open.forwards_root)
                {
                    self.root_invocations.push(index);
                }
            }
            Some(host) if host.role == TagRole::Component => {
                self.forwards_outlet |= tag.name == "slot";
                if let Some(index) = invocation {
                    let reference = host.invocation.map_or(ComponentReference::Unknown, |host| {
                        facts.invocations[host].target.clone()
                    });
                    facts.invocations[index].slot_host = Some(reference);
                }
            }
            Some(_) => {}
        }
    }

    fn record_outlet(&mut self, tag: &ParsedTag, start: usize) -> Option<usize> {
        // A custom block such as `<docs>` can hold example markup, and an HTML
        // `<title>` holds text.
        if tag.name != "slot"
            || self.open.first()?.name != "template"
            || self.open.iter().any(|open| open.name == "title")
        {
            return None;
        }
        let raw_name = tag
            .attrs
            .iter()
            .find(|attr| attr.name == "name")?
            .value
            .as_deref()?;
        let dynamic = tag
            .attrs
            .iter()
            .any(|attr| binds(&attr.name, "name") || attr.name.contains('['));
        if dynamic || raw_name.is_empty() || raw_name.contains("{{") {
            return None;
        }
        let name = decode_html_char_refs(raw_name)?;
        if name.is_empty() || name == "default" {
            return None;
        }
        self.outlets.push(ComponentSlotOutlet {
            name: name.into_owned(),
            span_start: start as u32,
            has_fallback: false,
        });
        Some(self.outlets.len() - 1)
    }

    /// Record the closing tag at `start`. An open tag that has no closing tag
    /// of its own hides which component owns the content after it.
    pub(super) fn close_tag(
        &mut self,
        name: &str,
        start: usize,
        source: &str,
        facts: &mut ComponentContractFacts,
    ) {
        let Some(index) = self.open.iter().rposition(|open| open.name == name) else {
            hide_slots(&self.open, &mut facts.invocations);
            return;
        };
        hide_slots(&self.open[index + 1..], &mut facts.invocations);
        if let Some(outlet) = self.open[index].outlet {
            let content = &source[self.open[index].content_start..start];
            self.outlets[outlet].has_fallback = !content.trim().is_empty();
        }
        // Vue renders two or more children as a fragment, which gets no
        // attributes. The root `<template>` block counts its own children.
        if index > 0 && self.open[index].children > 1 {
            self.root_invocations
                .truncate(self.open[index].roots_before);
        }
        self.open.truncate(index);
    }

    /// The slot facts of the component. `offset` is the position of the
    /// scanned text in the original source.
    pub(super) fn finish(
        mut self,
        offset: u32,
        invocations: &mut [ComponentInvocation],
    ) -> ComponentSlotFacts {
        hide_slots(&self.open, invocations);
        if self.root_elements == 1 {
            for idx in self.root_invocations {
                invocations[idx].fallthrough_root = true;
            }
        }
        for outlet in &mut self.outlets {
            outlet.span_start += offset;
        }
        ComponentSlotFacts {
            outlets: self.outlets,
            forwarded: self.opaque,
            renders_in_place: !self.opaque && !self.forwards_outlet,
        }
    }
}

/// Whether the tag renders its only child as the root, so that the child gets
/// the fallthrough attributes. `<ClientOnly>` of Nuxt clones its child with
/// them. `<Teleport>`, `<Suspense>`, `<TransitionGroup>` and the fallback of a
/// `<slot>` do not pass them on.
fn forwards_root(name: &str) -> bool {
    matches!(
        name,
        "template"
            | "Transition"
            | "transition"
            | "KeepAlive"
            | "keep-alive"
            | "ClientOnly"
            | "client-only"
    )
}

fn has_pre(tag: &ParsedTag) -> bool {
    tag.attrs.iter().any(|attr| attr.name == "v-pre")
}

fn hide_slots(open: &[OpenTag], invocations: &mut [ComponentInvocation]) {
    for invocation in open.iter().filter_map(|open| open.invocation) {
        invocations[invocation].filled_slots = None;
    }
}

fn fill(invocation: &mut ComponentInvocation, name: &str) {
    if let Some(filled) = &mut invocation.filled_slots
        && let Err(position) = filled.binary_search_by(|slot| slot.as_str().cmp(name))
    {
        filled.insert(position, name.to_string());
    }
}

/// The slot of `v-slot`, `v-slot:name` or `#name`. Vue reads a dot as a part
/// of the name (`#item.actions`), not as a modifier.
fn directive_target(attr: &ParsedAttr) -> Option<SlotTarget<'_>> {
    let name = match attr.name.strip_prefix('#') {
        Some(name) => name,
        None => match attr.name.strip_prefix("v-slot")? {
            "" => "default",
            rest => rest.strip_prefix(':')?,
        },
    };
    Some(if name.contains('[') {
        SlotTarget::Dynamic
    } else {
        SlotTarget::Named(Cow::Borrowed(name))
    })
}

/// The slot of the Vue 2 `slot` attribute.
fn legacy_attribute_target(attr: &ParsedAttr) -> Option<SlotTarget<'_>> {
    if attr.name == "slot" {
        let name = attr.value.as_deref().unwrap_or("default");
        return Some(decode_html_char_refs(name).map_or(SlotTarget::Dynamic, SlotTarget::Named));
    }
    binds(&attr.name, "slot").then_some(SlotTarget::Dynamic)
}

/// Decode the HTML character references of an attribute value as Vue 3 does, so
/// that `<slot name="r&amp;d">` matches `#r&d`. `None` when a reference has no
/// known value: a guess could give a slot name that no caller can fill.
fn decode_html_char_refs(input: &str) -> Option<Cow<'_, str>> {
    if !input.contains('&') {
        return Some(Cow::Borrowed(input));
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((text, after)) = rest.split_once('&') {
        out.push_str(text);
        let (decoded, tail) = if let Some(number) = after.strip_prefix('#') {
            decode_numeric_reference(number)?
        } else {
            decode_named_reference(after)?
        };
        out.push(decoded.unwrap_or('&'));
        rest = if decoded.is_some() { tail } else { after };
    }
    out.push_str(rest);
    Some(Cow::Owned(out))
}

/// The character of a numeric reference and the text after it. The character
/// is `None` when the text is not a reference. `number` starts after `&#`.
fn decode_numeric_reference(number: &str) -> Option<(Option<char>, &str)> {
    let (digits, radix) = number
        .strip_prefix(['x', 'X'])
        .map_or((number, 10), |hex| (hex, 16));
    let end = digits
        .find(|ch: char| !ch.is_digit(radix))
        .unwrap_or(digits.len());
    let (digits, tail) = digits.split_at(end);
    if digits.is_empty() {
        return Some((None, tail));
    }
    let decoded = match u32::from_str_radix(digits, radix) {
        // HTML maps these codes to Windows-1252 characters.
        Ok(0x80..=0x9F) => return None,
        Ok(0) | Err(_) => char::REPLACEMENT_CHARACTER,
        Ok(code) => char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER),
    };
    Some((Some(decoded), tail.strip_prefix(';').unwrap_or(tail)))
}

/// The same as [`decode_numeric_reference`] for a named reference. `text`
/// starts after `&`.
fn decode_named_reference(text: &str) -> Option<(Option<char>, &str)> {
    let end = text
        .find(|ch: char| !ch.is_ascii_alphanumeric())
        .unwrap_or(text.len());
    let (name, tail) = text.split_at(end);
    if name.is_empty() {
        return Some((None, tail));
    }
    if let Some(tail) = tail.strip_prefix(';') {
        return named_character(name).map(|decoded| (Some(decoded), tail));
    }
    // HTML accepts only the Latin-1 names without a semicolon, and in an
    // attribute not before `=`.
    let decoded = named_character(name).filter(|decoded| {
        *decoded <= '\u{FF}'
            && !tail.starts_with('=')
            && (XML_ENTITIES.contains_key(name) || name.bytes().all(|b| b.is_ascii_uppercase()))
            && name != "apos"
    });
    Some((decoded, tail))
}

/// The HTML 4 names, and the HTML 5 names of the printable ASCII characters.
fn named_character(name: &str) -> Option<char> {
    Some(match name {
        // HTML 5 gives these two names other characters than HTML 4.
        "lang" => '\u{27E8}',
        "rang" => '\u{27E9}',
        "AMP" => '&',
        "LT" => '<',
        "GT" => '>',
        "QUOT" => '"',
        "COPY" => '\u{A9}',
        "REG" => '\u{AE}',
        "excl" => '!',
        "num" => '#',
        "dollar" => '$',
        "percnt" => '%',
        "lpar" => '(',
        "rpar" => ')',
        "ast" | "midast" => '*',
        "plus" => '+',
        "comma" => ',',
        "period" => '.',
        "sol" => '/',
        "colon" => ':',
        "semi" => ';',
        "equals" => '=',
        "quest" => '?',
        "commat" => '@',
        "lbrack" | "lsqb" => '[',
        "bsol" => '\\',
        "rbrack" | "rsqb" => ']',
        "Hat" => '^',
        "lowbar" | "UnderBar" => '_',
        "grave" | "DiacriticalGrave" => '`',
        "lbrace" | "lcub" => '{',
        "verbar" | "vert" | "VerticalLine" => '|',
        "rbrace" | "rcub" => '}',
        _ => return XML_ENTITIES.get(name).copied(),
    })
}

/// Whether the attribute binds `target` to an expression.
fn binds(attr: &str, target: &str) -> bool {
    attr.strip_prefix("v-bind:")
        .or_else(|| attr.strip_prefix(':'))
        .is_some_and(|name| name.split('.').next() == Some(target))
}
