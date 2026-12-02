import { redirect } from "react-router";

function getSafeReturnPath(value: string | null, origin: string) {
  if (value === null) return "/";
  let url;
  try {
    url = new URL(value, origin);
  } catch {
    return "/";
  }
  if (url.origin !== origin) return "/";
  return `${url.pathname}${url.search}${url.hash}`;
}

export async function action({ request }: { request: Request }) {
  const formData = await request.formData();
  const next = formData.get("returnTo");
  return redirect(
    getSafeReturnPath(typeof next === "string" ? next : null, new URL(request.url).origin),
  );
}
