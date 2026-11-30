import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  const base = new URL(request.url).searchParams.get("base") ?? origin;
  const url = new URL(next, base);
  if (url.origin !== base || url.pathname.startsWith("//")) return redirect("/");
  return redirect(`${url.pathname}${url.search}${url.hash}`);
}
