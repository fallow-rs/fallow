import { redirect } from "react-router";

declare function work(): Promise<void>;

export async function loader({ request }: { request: Request }) {
  const origin = new URL(request.url).origin;
  const url = new URL(new URL(request.url).searchParams.get("next") ?? "/", origin);
  if (url.origin !== origin || url.pathname.startsWith("//")) return redirect("/");
  try {
    await work();
  } catch (url: any) {
    return redirect(`${url.pathname}`);
  }
  return null;
}
