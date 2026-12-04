import { redirect } from "react-router";

export async function loader({ params }: { params: { host: string } }) {
  return redirect(`/\t${params.host}`);
}

export default function Page() {
  return null;
}
