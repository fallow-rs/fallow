"""Run `fallow fix` on small projects that remove the last name of an import.

Usage: python3 erased_import_cases.py <fallow binary> <empty work directory>

`load` means that the module or package can run code, so the import must stay.
`gone` means that there is nothing to load at run time. `fix` must delete the
statement only with a proof of that. `BAD` marks a result that differs.
erased_import_cases.v4.0.0.txt has the results of Fallow 4.0.0 (issue #7533).
"""
import json,subprocess,sys,tempfile,pathlib,concurrent.futures as cf
b=sys.argv[1]; base=tempfile.mkdtemp(prefix='f1n',dir=sys.argv[2])
IDX="import './barrel';\n"
PK='{"name":"a","main":"src/index.ts"%s}'
def j(**k): return json.dumps(k)
def pkg(name,man,**files):
    d={f'node_modules/{name}/package.json':json.dumps({'name':name,'version':'1.0.0',**man})}
    d.update({f'node_modules/{name}/{k}':v for k,v in files.items()}); return d
R='console.log("side"); export const x = 1;\n'
AT=lambda n:{f'node_modules/@types/{n}/package.json':j(name=f'@types/{n}',types='index.d.ts'),f'node_modules/@types/{n}/index.d.ts':'export declare const x: number;'}
T='export type T = 1;\n'
C={
# name:(files, barrel, 'load' must stay | 'gone')
'1a-workspace':({'package.json':PK%',"workspaces":["packages/*"]','packages/shared/package.json':j(name='shared',main='index.ts'),'packages/shared/index.ts':R,**AT('shared')},'import * as S from "shared";\nexport { S };\n','load'),
'1a-workspace-named':({'package.json':PK%',"workspaces":["packages/*"]','packages/shared/package.json':j(name='shared',main='index.ts'),'packages/shared/index.ts':R,**AT('shared')},'import { x } from "shared";\nexport { x };\n','load'),
'1b-self':({'package.json':j(name='selfp',main='src/index.ts',exports={'./sub':'./src/real.ts'}),'src/real.ts':R,**AT('selfp')},'import * as S from "selfp/sub";\nexport { S };\n','load'),
'1c-alias':({'tsconfig.json':j(compilerOptions=dict(paths={'shadowed/local':['./src/real.ts']})),'src/real.ts':R,**AT('shadowed')},'import type { Other } from "shadowed";\nimport * as S from "shadowed/local";\nexport { S };\nexport const q = (o: Other) => o;\n','load'),
'2a-star-as':({'src/mid.ts':'console.log("mid");\nexport interface Foo { a: number }\nexport * as Foo from "./vals";\n','src/vals.ts':R},'export { Foo } from "./mid";\n','load'),
'2b-external':({'src/mid.ts':'console.log("mid");\nexport interface Foo { a: number }\nexport { Foo } from "rt";\n',**pkg('rt',{'main':'index.js'},**{'index.js':'exports.Foo=1'})},'export { Foo } from "./mid";\n','load'),
'3a-noext':(pkg('ps',{'svelte':'./dist/index','types':'./dist/index.d.ts'},**{'dist/index.js':'','dist/index.d.ts':T}),'export { T } from "ps";\n','load'),
'3b-subbrowser':(pkg('pb',{'types':'index.d.ts','browser':{'./sub':'./sub-b.js'}},**{'sub-b.js':'','sub.d.ts':T,'index.d.ts':T}),'export { T } from "pb/sub";\n','load'),
'4-pnp':({'.pnp.cjs':'','package.json':PK%',"dependencies":{"fw":"1"}','../node_modules/@types/foo/package.json':j(name='@types/foo'),'../node_modules/@types/foo/index.d.ts':T},'export { T } from "foo";\n','load'),
'7-direct':({'src/amb.ts':'console.log("side effect");\nexport declare namespace N { export const x: number; }\n'},'export { N } from "./amb";\n','load'),
'7-import':({'src/amb.ts':'console.log("side effect");\nexport declare namespace N { export const x: number; }\n'},'import { N } from "./amb";\nexport { N };\n','load'),
'5a-keywords':(pkg('tk',{'types':'index.d.ts','keywords':['node.js'],'description':'Types for vue.js'},**{'index.d.ts':T,'readme.md':'','license':''}),'export { T } from "tk";\n','gone'),
'5b-mixed':(pkg('tm',{'exports':{'.':{'types':'./index.d.ts'},'./cli':'./cli.js'}},**{'index.d.ts':T,'cli.js':''}),'export { T } from "tm";\n','either'),
'ok-types':(AT('estree'),'export { x } from "estree";\n','gone'),
'ok-subpath':(pkg('tf',{'exports':{'.':'./index.d.ts','./sub':'./sub.d.ts'}},**{'index.d.ts':T,'sub.d.ts':T}),'export { T } from "tf/sub";\n','gone'),
'ok-json':(pkg('dj',{'main':'data.json'},**{'data.json':'{}','index.d.ts':T}),'export { T } from "dj";\n','load'),
'ok-runtime':(pkg('rt',{'main':'index.js','types':'index.d.ts'},**{'index.js':'','index.d.ts':T}),'export { T } from "rt";\n','load'),
'7-typeonly':({'src/amb.ts':'export declare namespace N { export interface X {} }\n'},'export { N } from "./amb";\n','gone'),
'host-module':({'node_modules/@types/vscode/package.json':j(name='@types/vscode',types='index.d.ts'),'node_modules/@types/vscode/index.d.ts':"declare module 'vscode' { export class Uri {} }\n"},'import { Uri } from "vscode";\nexport { Uri };\n','load'),
'host-direct':({'node_modules/@types/k6/package.json':j(name='@types/k6',types='index.d.ts'),'node_modules/@types/k6/index.d.ts':"export function check(): boolean;\n"},'export { check } from "k6";\n','load'),
'built-js':({'src/binding.d.ts':'export declare function init(): void;\n','.gitignore':'src/binding.js\n'},'export { init } from "./binding";\n','load'),
'dts-type':({'src/types.d.ts':'export interface T { a: 1 }\n'},'export { T } from "./types";\n','gone'),
}
def run(k):
    files,barrel,want=C[k]; d=pathlib.Path(base)/k/'p'; 
    files={'package.json':PK%'','src/index.ts':IDX,'src/barrel.ts':barrel,**files}
    for p,t in files.items():
        f=d/p; f.parent.mkdir(parents=True,exist_ok=True); f.write_text(t)
    a=['--root',str(d),'--format','json','--quiet']
    r=subprocess.run([b,'fix','--dry-run',*a],capture_output=True,text=True); (d/'../plan.json').write_text(r.stdout)
    o=subprocess.run([b,'fix','--plan',str(d/'../plan.json'),'--yes',*a],capture_output=True,text=True)
    out=(d/'src/barrel.ts').read_text() if (d/'src/barrel.ts').exists() else ''
    spec=barrel.replace("'",'"').split('from "')[-1].split('"')[0]
    got='load' if any(spec in l and 'type {' not in l for l in out.splitlines()) else 'gone'
    ch='same' if out==barrel else 'changed'
    return f"{'ok ' if want in(got,'either') else 'BAD'} {k:20} want={want} got={got} {ch} rc={o.returncode} | {out.strip()!r}"
with cf.ThreadPoolExecutor(4) as e:
    for l in e.map(run,C): print(l)
