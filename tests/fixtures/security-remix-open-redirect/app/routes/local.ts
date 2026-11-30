import { createRedirectResponse } from "remix/response/redirect";

const redirect = (target: string): Response =>
  new Response(null, { status: 302, headers: { Location: `/app/${target}` } });

export async function loader({ request }: { request: Request }) {
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  if (next === "/") {
    return createRedirectResponse("/home");
  }
  return redirect(next);
}
