import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const url = new URL(new URL(request.url).searchParams.get("next") ?? "/", origin);
  if (request.method === "GET") return redirect(`${url.pathname}${url.search}`);
  if (url.origin !== origin || url.pathname.startsWith("//")) return redirect("/");
  return null;
}
