import { redirect } from "react-router";

function getReturnPath(value: string, origin: string, path: string) {
  const url = new URL(value, origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return "/";
  Object.assign(url, { pathname: path });
  return `${url.pathname}${url.search}${url.hash}`;
}

export async function loader({ request }: { request: Request }) {
  const params = new URL(request.url).searchParams;
  return redirect(
    getReturnPath(params.get("next") ?? "/", new URL(request.url).origin, params.get("p") ?? "/"),
  );
}
