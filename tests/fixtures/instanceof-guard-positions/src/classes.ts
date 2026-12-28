export class First { first(): void {} }
export class Second {
  second(): void {}
  dead(): void {}
}
export class Ternary { m(): void {} }
export class And { m(): void {} }
export class Or { m(): void {} }
export class While { m(): void {} }
export class AfterWhile { m(): void {} }
export class Early { m(): void {} }
export class Loop { m(): void {} }
export class Else { m(): void {} }
export class ElseExit { m(): void {} }
export class UnionA { m(): void {} }
export class UnionB { m(): void {} }
export class Field { m(): void {} }
export class Path { m(): void {} }
export class Namespaced { m(): void {} }
export class Destructured { m(): void {} }
export class Whole { m(): void {} }
export class Base {
  inside(): void {}
  behind(): void {}
}
export class Sub extends Base { sub(): void {} }
export class Outside { m(): void {} }
