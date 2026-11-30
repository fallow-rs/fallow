import { redirect } from "react-router";

export const loader = async ({ request }: { request: Request }) => {
  const origin = new URL(request.url).origin;
  const url = new URL(new URL(request.url).searchParams.get("next") ?? "/", origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) {
    throw redirect("/");
  }
  url.searchParams.set("from", "login");
  return redirect(`${url.pathname}${url.search}`);
};
