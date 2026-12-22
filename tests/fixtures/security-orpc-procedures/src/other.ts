declare const builder: any;

export const load = builder.handler(({ data }) => {
  eval(data.code);
});
