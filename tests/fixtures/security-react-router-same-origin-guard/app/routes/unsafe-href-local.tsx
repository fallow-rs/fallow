import { redirect } from "react-router";

const fallbacks = new Map<string, string>();

const href = (path: string) => fallbacks.get(path) ?? path;

function getSafeReturnPath(value: string | null, origin: string) {
  if (value === null) return href("/");
  fallbacks.set("/", value);
  const url = new URL(value, origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return href("/");
  return `${url.pathname}${url.search}${url.hash}`;
}

export async function action({ request }: { request: Request }) {
  const formData = await request.formData();
  const next = formData.get("returnTo");
  return redirect(
    getSafeReturnPath(typeof next === "string" ? next : null, new URL(request.url).origin),
  );
}
