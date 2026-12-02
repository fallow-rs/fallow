import { href as path, redirect } from "react-router";

const getSafeReturnPath = (value: string | null, origin: string) => {
  const home = path("/");
  if (value === null || /[\u0000-\u001f]/.test(value)) return home;
  try {
    const fallback = path("/settings");
    const url = new URL(value, origin);
    if (
      url.origin !== origin ||
      url.pathname.startsWith("//") ||
      !["http:", "https:"].includes(url.protocol)
    ) {
      return fallback;
    }
    return `${url.pathname}${url.search}${url.hash}`;
  } catch {
    return home;
  }
};

export async function action({ request }: { request: Request }) {
  const formData = await request.formData();
  const next = formData.get("returnTo");
  return redirect(
    getSafeReturnPath(typeof next === "string" ? next : null, new URL(request.url).origin),
  );
}
