import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const params = new URL(request.url).searchParams;
  const url = new URL(params.get("next") ?? "/", origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return redirect("/");
  if (params.has("alt")) {
    const url = new URL(params.get("alt") ?? "/", origin);
    return redirect(`${url.pathname}${url.search}`);
  }
  return redirect(`${url.pathname}${url.search}`);
}
