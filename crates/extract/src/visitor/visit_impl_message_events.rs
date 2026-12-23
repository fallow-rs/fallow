//! The registrations and the types of a message event.
//!
//! A listener can give its event any name, so the registration or the type
//! shows which value is a message event.

use memchr::memmem;
use oxc_ast::ast::*;

use super::super::super::{
    MESSAGE_EVENT_SOURCE, member_name, read_member, read_name, read_property,
    static_string_literal_value,
};
use super::super::type_reference_last_name;
use super::super::visit_source_reads::{MESSAGE_DATA_PROPERTY, SourceProperty};
use super::{NamedEventListener, SourceFlow};

const MESSAGE_EVENT_NAME: &str = "message";

/// The types of a message event: the DOM type, also as `WebSocket.MessageEvent`,
/// and the service worker type.
pub(super) const MESSAGE_EVENT_TYPES: [&str; 2] = ["MessageEvent", "ExtendableMessageEvent"];

/// The payload of a message event.
pub(super) const MESSAGE_DATA: SourceProperty = SourceProperty {
    name: MESSAGE_DATA_PROPERTY,
    source: MESSAGE_EVENT_SOURCE,
};

/// Whether `source` can hold a message event. The cheap test comes first,
/// because the pass builds a symbol table.
pub(super) fn can_hold_message_event(source: &str) -> bool {
    let text = source.as_bytes();
    if memmem::find(text, MESSAGE_DATA_PROPERTY.as_bytes()).is_none() {
        return false;
    }
    memmem::find(text, b"EventSource").is_some()
        || memmem::find_iter(text, b"essage").any(|index| {
            let Some((b'm' | b'M', before)) = text[..index].split_last() else {
                return false;
            };
            let after = &source[index + "essage".len()..];
            matches!(before.last(), Some(b'"' | b'\'' | b'`'))
                || before.ends_with(b"on")
                || ["Event", "Handler", "Listener"]
                    .iter()
                    .any(|suffix| after.starts_with(suffix))
        })
}

/// Whether a function with this name gets a message event. `onmessage` is the
/// DOM handler property. `onMessage` is the handler option of socket libraries
/// and the event object of browser extensions.
pub(super) fn is_handler_name(name: &str) -> bool {
    matches!(name, "onmessage" | "onMessage" | "onMessageExternal")
}

/// Whether a call of `name` registers its arguments as message listeners. A
/// project often wraps the registration: `useMessageHandler(ref, listener)`.
fn registers_message_handler(name: &str) -> bool {
    is_handler_name(name) || name.ends_with("MessageHandler") || name.ends_with("MessageListener")
}

/// Whether a call of `name` registers a listener for the event that an argument
/// names: `addEventListener`, `on`, `once`, `useEventListener`.
fn registers_named_event(name: &str) -> bool {
    [
        "on",
        "add",
        "use",
        "listen",
        "subscribe",
        "register",
        "bind",
        "attach",
        "prepend",
        "handle",
        "watch",
        "observe",
    ]
    .iter()
    .any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_lowercase()))
    }) || name == "once"
}

/// Whether `expr` is the string `"message"`.
pub(super) fn is_event_name(expr: &Expression<'_>) -> bool {
    static_string_literal_value(expr).is_some_and(|name| name == MESSAGE_EVENT_NAME)
}

pub(super) fn is_event_source_type(ty: &TSType<'_>) -> bool {
    match ty {
        TSType::TSUnionType(union) => union.types.iter().any(is_event_source_type),
        ty => type_reference_last_name(ty) == Some("EventSource"),
    }
}

impl SourceFlow<'_> {
    /// Whether `expr` asserts the type of a message event: `event as MessageEvent`.
    pub(super) fn asserts_event(&self, expr: &Expression<'_>) -> bool {
        let mut expr = expr;
        loop {
            let (inner, ty) = match expr {
                Expression::ParenthesizedExpression(inner) => (&inner.expression, None),
                Expression::TSNonNullExpression(inner) => (&inner.expression, None),
                Expression::TSSatisfiesExpression(inner) => {
                    (&inner.expression, Some(&inner.type_annotation))
                }
                Expression::TSAsExpression(inner) => {
                    (&inner.expression, Some(&inner.type_annotation))
                }
                Expression::TSTypeAssertion(inner) => {
                    (&inner.expression, Some(&inner.type_annotation))
                }
                _ => return false,
            };
            if ty.is_some_and(|ty| self.is_message_event_type(ty)) {
                return true;
            }
            expr = inner;
        }
    }

    /// Record the listeners that a call registers.
    pub(super) fn record_message_registration(&mut self, call: &CallExpression<'_>) {
        let callee = match read_member(&call.callee) {
            Some(member) => member_name(member),
            None => read_name(&call.callee).map(|name| name.name.as_str().into()),
        };
        let Some(callee) = callee else {
            return;
        };
        // `client.onMessage(listener)`.
        if registers_message_handler(&callee) {
            for index in 0..call.arguments.len() {
                let listeners = self.argument_values(call, index);
                self.receive(&listeners, MESSAGE_DATA);
            }
        }
        if registers_named_event(&callee) {
            self.record_named_registration(call);
        }
        let Some((receiver, method)) = read_property(&call.callee) else {
            return;
        };
        match method.as_ref() {
            // `chrome.runtime.onMessage.addListener(listener)`.
            "addListener"
                if read_member(receiver)
                    .and_then(member_name)
                    .is_some_and(|name| is_handler_name(&name)) =>
            {
                let listeners = self.argument_values(call, 0);
                self.receive(&listeners, MESSAGE_DATA);
            }
            // Each event of an `EventSource` is a message event.
            "addEventListener" => {
                let listener = NamedEventListener {
                    receiver: self.values(receiver),
                    listener: self.argument_values(call, 1),
                };
                self.named_event_listeners.push(listener);
            }
            _ => {}
        }
    }

    /// `target.addEventListener("message", listener)`, `socket.on("message",
    /// listener)`, `useEventListener("message", listener)`. A constant can hold
    /// the name of the event.
    fn record_named_registration(&mut self, call: &CallExpression<'_>) {
        for (index, argument) in call.arguments.iter().enumerate() {
            let Some(argument) = argument.as_expression() else {
                continue;
            };
            if is_event_name(argument) {
                let listeners = self.argument_values(call, index + 1);
                self.receive(&listeners, MESSAGE_DATA);
                return;
            }
            if let Some(constant) = self.name_symbol(argument) {
                let listeners = self.argument_values(call, index + 1);
                if !listeners.is_empty() {
                    self.constant_registrations.push((constant, listeners));
                }
            }
        }
    }
}
