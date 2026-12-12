export async function send(body: string): Promise<Response> {
  return fetch("/orders", { method: "POST", body });
}
