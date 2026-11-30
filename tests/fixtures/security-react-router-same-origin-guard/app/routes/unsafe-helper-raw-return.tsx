import { redirect } from "react-router";

function getReturnPath(value: string, origin: string) {
  if (value.startsWith("/")) return value;
  const url = new URL(value, origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return "/";
  return `${url.pathname}${url.search}${url.hash}`;
}

export async function loader({ request }: { request: Request }) {
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  return redirect(getReturnPath(next, new URL(request.url).origin));
}
