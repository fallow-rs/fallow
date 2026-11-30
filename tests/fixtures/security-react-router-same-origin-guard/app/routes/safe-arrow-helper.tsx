import { redirect } from "react-router";

const safePath = (value: string, origin: string): string => {
  const url = new URL(value, origin);
  if (origin !== url.origin || url.pathname.startsWith("//")) {
    throw new Error("cross-origin");
  }
  return url.pathname + url.search + url.hash;
};

export async function loader({ request }: { request: Request }) {
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  return redirect(safePath(next, new URL(request.url).origin));
}
