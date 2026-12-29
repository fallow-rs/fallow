import * as types from './b';
const inject = (_target: object, _key: string, _index: number): void => {};
export class Entity { set table(@inject _table: types.Table) {} }
