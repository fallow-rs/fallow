import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  class URL {
    origin: string;
    pathname: string;
    constructor(value: string, origin: string) {
      this.origin = origin;
      this.pathname = value;
    }
  }
  const origin = new globalThis.URL(request.url).origin;
  const url = new URL(new globalThis.URL(request.url).searchParams.get("next") ?? "/", origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return redirect("/");
  return redirect(url.pathname);
}
