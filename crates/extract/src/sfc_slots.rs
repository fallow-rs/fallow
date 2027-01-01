//! Uses of the slots object of a Vue component.

/// Whether the source uses the slots object for more than a read of one named
/// slot. A loop, a spread, a computed read or a call argument can give the
/// slots to another component.
///
/// This is a text scan. A comment can add a use, which only makes the
/// component ineligible for a slot finding.
pub fn forwards_slots(source: &str) -> bool {
    ["$slots", "$scopedSlots"].iter().any(|object| {
        occurrences(source, object)
            .any(|(start, end)| !reads_one_slot(&source[..start], &source[end..]))
    }) || ["useSlots", "defineSlots"].iter().any(|call| {
        occurrences(source, call)
            .filter(|(_, end)| source[*end..].trim_start().starts_with(['(', '<']))
            .any(|(start, _)| result_forwards_slots(source, start))
    })
}

/// Whether the source can read the nodes of a slot, so that it can clone a
/// slot child with more props. A check such as `v-if="$slots.footer"` does not
/// read the nodes. This is a text scan, as in [`forwards_slots`].
pub fn reads_slot_content(source: &str) -> bool {
    ["cloneVNode", "useSlots", "slots", "$scopedSlots"]
        .iter()
        .any(|word| occurrences(source, word).next().is_some())
        || occurrences(source, "$slots").any(|(start, end)| {
            let before = source[..start].trim_end();
            let tests = ["v-if=\"", "v-else-if=\"", "v-show=\"", "!", "&&", "||"]
                .iter()
                .any(|operator| before.ends_with(operator));
            let member = source[end..].trim_start_matches(|character: char| {
                is_part(character) || matches!(character, '.' | '?' | '[' | ']' | '\'' | '-')
            });
            !tests || member.trim_start().starts_with('(')
        })
}

/// Byte ranges of `word` that are complete identifiers.
fn occurrences<'a>(source: &'a str, word: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
    source.match_indices(word).filter_map(move |(start, _)| {
        let end = start + word.len();
        let inside = source[..start].chars().next_back().is_some_and(is_part)
            || source[end..].chars().next().is_some_and(is_part);
        (!inside).then_some((start, end))
    })
}

fn is_part(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '$')
}

/// Whether the object between `before` and `after` is the source of a static
/// member read (`.footer`, `?.footer`, `['footer']`) or of a destructuring
/// pattern without a rest element.
fn reads_one_slot(before: &str, after: &str) -> bool {
    let after = after.trim_start();
    let after = after.strip_prefix('?').unwrap_or(after);
    if let Some(member) = after.strip_prefix('.')
        && !member.starts_with('.')
        && let Some(first) = member.trim_start().chars().next()
    {
        if first != '[' {
            return is_part(first);
        }
        return starts_with_literal_key(member.trim_start());
    }
    if after.starts_with('[') {
        return starts_with_literal_key(after);
    }
    let before = before.trim_end();
    let before = before.strip_suffix("this.").unwrap_or(before).trim_end();
    destructures(before) == Some(true)
}

/// Whether `text` starts with `['name']` or `["name"]`.
fn starts_with_literal_key(text: &str) -> bool {
    let key = text[1..].trim_start();
    let Some(quote) = key
        .chars()
        .next()
        .filter(|quote| matches!(quote, '\'' | '"'))
    else {
        return false;
    };
    key[1..]
        .split_once(quote)
        .is_some_and(|(_, rest)| rest.trim_start().starts_with(']'))
}

/// For text that ends with `{ ... } =`, whether the pattern names each slot
/// that it reads. `None` when the text does not end with a pattern.
fn destructures(before: &str) -> Option<bool> {
    let pattern = before.strip_suffix('=')?.trim_end().strip_suffix('}')?;
    let open = pattern.rfind('{')?;
    Some(!pattern[open..].contains("...") && !pattern[open..].contains('['))
}

/// Whether the result of the `useSlots()` or `defineSlots()` call at `start`
/// gives the slots to other code.
fn result_forwards_slots(source: &str, start: usize) -> bool {
    let before = source[..start].trim_end();
    if let Some(named) = destructures(before) {
        return !named;
    }
    let Some(declaration) = before.strip_suffix('=') else {
        // A call as a statement drops the result.
        return before.ends_with(['(', '[', ',', ':', '?', '&', '|', '!', '.'])
            || before.ends_with("=>")
            || before.ends_with("return");
    };
    let name = declaration
        .trim_end()
        .rsplit(|character| !is_part(character))
        .next()
        .unwrap_or_default();
    let declared_at = declaration.trim_end().len() - name.len();
    name.is_empty()
        || occurrences(source, name).any(|(start, end)| {
            start != declared_at && !reads_one_slot(&source[..start], &source[end..])
        })
}

#[cfg(test)]
mod tests {
    use super::forwards_slots;

    #[test]
    fn a_read_of_one_named_slot_keeps_the_component_closed() {
        for source in [
            "<div v-if=\"$slots.footer\"/>",
            "<div v-if=\"$slots['footer']\"/>",
            "<div v-if=\"$slots?.footer\"/>",
            "import { useSlots } from 'vue'; const slots = useSlots(); const x = !!slots.footer;",
            "const { footer } = useSlots();",
            "const { footer } = this.$slots;",
            "defineProps<P>()\ndefineSlots<{ footer(): any }>()\n",
            "<p>no slots here</p>",
        ] {
            assert!(!forwards_slots(source), "{source}");
        }
    }

    #[test]
    fn a_use_of_the_whole_object_opens_the_component() {
        for source in [
            "<template v-for=\"(_, name) in $slots\" #[name]/>",
            "<Inner v-bind=\"{ ...$slots }\"/>",
            "<div v-if=\"$slots[name]\"/>",
            "const slots = useSlots(); const names = Object.keys(slots);",
            "const slots = useSlots(); const one = slots[name];",
            "const { footer, ...rest } = useSlots();",
            "render(useSlots());",
            "const get = () => useSlots();",
            "h(Inner, null, this.$slots)",
        ] {
            assert!(forwards_slots(source), "{source}");
        }
    }
}
