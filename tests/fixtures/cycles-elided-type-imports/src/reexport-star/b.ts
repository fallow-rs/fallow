import { ready } from './a';
export interface Shape { width: ReturnType<() => typeof ready> }
void ready;
