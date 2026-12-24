import { instrument } from "@fallow-cli/instrument";
import { plugin } from "bun";

plugin({
  name: "instrument",
  setup(build) {
    build.onLoad({ filter: /[\\/]subject\.ts$/u }, async ({ path }) => {
      const source = await Bun.file(path).text();
      const { code } = instrument(source, path, {
        stripTypescript: true,
        wallTime: { sampleRate: 1 },
      });
      return { contents: code, loader: "js" };
    });
  },
});
