import { redirect } from "remix/response/redirect";

export async function loader() {
  return redirect("/dashboard");
}
