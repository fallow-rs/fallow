import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const url = new URL(new URL(request.url).searchParams.get("next") ?? "/", origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) console.warn("cross-origin");
  return redirect(`${url.pathname}${url.search}${url.hash}`);
}
