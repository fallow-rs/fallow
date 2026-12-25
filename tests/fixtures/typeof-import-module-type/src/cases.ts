import { load } from "./load";

type Bare = typeof import("./bare");
type Picked = Pick<typeof import("./pick"), "read">;
type Keys = keyof typeof import("./keyof");
type Key = (typeof import("./key"))["read"];
type Union = (typeof import("./union"))["read" | "used"];

let binding: typeof import("./binding");

export async function start(api: Bare, picked: Picked, keys: Keys, key: Key, union: Union) {
  const generic = await load<typeof import("./generic")>("./generic");
  const cast = (await load("./cast")) as typeof import("./cast");
  const { read }: typeof import("./destructured") = await load("./destructured");
  binding = await load("./binding");
  return [api.read, picked, keys, key, union, generic.read, cast.read, read, binding.read];
}
