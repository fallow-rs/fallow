import fs from "fs";
const R={budget:"2261e5e6d0d7517ad064c42877326375c2aa4286",rc:"8b31097356a1d619f9645e2171b2876f230b6a0c",v359:"bef3aebbe00",pre6916:"28d78c6c3b2a0a8fb4558d5e8b0664081f893c5e",post6916:"8b85ace2bf7"};
const opt=l=>`[profile.release.package.fallow-output]\\nopt-level = ${l}`;
const rows=[];const add=(name,ref,builds,patch="")=>builds.forEach(build=>rows.push({name,ref,build,patch}));
const both=["minimal","default"];
add("budget",R.budget,both);add("rc",R.rc,both);add("v3590",process.argv[2],both);add("rc-output-z",R.rc,both,opt('"z"'));
add("pre6916",R.pre6916,["minimal"]);add("post6916",process.argv[3],["minimal"]);add("rc-output-s",R.rc,["minimal"],opt('"s"'));add("rc-output-2",R.rc,["minimal"],opt(2));
fs.writeFileSync("matrix.json",JSON.stringify(rows));
