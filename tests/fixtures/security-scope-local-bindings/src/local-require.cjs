const files = 17;

function write(req) {
  const files = require("node:fs");
  return files.createWriteStream("/tmp/fixture-example");
}

module.exports = { files, write };
