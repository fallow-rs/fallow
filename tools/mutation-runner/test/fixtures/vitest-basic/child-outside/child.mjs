for (const id of process.argv.slice(2)) if (id !== "wait") globalThis.__fallowMutation?.c(id);
if (process.argv.includes("wait")) {
  process.stdout.write("ready\n");
  setInterval(() => {}, 1000);
}
