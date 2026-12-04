import { redirect } from "react-router";

export async function loader({ params }: { params: { slug: string } }) {
  return redirect(`/${params.slug}`);
}

export default function Page() {
  return null;
}
