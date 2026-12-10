import { redirect as go, redirect } from "react-router";

type Redirect = (target: string) => Response;

export function viaParameter(go: Redirect, next: string) {
  return go(next);
}

export function viaPlainParameter(redirect: Redirect, next: string) {
  return redirect(next);
}

export function viaLocalConst(next: string) {
  const go: Redirect = (target) => new Response(target);
  return go(next);
}

export function viaHoistedFunction(next: string) {
  return redirect(next);
  function redirect(target: string) {
    return new Response(target);
  }
}

export function viaCatchParameter(next: string) {
  try {
    return new Response(next);
  } catch (redirect) {
    return (redirect as Redirect)(next);
  }
}

export async function loader({ request }: { request: Request }) {
  const next = new URL(request.url).searchParams.get("next") ?? "/";
  return go(next);
}
