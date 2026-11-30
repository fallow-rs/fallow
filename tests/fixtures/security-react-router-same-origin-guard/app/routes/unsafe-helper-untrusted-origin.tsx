import { redirect } from "react-router";

function getSafeReturnPath(value: string, origin: string) {
  const url = new URL(value, origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return "/";
  return `${url.pathname}${url.search}${url.hash}`;
}

export async function loader({ request }: { request: Request }) {
  const params = new URL(request.url).searchParams;
  return redirect(getSafeReturnPath(params.get("next") ?? "/", params.get("origin") ?? ""));
}
