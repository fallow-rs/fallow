<script lang="ts">
import FancyButton from './FancyButton.svelte';
import { isActive } from './utils';
import { tooltip } from './utils';
import { myAttach, Counter, inTernary, inCallback, inSpread } from './utils';
import * as utils from './utils';
import { unusedImported } from './utils';
import type { Greeting } from './types';
import { getContext as read, setContext } from 'svelte';
import { key, otherKey, provide, usePanel, useActions, useOther, Theme, ThemeContext, useTheme, type Panel } from './context.svelte';

provide();
setContext(otherKey, { reset() {}, unused() {} });
const panel = usePanel();
const actions = useActions();
const other = useOther();
const direct = read<Panel>(key);
const created = Theme.create();
const theme = ThemeContext.get();
actions.reset();
other.unused();
const summary = direct.summary();

let name = 'world';
const counter = new Counter();
const greeting: Greeting = { recipient: name };
</script>

<FancyButton />
<div {@attach myAttach}>Attached</div>
<button use:tooltip class:active={isActive}>Hover me</button>
<button onclick={() => counter.bump()}>{counter.value}</button>
<p>{isActive ? inTernary() : ''}</p>
<p>{[1, 2].map(inCallback).join(',')}</p>
<button {...{ 'data-x': inSpread() }}>Spread</button>
<h1>Hello {utils.formatName(greeting.recipient)}!</h1>
<button onmouseenter={() => panel.hover()}>{summary}</button>
{#each [{ shadowed() {} }] as panel}
  <button onclick={() => panel.shadowed()}>Other</button>
{/each}
<button onclick={() => theme.toggle()}>{theme.mode}{ThemeContext.get().label()}</button>
{#each [{ get: () => ({ shadowed() {} }) }] as ThemeContext}
  <button onclick={() => ThemeContext.get().shadowed()}>Other</button>
{/each}
<p>{useTheme().viaWrapper()} {created.viaCreate}</p>
<p>{[() => ({ shadowed: () => 'x' })].map((useTheme) => useTheme().shadowed())}</p>
