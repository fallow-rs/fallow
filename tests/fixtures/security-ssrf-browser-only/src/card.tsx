import { useCallback, useEffect } from 'react';

const prefetchImage = (url: string): Promise<Response> => fetch(url);

const sharedLoad = (url: string): Promise<Response> => fetch(url);

export const exportedHandler = (url: string): Promise<Response> => fetch(url);

export function Card({ url }: { url: string }) {
  useEffect(() => {
    void fetch(url);
  }, [url]);

  const onShare = async (): Promise<void> => {
    await prefetchImage(url);
  };

  const onHover = useCallback(() => fetch(url), [url]);

  const rendered = fetch(url);
  const renderedShared = sharedLoad(url);

  return (
    <button
      onClick={onShare}
      onMouseEnter={onHover}
      onFocus={() => fetch(url)}
      onBlur={() => sharedLoad(url)}
      onKeyDown={() => exportedHandler(url)}
    >
      {String(rendered)}
      {String(renderedShared)}
    </button>
  );
}
