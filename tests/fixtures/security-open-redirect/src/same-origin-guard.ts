export function followReturnTo(value: string): void {
  const url = new URL(value, window.location.origin);
  if (url.origin !== window.location.origin || url.pathname.startsWith("//")) {
    return;
  }
  window.location.href = `${url.pathname}${url.search}${url.hash}`;
}
