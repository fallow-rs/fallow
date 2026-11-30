import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const url = new URL(new URL(request.url).searchParams.get("next") ?? "/", origin);
  if (request.method === "POST") return bounce();
  if (url.origin !== origin || url.pathname.startsWith("//")) return redirect("/");
  return null;
  function bounce() {
    return redirect(url.pathname);
  }
}
