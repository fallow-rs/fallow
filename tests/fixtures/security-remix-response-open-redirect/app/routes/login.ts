import { createRedirectResponse } from "@remix-run/response/redirect";

export async function loader({ request }: { request: Request }) {
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  return createRedirectResponse(next);
}
