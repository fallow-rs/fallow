import { href, redirect } from "react-router";

function getSafeReturnPath(value: string | null, origin: string) {
  if (value === null) return "/";
  const url = new URL(value, origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return href("/:to", { to: value });
  return `${url.pathname}${url.search}${url.hash}`;
}

export async function action({ request }: { request: Request }) {
  const formData = await request.formData();
  const next = formData.get("returnTo");
  return redirect(
    getSafeReturnPath(typeof next === "string" ? next : null, new URL(request.url).origin),
  );
}
