import { redirect } from "react-router";

function getSafeReturnPath(value: string, origin: string) {
  const url = new URL(value, origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return "/";
  return `${url.pathname}${url.search}${url.hash}`;
}

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  return redirect(getSafeReturnPath(next, origin));
}
