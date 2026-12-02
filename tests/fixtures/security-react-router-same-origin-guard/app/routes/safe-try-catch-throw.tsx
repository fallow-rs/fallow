import { redirect } from "react-router";

function getSafeReturnPath(value: string | null, origin: string) {
  if (value === null) return "/";
  try {
    const url = new URL(value, origin);
    if (url.origin !== origin || url.pathname.startsWith("//")) throw new Error("bad");
    return `${url.pathname}${url.search}${url.hash}`;
  } catch (error) {
    console.warn(error);
    throw new Response("Bad request", { status: 400 });
  }
}

export async function action({ request }: { request: Request }) {
  const formData = await request.formData();
  const next = formData.get("returnTo");
  return redirect(
    getSafeReturnPath(typeof next === "string" ? next : null, new URL(request.url).origin),
  );
}
