import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const params = new URL(request.url).searchParams;
  let url = new URL(params.get("next") ?? "/", origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return redirect("/");
  url = new URL(params.get("other") ?? "/", origin);
  return redirect(`${url.pathname}${url.search}${url.hash}`);
}
