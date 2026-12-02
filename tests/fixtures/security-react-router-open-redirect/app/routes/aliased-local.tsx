import { redirect as go } from "react-router";

const redirect = (target: string): Response =>
  new Response(null, { status: 302, headers: { Location: `/app/${target}` } });

export async function loader({ request }: { request: Request }) {
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  return redirect(next);
}

export default function Page() {
  return go;
}
