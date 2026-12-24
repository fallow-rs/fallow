import { Context } from 'runed';
import { getContext, setContext } from 'svelte';

interface Actions {
  reset(): void;
  unused(): void;
}

export class Panel {
  hover = () => {};
  reset() {}
  summary() { return 'panel'; }
  unused() {}
  shadowed() {}
}

export const key = Symbol();
export const otherKey = Symbol();

export function provide(panel: Panel = new Panel()) {
  setContext(otherKey, panel);
  return setContext(key, panel);
}

export function usePanel(): Panel {
  return getContext<Panel>(key);
}

export const useActions = (): Actions => getContext<Actions>(key);

export function useOther(): Actions {
  return getContext<Actions>(otherKey);
}

export class Theme {
  static create() {
    return ThemeContext.set(new Theme());
  }
  mode = 'light';
  viaCreate = 'create';
  toggle() {}
  label() { return 'theme'; }
  viaWrapper() { return 'wrapper'; }
  unused() {}
  shadowed() {}
}

export const ThemeContext = new Context<Theme>('theme');
export const useTheme = () => ThemeContext.get();
