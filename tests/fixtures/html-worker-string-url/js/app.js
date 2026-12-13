const worker = new Worker("worker.js");
const shared = new SharedWorker("/shared-worker.js", { name: "shared" });
const missing = new Worker("missing-worker.js");
worker.postMessage(1);
shared.port.start();
missing.terminate();
