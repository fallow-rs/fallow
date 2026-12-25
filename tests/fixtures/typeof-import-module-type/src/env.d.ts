export {};
declare global {
  const read: (typeof import("./globalKey"))["read"];
  interface Window {
    api: typeof import("./globalBare");
  }
}
declare module "virtual:components" {
  export interface Components {
    Ambient: typeof import("./ambient");
  }
}
