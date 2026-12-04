'use client';

export const getServerSideProps = async ({ query }: { query: { url: string } }) => ({
  props: { body: await (await fetch(query.url)).text() },
});
