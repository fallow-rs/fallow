import { href, redirect } from "react-router";

function getSafeReturnPath(value: string | null, origin: string) {
  const home = href("/");
  if (value === null) return home;
  try {
    const home = value;
    const url = new URL(value, origin);
    if (url.origin !== origin || url.pathname.startsWith("//")) return home;
    return `${url.pathname}${url.search}${url.hash}`;
  } catch {
    return "/";
  }
}

export async function action({ request }: { request: Request }) {
  const formData = await request.formData();
  const next = formData.get("returnTo");
  return redirect(
    getSafeReturnPath(typeof next === "string" ? next : null, new URL(request.url).origin),
  );
}
