import { redirect } from "react-router";

export async function loader({ params }: { params: { orgUrl: string } }) {
  throw redirect(`/o/${params.orgUrl}`);
}

export async function action({ request }: { request: Request }) {
  const tab = new URL(request.url).searchParams.get("tab") ?? "";
  const target = `/settings?tab=${tab}`;
  return redirect(target);
}

export async function clientLoader({ params }: { params: { team: string } }) {
  return redirect("/t/" + params.team + "/members");
}

export default function Page() {
  return null;
}
