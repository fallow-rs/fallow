import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const url = new URL(new URL(request.url).searchParams.get("next") ?? "/", origin);
  if (url.pathname.startsWith("//") || url.origin != origin) {
    return redirect("/");
  }
  const target = url.pathname;
  return redirect(target);
}
