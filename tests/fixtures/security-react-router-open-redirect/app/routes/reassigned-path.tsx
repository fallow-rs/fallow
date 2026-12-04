import { redirect } from "react-router";

export async function loader({ request }: { request: Request }) {
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  let target = `/o/${next}`;
  target = next;
  return redirect(target);
}

export default function Page() {
  return null;
}
